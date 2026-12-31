use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    config::{RuntimePathOptions, RuntimePaths},
    files::{FileService, TEXT_LIMIT, TRANSFER_LIMIT},
    roots::{RootConfig, RootMode, RootPurpose, RootsDocument, service_protected_paths},
    roots_registry::RootsRegistry,
};
use std::{fs, io::Write, path::PathBuf, sync::Arc, time::Duration};
use tower::ServiceExt;

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    service: FileService,
    router: axum::Router,
    token: String,
    _sender: tokio::sync::watch::Sender<Option<Arc<bot_vm_ops::model::Snapshot>>>,
}
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    fs::create_dir(&root).unwrap();
    let tokenfile = temp.path().join("token");
    let token = auth::load_or_create_token(&tokenfile).unwrap();
    let service = FileService::open(&root, &temp.path().join("audit"), &[tokenfile]).unwrap();
    let (sender, snapshots) = tokio::sync::watch::channel(None);
    let mut roots_doc = RootsDocument::default();
    let root_id = "startup";
    roots_doc
        .add(RootConfig {
            id: root_id.into(),
            path: root.canonicalize().unwrap(),
            label: "Test".into(),
            mode: RootMode::ReadWrite,
            purposes: std::collections::HashSet::from([RootPurpose::Files]),
            added_at_unix_ms: 1000,
            added_by: "startup".into(),
        })
        .unwrap();
    let registry = RootsRegistry::new(&roots_doc, None).unwrap();
    registry.register_service(root_id, service.clone()).unwrap();
    registry
        .set_startup_root(root_id, roots_doc.get(root_id).unwrap().clone())
        .unwrap();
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
            files: Some(service.clone()),
            roots: Some(registry),
            ..AppServices::default()
        },
    );
    Fixture {
        temp,
        root,
        service,
        router,
        token: token.bearer(),
        _sender: sender,
    }
}
fn uploaded(s: &FileService, path: &str, content: &[u8]) {
    let mut u = s.begin_upload(path).unwrap();
    let mut file = u.file.take().unwrap();
    file.write_all(content).unwrap();
    file.sync_all().unwrap();
    drop(file);
    u.commit().unwrap();
}
async fn request(f: &Fixture, method: &str, path: &str, body: Body) -> axum::response::Response {
    f.router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", &f.token)
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
        .await
        .unwrap()
}
#[test]
fn shared_protected_paths_hide_service_state_from_every_root() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let app = root.join("bot-vm-ops");
    let data = app.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("token"), "a".repeat(64)).unwrap();
    fs::write(data.join("tunnel-token"), "tunnel-secret").unwrap();
    fs::write(app.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::write(root.join("bot-data.txt"), "ok").unwrap();

    let paths = RuntimePaths::resolve_with(
        RuntimePathOptions {
            config_dir: Some(temp.path().join("config")),
            data_dir: Some(temp.path().join("data")),
            log_dir: Some(data.clone()),
            token_file: Some(data.join("token")),
            history_db: Some(data.join("history.sqlite")),
        },
        |_| None::<std::ffi::OsString>,
        temp.path(),
    )
    .unwrap();
    let protected = service_protected_paths(&paths, &data.join("history.sqlite"));
    // Both roots share the service protected list, so neither can read the
    // token, the tunnel credential, the supervisor script or the data dir.
    let first = FileService::open(&root, &temp.path().join("audit1"), &protected).unwrap();
    let second = FileService::open(&root, &temp.path().join("audit2"), &protected).unwrap();
    for service in [&first, &second] {
        for path in [
            "bot-vm-ops/data/token",
            "bot-vm-ops/data/tunnel-token",
            "bot-vm-ops/run.sh",
        ] {
            assert!(service.read(path).is_err(), "{path} must be protected");
        }
        assert!(service.list("bot-vm-ops").is_err());
    }
    assert_eq!(first.read("bot-data.txt").unwrap().content, "ok");
}

