//! Behavior tests for persistent folder authorization roots.

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    files::FileService,
    roots::{
        RootConfig, RootMode, RootPurpose, RootsDocument, remove_duplicate_path,
        remove_protected_roots,
    },
    roots_registry::RootsRegistry,
};
use std::{collections::HashSet, fs, path::PathBuf, sync::Arc, time::Duration};
use tower::ServiceExt;

struct Fixture {
    _temp: tempfile::TempDir,
    files_root: PathBuf,
    grok_root: PathBuf,
    router: axum::Router,
    token: String,
    _sender: tokio::sync::watch::Sender<Option<Arc<bot_vm_ops::model::Snapshot>>>,
}

fn root_config(
    id: &str,
    path: &std::path::Path,
    mode: RootMode,
    purposes: &[RootPurpose],
    added_by: &str,
) -> RootConfig {
    RootConfig {
        id: id.into(),
        path: path.canonicalize().unwrap(),
        label: format!("label-{id}"),
        mode,
        purposes: HashSet::from_iter(purposes.iter().copied()),
        added_at_unix_ms: 1000,
        added_by: added_by.into(),
    }
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let files_root = temp.path().join("files-root");
    let grok_root = temp.path().join("grok-root");
    fs::create_dir(&files_root).unwrap();
    fs::create_dir(&grok_root).unwrap();
    fs::write(grok_root.join("profile.json"), r#"{"name":"agent"}"#).unwrap();

    let tokenfile = temp.path().join("token");
    let token = auth::load_or_create_token(&tokenfile).unwrap();
    let service = FileService::open(&files_root, &temp.path().join("audit"), &[tokenfile]).unwrap();

    let mut doc = RootsDocument::default();
    doc.add(root_config(
        "files-root",
        &files_root,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    doc.add(root_config(
        "builtin-grok-agents",
        &grok_root,
        RootMode::ReadOnly,
        &[RootPurpose::GrokAgents],
        "builtin",
    ))
    .unwrap();

    let registry = RootsRegistry::new(&doc, None).unwrap();
    registry.register_service("files-root", service).unwrap();
    // Even if a service were registered for the grok root id, the registry
    // must not hand it out for file browsing.
    let grok_service = FileService::open(&grok_root, &temp.path().join("audit2"), &[]).unwrap();
    registry
        .register_service("builtin-grok-agents", grok_service)
        .unwrap();

    let (sender, snapshots) = tokio::sync::watch::channel(None);
    let router = api::router_with_services(
        AppState {
            snapshots,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: Some(registry.clone()),
        },
        token.clone(),
        AppServices {
            roots: Some(registry),
            ..AppServices::default()
        },
    );
    Fixture {
        _temp: temp,
        files_root,
        grok_root,
        router,
        token: token.bearer(),
        _sender: sender,
    }
}

async fn request(f: &Fixture, method: &str, path: &str) -> (StatusCode, serde_json::Value) {
    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", &f.token)
                .header("content-type", "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn roots_endpoint_is_read_only_and_marks_builtin_locked() {
    let f = fixture();
    let (status, json) = request(&f, "GET", "/api/roots").await;
    assert_eq!(status, StatusCode::OK);
    let roots = json["data"].as_array().unwrap();
    let grok = roots
        .iter()
        .find(|r| r["id"] == "builtin-grok-agents")
        .unwrap();
    assert_eq!(grok["locked"], true);
    assert_eq!(grok["mode"], "ro");
    assert_eq!(grok["added_by"], "builtin");
    assert_eq!(grok["purposes"], serde_json::json!(["grok-agents"]));

    // No mutation over HTTP.
    for method in ["POST", "PUT", "DELETE", "PATCH"] {
        let (status, _) = request(&f, method, "/api/roots").await;
        assert!(
            status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::NOT_FOUND,
            "mutation {method} must be rejected, got {status}"
        );
    }
}

#[tokio::test]
async fn grok_agents_root_is_not_browsable_via_file_apis() {
    let f = fixture();
    // Direct access by root id must be rejected because the root lacks the
    // files purpose.
    let (status, _) = request(
        &f,
        "GET",
        "/api/files?path=builtin-grok-agents/profile.json",
    )
    .await;
    assert!(
        status == StatusCode::NOT_FOUND || status == StatusCode::SERVICE_UNAVAILABLE,
        "grok-agents root must not be browsable, got {status}"
    );
    // Backward-compatible unprefixed paths resolve to the files root, never
    // to the grok root.
    fs::write(f.files_root.join("marker.txt"), "files").unwrap();
    let (status, json) = request(&f, "GET", "/api/files?path=").await;
    assert_eq!(status, StatusCode::OK);
    let names: Vec<&str> = json["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"marker.txt"));
    let _ = &f.grok_root; // grok root content must never leak here
}

#[test]
fn cli_validation_rejects_system_dirs_and_symlink_escape() {
    use bot_vm_ops::roots::validate_root_path;
    use std::path::Path;
    for dir in ["/", "/etc", "/proc", "/sys", "/dev", "/boot", "/root"] {
        assert!(
            validate_root_path(Path::new(dir)).is_err(),
            "{dir} must be rejected"
        );
    }
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    fs::create_dir(&target).unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(validate_root_path(&link).is_err());
    // Non-canonical path with dot components rejected.
    let dotted = temp.path().join("./target");
    assert!(validate_root_path(&dotted).is_err());
}

#[test]
fn roots_document_persists_across_reload_and_enforces_cap() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("r");
    fs::create_dir(&dir).unwrap();
    let mut doc = RootsDocument::default();
    doc.add(root_config(
        "a",
        &dir,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    doc.save(temp.path()).unwrap();
    let loaded = RootsDocument::load(temp.path()).unwrap();
    assert_eq!(loaded, doc);

    // Count cap: 32 roots are accepted, the 33rd is rejected.
    let mut big = RootsDocument::default();
    for index in 0..32 {
        let dir = temp.path().join(format!("r{index}"));
        fs::create_dir(&dir).unwrap();
        big.add(root_config(
            &format!("id-{index}"),
            &dir,
            RootMode::ReadOnly,
            &[RootPurpose::Files],
            "cli",
        ))
        .unwrap();
    }
    let extra = temp.path().join("extra");
    fs::create_dir(&extra).unwrap();
    assert!(
        big.add(root_config(
            "id-32",
            &extra,
            RootMode::ReadOnly,
            &[RootPurpose::Files],
            "cli"
        ))
        .is_err()
    );
}

#[test]
fn reload_keeps_startup_root_visible_and_served() {
    let temp = tempfile::tempdir().unwrap();
    let startup = temp.path().join("startup");
    let other = temp.path().join("other");
    fs::create_dir(&startup).unwrap();
    fs::create_dir(&other).unwrap();
    let service = FileService::open(&startup, &temp.path().join("audit"), &[]).unwrap();

    let mut doc = RootsDocument::default();
    doc.add(root_config(
        "startup",
        &startup,
        RootMode::ReadWrite,
        &[RootPurpose::Files],
        "startup",
    ))
    .unwrap();
    let registry = RootsRegistry::new(&doc, None).unwrap();
    registry.register_service("startup", service).unwrap();
    registry
        .set_startup_root("startup", doc.get("startup").unwrap().clone())
        .unwrap();

    let mut next = RootsDocument::default();
    next.add(root_config(
        "other",
        &other,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    let to_register = registry.reload(&next).unwrap();
    assert_eq!(to_register, vec!["other".to_string()]);

    // A roots.json reload must not hide or detach the startup --file-root.
    let roots = registry.list();
    let startup_info = roots
        .iter()
        .find(|root| root.id == "startup")
        .expect("startup root must survive reload");
    assert!(startup_info.locked);
    assert!(registry.service("startup").is_some());
}

#[test]
fn duplicate_startup_path_is_removed_from_document() {
    let temp = tempfile::tempdir().unwrap();
    let startup = temp.path().join("startup");
    let other = temp.path().join("other");
    fs::create_dir(&startup).unwrap();
    fs::create_dir(&other).unwrap();
    let mut doc = RootsDocument::default();
    doc.add(root_config(
        "startup",
        &startup,
        RootMode::ReadWrite,
        &[RootPurpose::Files],
        "startup",
    ))
    .unwrap();
    doc.add(root_config(
        "other",
        &other,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    let removed = remove_duplicate_path(&mut doc, &startup.canonicalize().unwrap());
    assert_eq!(removed, 1);
    assert!(doc.get("startup").is_none());
    assert!(doc.get("other").is_some());
}

#[test]
fn roots_inside_service_runtime_paths_are_removed() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("app/data");
    let sub = data.join("sub");
    let normal = temp.path().join("normal");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir(&normal).unwrap();

    let mut doc = RootsDocument::default();
    doc.add(root_config(
        "data-exact",
        &data,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    doc.add(root_config(
        "data-sub",
        &sub,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();
    doc.add(root_config(
        "normal",
        &normal,
        RootMode::ReadOnly,
        &[RootPurpose::Files],
        "cli",
    ))
    .unwrap();

    let data = data.canonicalize().unwrap();
    let removed = remove_protected_roots(&mut doc, std::slice::from_ref(&data));
    assert_eq!(removed, 2);
    assert!(doc.get("data-exact").is_none());
    assert!(doc.get("data-sub").is_none());
    assert!(doc.get("normal").is_some());
}

#[test]
fn read_only_root_rejects_mutations() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("ro");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("a.txt"), "content").unwrap();
    let service = FileService::open(&root, &temp.path().join("audit"), &[])
        .unwrap()
        .read_only();
    assert!(service.read("a.txt").is_ok());
    assert!(service.save("a.txt", "rev", "new").is_err());
    assert!(service.mkdir("dir").is_err());
    assert!(service.remove("a.txt").is_err());
    assert!(service.move_entry("a.txt", "b.txt").is_err());
}
