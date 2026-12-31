#![cfg(unix)]

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
    response::Response,
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    files::FileService,
    history::{HistoryConfig, HistoryHandle},
    roots::{RootConfig, RootMode, RootPurpose, RootsDocument},
    roots_registry::RootsRegistry,
};
use rusqlite::Connection;
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc, time::Duration};
use tower::ServiceExt;

fn sqlite_audit_rows(path: &std::path::Path) -> Vec<(String, String, String)> {
    let connection = Connection::open(path).unwrap();
    let mut statement = connection
        .prepare("SELECT correlation_id, operation, outcome FROM operation_audit ORDER BY sequence")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

struct ReadOnlyRoot {
    _temp: tempfile::TempDir,
    path: PathBuf,
    original_mode: u32,
}

impl ReadOnlyRoot {
    fn new() -> Self {
        assert_ne!(
            unsafe { libc::geteuid() },
            0,
            "permission behavior requires an ordinary user"
        );

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("authorized-root");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("source.txt"), "original").unwrap();
        fs::set_permissions(path.join("source.txt"), fs::Permissions::from_mode(0o444)).unwrap();

        let original_mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
        Self {
            _temp: temp,
            path,
            original_mode,
        }
    }
}

impl Drop for ReadOnlyRoot {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.original_mode));
    }
}

struct Fixture {
    readonly: ReadOnlyRoot,
    service: FileService,
    router: axum::Router,
    token: String,
    _sender: tokio::sync::watch::Sender<Option<Arc<bot_vm_ops::model::Snapshot>>>,
}

fn fixture() -> Fixture {
    let readonly = ReadOnlyRoot::new();
    let temp = readonly._temp.path();
    let token_file = temp.join("token");
    let token = auth::load_or_create_token(&token_file).unwrap();
    let service =
        FileService::open(&readonly.path, &temp.join("audit.jsonl"), &[token_file]).unwrap();
    let (sender, snapshots) = tokio::sync::watch::channel(None);
    let mut roots_doc = RootsDocument::default();
    let root_id = "startup";
    roots_doc
        .add(RootConfig {
            id: root_id.into(),
            path: readonly.path.canonicalize().unwrap(),
            label: "ReadOnly".into(),
            mode: RootMode::ReadOnly,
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
        readonly,
        service,
        router,
        token: token.bearer(),
        _sender: sender,
    }
}

async fn request(fixture: &Fixture, method: &str, uri: &str, body: Body) -> Response {
    fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", &fixture.token)
                .header("content-type", "application/json")
                .body(body)
                .unwrap(),
        )
        .await
        .unwrap()
}

async fn assert_permission_denied(response: Response) {
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["error"]["code"], "file_permission_denied");
}

#[tokio::test]
async fn readonly_root_allows_reads_and_rejects_http_writes_without_artifacts() {
    let fixture = fixture();

    let response = request(&fixture, "GET", "/api/files?path=", Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let response = request(
        &fixture,
        "GET",
        "/api/files/text?path=source.txt",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let text: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(text["data"]["content"], "original");
    let response = request(
        &fixture,
        "GET",
        "/api/files/download?path=source.txt",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        to_bytes(response.into_body(), 4096).await.unwrap(),
        "original"
    );

    assert_permission_denied(
        request(
            &fixture,
            "POST",
            "/api/files/upload?path=uploaded.txt",
            Body::from("upload"),
        )
        .await,
    )
    .await;

    let revision = fixture.service.read("source.txt").unwrap().revision;
    assert_permission_denied(
        request(
            &fixture,
            "PUT",
            "/api/files/text",
            Body::from(
                serde_json::json!({"path":"source.txt","revision":revision,"content":"changed"})
                    .to_string(),
            ),
        )
        .await,
    )
    .await;
    assert_permission_denied(
        request(
            &fixture,
            "POST",
            "/api/files/mkdir",
            Body::from(serde_json::json!({"path":"created"}).to_string()),
        )
        .await,
    )
    .await;
    assert_permission_denied(
        request(
            &fixture,
            "POST",
            "/api/files/move",
            Body::from(
                serde_json::json!({"path":"source.txt","destination":"moved.txt","confirm":true})
                    .to_string(),
            ),
        )
        .await,
    )
    .await;
    assert_permission_denied(
        request(
            &fixture,
            "POST",
            "/api/files/delete",
            Body::from(serde_json::json!({"path":"source.txt","confirm":true}).to_string()),
        )
        .await,
    )
    .await;

    assert_eq!(
        fs::read_to_string(fixture.readonly.path.join("source.txt")).unwrap(),
        "original"
    );
    assert!(!fixture.readonly.path.join("uploaded.txt").exists());
    assert!(!fixture.readonly.path.join("created").exists());
    assert!(!fixture.readonly.path.join("moved.txt").exists());
    let entries = fs::read_dir(&fixture.readonly.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(entries, vec!["source.txt".to_owned()]);

    let audit = fs::read_to_string(fixture.readonly._temp.path().join("audit.jsonl")).unwrap();
    let events = audit
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .collect::<Vec<_>>();
    for operation in ["upload", "edit", "mkdir", "move", "delete"] {
        assert!(
            events
                .iter()
                .any(|event| { event["operation"] == operation && event["outcome"] == "attempt" }),
            "missing audit attempt for {operation}: {events:?}"
        );
    }
}

#[tokio::test]
async fn rejected_upload_records_correlated_sqlite_attempt_allowed_and_failure() {
    let temp = tempfile::tempdir().unwrap();
    let config = HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    };
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();

    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    let result = files.begin_upload("unwritable");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let error = result
        .err()
        .expect("upload should fail in a read-only directory");
    assert_eq!(error.code, "file_permission_denied");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

    drop(files);
    history.stop().await.unwrap();
    let rows = sqlite_audit_rows(&config.path);
    assert_eq!(
        rows.iter()
            .map(|row| (row.1.as_str(), row.2.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("upload", "attempt"),
            ("upload", "allowed"),
            ("upload", "failure"),
        ]
    );
    assert!(rows.iter().all(|row| row.0 == rows[0].0));
}