#[test]
fn protected_path_equal_to_root_does_not_lock_out_the_service() {
    let f = fixture();
    let service = FileService::open(
        &f.root,
        &f.temp.path().join("audit-root"),
        std::slice::from_ref(&f.root),
    )
    .unwrap();
    assert!(service.list("").is_ok());
}

#[test]
fn files_complete_workflow_and_audit_without_contents() {
    let f = fixture();
    f.service.mkdir("logs").unwrap();
    uploaded(&f.service, "logs/你好.txt", b"before");
    let text = f.service.read("logs/你好.txt").unwrap();
    assert_eq!(text.content, "before");
    let changed = f.service.save(&text.path, &text.revision, "after").unwrap();
    assert_eq!(changed.content, "after");
    assert_ne!(text.revision, changed.revision);
    f.service
        .move_entry("logs/你好.txt", "renamed.txt")
        .unwrap();
    let (file, size) = f.service.download("renamed.txt").unwrap();
    assert_eq!(size, 5);
    drop(file);
    f.service.remove("renamed.txt").unwrap();
    f.service.remove("logs").unwrap();
    assert!(f.service.list("").unwrap().entries.is_empty());
    let audit = fs::read_to_string(f.temp.path().join("audit")).unwrap();
    assert!(audit.contains("\"operation\":\"edit\""));
    assert!(audit.contains("\"operation\":\"delete\""));
    assert!(!audit.contains("before"));
    assert!(!audit.contains("after"));
}
#[test]
fn changed_files_conflict_and_upload_move_never_overwrite() {
    let f = fixture();
    uploaded(&f.service, "a", b"old");
    let before = f.service.read("a").unwrap();
    fs::write(f.root.join("a"), "external").unwrap();
    assert_eq!(
        f.service
            .save("a", &before.revision, "mine")
            .unwrap_err()
            .status,
        StatusCode::CONFLICT
    );
    assert_eq!(fs::read_to_string(f.root.join("a")).unwrap(), "external");
    let mut u = f.service.begin_upload("a").unwrap();
    u.file.take().unwrap().write_all(b"replace").unwrap();
    assert_eq!(u.commit().unwrap_err().status, StatusCode::CONFLICT);
    uploaded(&f.service, "b", b"other");
    assert_eq!(
        f.service.move_entry("b", "a").unwrap_err().status,
        StatusCode::CONFLICT
    );
    assert_eq!(fs::read_to_string(f.root.join("a")).unwrap(), "external");
    assert_eq!(fs::read_to_string(f.root.join("b")).unwrap(), "other");
    assert!(!f.root.read_dir().unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".bot-vm-upload-")
    }));
}
#[test]
fn path_escapes_symlinks_both_move_ends_and_protected_names_are_denied() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let outside = f.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "outside").unwrap();
    symlink(&outside, f.root.join("link")).unwrap();
    symlink(outside.join("secret"), f.root.join("secret-link")).unwrap();
    uploaded(&f.service, "inside", b"inside");
    for path in [
        "../outside/secret",
        "/etc/passwd",
        "link/secret",
        "secret-link",
        ".git/config",
        "a/../../x",
        "..\\x",
    ] {
        assert!(f.service.read(path).is_err(), "{path}");
    }
    assert!(f.service.mkdir("link/new").is_err());
    assert!(f.service.begin_upload("link/new").is_err());
    assert!(f.service.move_entry("inside", "link/new").is_err());
    assert!(f.service.move_entry("link/secret", "inside2").is_err());
    assert!(f.service.remove("link/secret").is_err());
    assert!(f.service.remove("").is_err());
    assert_eq!(
        fs::read_to_string(outside.join("secret")).unwrap(),
        "outside"
    );
    assert!(!outside.join("new").exists());
    std::fs::hard_link(outside.join("secret"), f.root.join("hard-link")).unwrap();
    assert!(f.service.read("hard-link").is_err());
    assert!(
        f.service
            .list("")
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.name.contains("link"))
            .all(|e| e.blocked)
    );
}
#[test]
fn swapping_parent_to_outside_symlink_never_reads_outside() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    f.service.mkdir("a").unwrap();
    uploaded(&f.service, "a/value", b"inside");
    let outside = f.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("value"), "outside secret").unwrap();
    let root = f.root.clone();
    let worker = std::thread::spawn(move || {
        for _ in 0..300 {
            fs::rename(root.join("a"), root.join("parked")).unwrap();
            symlink(&outside, root.join("a")).unwrap();
            std::thread::yield_now();
            fs::remove_file(root.join("a")).unwrap();
            fs::rename(root.join("parked"), root.join("a")).unwrap();
        }
    });
    for _ in 0..600 {
        if let Ok(text) = f.service.read("a/value") {
            assert_eq!(text.content, "inside");
        }
    }
    worker.join().unwrap();
}
#[test]
fn special_files_empty_directory_policy_limits_and_capacity() {
    let f = fixture();
    let special = f.root.join("fifo");
    let name = std::ffi::CString::new(special.to_str().unwrap()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(f.service.read("fifo").is_err());
    f.service.mkdir("nonempty").unwrap();
    uploaded(&f.service, "nonempty/x", b"x");
    assert!(f.service.remove("nonempty").is_err());
    let large = fs::File::create(f.root.join("large")).unwrap();
    large.set_len(TRANSFER_LIMIT + 1).unwrap();
    assert!(f.service.download("large").is_err());
    assert!(f.service.read("large").is_err());
    uploaded(&f.service, "small", b"x");
    let t = f.service.read("small").unwrap();
    assert_eq!(
        f.service
            .save("small", &t.revision, &"a".repeat(TEXT_LIMIT as usize + 1))
            .unwrap_err()
            .status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let permits = (0..4)
        .map(|_| f.service.permit().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        f.service.permit().unwrap_err().status,
        StatusCode::TOO_MANY_REQUESTS
    );
    drop(permits);
    assert!(f.service.permit().is_ok());
}
#[test]
fn service_credentials_are_blocked_and_listing_is_bounded() {
    let f = fixture();
    let secret = f.root.join("token");
    fs::write(&secret, "hidden").unwrap();
    let s = FileService::open(&f.root, &f.temp.path().join("audit2"), &[secret]).unwrap();
    assert!(s.read("token").is_err());
    assert!(s.remove("token").is_err());
    for i in 0..2005 {
        fs::write(f.root.join(format!("file{i}")), "").unwrap();
    }
    let list = s.list("").unwrap();
    assert!(list.truncated);
    assert_eq!(list.entries.len(), 2000);
}
#[tokio::test]
async fn file_api_upload_download_rejects_large_and_cleans_failed_stream() {
    let f = fixture();
    let r = request(
        &f,
        "POST",
        "/api/files/upload?path=test.txt",
        Body::from("payload"),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let r = request(
        &f,
        "GET",
        "/api/files/download?path=test.txt",
        Body::empty(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(to_bytes(r.into_body(), 1024).await.unwrap(), "payload");
    let stream = futures_util::stream::iter(vec![
        Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"partial")),
        Err(std::io::Error::other("connection closed")),
    ]);
    assert_eq!(
        request(
            &f,
            "POST",
            "/api/files/upload?path=partial",
            Body::from_stream(stream)
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(!f.root.join("partial").exists());
    assert_eq!(f.root.read_dir().unwrap().count(), 1);
    let r = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/files/upload?path=large")
                .header("authorization", &f.token)
                .header("content-length", TRANSFER_LIMIT + 1)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
}

#[cfg(unix)]
#[tokio::test]
async fn symlink_download_returns_404_without_os_error_text() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let outside = f.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "outside-secret").unwrap();
    symlink(outside.join("secret"), f.root.join("link-out.txt")).unwrap();
    symlink(&outside, f.root.join("loop-dir")).unwrap();
    // A self-referential directory symlink is the usual ELOOP source.
    symlink(f.root.join("loop-a"), f.root.join("loop-b")).unwrap();
    symlink(f.root.join("loop-b"), f.root.join("loop-a")).unwrap();

    for path in ["link-out.txt", "loop-dir/secret", "loop-a/secret"] {
        let response = request(
            &f,
            "GET",
            &format!("/api/files/download?path={path}"),
            Body::empty(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        let body = to_bytes(response.into_body(), 4096).await.unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(
            !text.contains("Too many levels")
                && !text.contains("os error")
                && !text.contains("symbolic link"),
            "{path} leaked OS error: {text}"
        );
        assert!(!text.contains("outside-secret"), "{path} leaked target");
    }
}

#[tokio::test]
async fn media_preview_is_authenticated_mime_checked_and_supports_single_ranges() {
    let f = fixture();
    let png = b"\x89PNG\r\n\x1a\npreview";
    uploaded(&f.service, "image.png", png);

    let response = request(
        &f,
        "GET",
        "/api/files/preview?path=image.png",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "image/png");
    assert_eq!(response.headers()["accept-ranges"], "bytes");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        &png[..]
    );

    uploaded(&f.service, "document.pdf", b"%PDF-1.7 preview");
    let response = request(
        &f,
        "GET",
        "/api/files/preview?path=document.pdf",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/pdf");
    assert!(
        response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'self'")
    );

    uploaded(&f.service, "recording.wav", b"RIFF\x04\x00\x00\x00WAVEfmt ");
    let response = request(
        &f,
        "GET",
        "/api/files/preview?path=recording.wav",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "audio/wav");
    assert_eq!(response.headers()["accept-ranges"], "bytes");

    uploaded(
        &f.service,
        "recording.mp3",
        b"ID3\x04\x00\x00\x00\x00\x00\x00",
    );
    let response = request(
        &f,
        "GET",
        "/api/files/preview?path=recording.mp3",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "audio/mpeg");

    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/files/preview?path=image.png")
                .header("authorization", &f.token)
                .header("range", "bytes=8-11")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(response.headers()["content-range"], "bytes 8-11/15");
    assert_eq!(response.headers()["content-length"], "4");
    assert_eq!(
        to_bytes(response.into_body(), 1024).await.unwrap(),
        &png[8..12]
    );

    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/files/preview?path=image.png")
                .header("authorization", &f.token)
                .header("range", "bytes=15-")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(response.headers()["content-range"], "bytes */15");

    uploaded(&f.service, "fake.png", b"not a png");
    assert_eq!(
        request(&f, "GET", "/api/files/preview?path=fake.png", Body::empty())
            .await
            .status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        f.router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/files/preview?path=image.png")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn file_mutations_need_auth_browser_csrf_and_explicit_confirmation() {
    let f = fixture();
    let r = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/files")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    let r = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/session")
                .header("origin", "http://127.0.0.1:9876")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"token":f.token.strip_prefix("Bearer ").unwrap()})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let cookie = r.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let data: serde_json::Value =
        serde_json::from_slice(&to_bytes(r.into_body(), 4096).await.unwrap()).unwrap();
    let csrf = data["data"]["csrf_token"].as_str().unwrap();
    for valid in [false, true] {
        let mut b = Request::builder()
            .method("POST")
            .uri("/api/files/mkdir")
            .header("cookie", &cookie)
            .header("origin", "http://127.0.0.1:9876")
            .header("content-type", "application/json");
        if valid {
            b = b.header("x-csrf-token", csrf);
        }
        let r = f
            .router
            .clone()
            .oneshot(b.body(Body::from("{\"path\":\"new\"}")).unwrap())
            .await
            .unwrap();
        assert_eq!(
            r.status(),
            if valid {
                StatusCode::OK
            } else {
                StatusCode::FORBIDDEN
            }
        );
    }
    assert_eq!(
        request(
            &f,
            "POST",
            "/api/files/delete",
            Body::from("{\"path\":\"new\"}")
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    assert!(f.root.join("new").exists());
    assert_eq!(
        request(
            &f,
            "POST",
            "/api/files/delete",
            Body::from("{\"path\":\"new\",\"confirm\":true}")
        )
        .await
        .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn html_runtime_is_short_lived_read_only_and_folder_scoped_without_a_session_cookie() {
    let f = fixture();
    fs::write(f.root.join("index.html"), "<h1>prototype</h1>").unwrap();
    fs::write(f.root.join("style.css"), "h1 { color: red }").unwrap();
    fs::write(f.root.join("secret.txt"), "outside preview").unwrap();
    let created = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/files/preview-runtime")
                .header("authorization", &f.token)
                .header("content-type", "application/json")
                .body(Body::from(r#"{"path":"index.html"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let result: serde_json::Value =
        serde_json::from_slice(&to_bytes(created.into_body(), 4096).await.unwrap()).unwrap();
    let token = result["data"]["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);

    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/__preview/{token}/index.html"))
                .header("origin", "null")
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(
        response.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("script-src 'unsafe-inline'")
    );
    assert_eq!(response.headers()["access-control-allow-origin"], "null");
    assert_eq!(
        to_bytes(response.into_body(), 4096).await.unwrap(),
        "<h1>prototype</h1>"
    );

    let css = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/__preview/{token}/style.css"))
                .header("origin", "null")
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(css.status(), StatusCode::OK);
    assert_eq!(css.headers()["content-type"], "text/css; charset=utf-8");

    for forbidden in ["../secret.txt", ".git/config"] {
        assert!(
            f.service.runtime_resource(token, forbidden).is_err(),
            "{forbidden} must stay outside the preview capability"
        );
    }
    let api_access = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/files?path=")
                .header("origin", "null")
                .header("sec-fetch-site", "cross-site")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        api_access.status(),
        StatusCode::FORBIDDEN,
        "opaque preview origin must not bypass normal API origin checks"
    );
    assert!(
        f.service.create_runtime_preview("secret.txt").is_err(),
        "non-HTML entry files cannot receive a runtime capability"
    );
}

async fn json_response(f: &Fixture, path: &str) -> (StatusCode, serde_json::Value) {
    let response = request(f, "GET", path, Body::empty()).await;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or_default())
}

#[tokio::test]
async fn nested_directory_under_startup_root_is_listed() {
    let f = fixture();
    let child = "review-packs/1010-Matt-ClaudeCode实战全流程";
    fs::create_dir_all(f.root.join(child)).unwrap();
    fs::write(f.root.join(child).join("note.txt"), "nested").unwrap();

    let encoded = format!("/api/files?path={}", urlencoding_path(child));
    let (status, json) = json_response(&f, &encoded).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["data"]["root_id"], "startup");
    assert_eq!(json["data"]["path"], child);
    let names: Vec<&str> = json["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert_eq!(names, vec!["note.txt"]);

    let explicit = format!(
        "/api/files?path={}",
        urlencoding_path(&format!("startup/{child}"))
    );
    let (status, json) = json_response(&f, &explicit).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["data"]["root_id"], "startup");
    assert_eq!(json["data"]["path"], child);

    let (status, text) = json_response(
        &f,
        &format!(
            "/api/files/text?path={}",
            urlencoding_path(&format!("{child}/note.txt"))
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{text}");
    assert_eq!(text["data"]["content"], "nested");

    let (status, missing) = json_response(
        &f,
        &format!(
            "/api/files?path={}",
            urlencoding_path("review-packs/missing")
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"]["code"], "file_not_found");
}

fn urlencoding_path(path: &str) -> String {
    let mut encoded = String::new();
    for byte in path.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(*byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}
