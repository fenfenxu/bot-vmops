use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    history::{HistoryConfig, HistoryHandle},
    model::{ProcessIdentity, Snapshot, SystemMetrics, unix_ms},
    process_control::{
        ProcessControlError, ProcessControlService, ProcessSignal, ProcessSignalBackend,
    },
};
use rusqlite::Connection;
use std::{
    collections::HashMap,
    process::{Child, Command},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::sync::watch;
use tower::ServiceExt;

const CHILD_MODE: &str = "BOT_VM_OPS_TEST_SIGNAL_CHILD";

#[derive(Clone)]
enum FakeBehavior {
    RejectBeforeAuthorization(ProcessControlError),
    FinishAfterAuthorization(Result<(), ProcessControlError>),
}

#[derive(Clone)]
struct FakeBackend {
    behavior: FakeBehavior,
    send_calls: Arc<AtomicUsize>,
}

impl ProcessSignalBackend for FakeBackend {
    fn send(
        &self,
        _identity: ProcessIdentity,
        _signal: ProcessSignal,
        on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
    ) -> Result<(), ProcessControlError> {
        match &self.behavior {
            FakeBehavior::RejectBeforeAuthorization(error) => Err(error.clone()),
            FakeBehavior::FinishAfterAuthorization(result) => {
                on_authorized()?;
                self.send_calls.fetch_add(1, Ordering::SeqCst);
                result.clone()
            }
        }
    }
}

struct Fixture {
    router: axum::Router,
    token: String,
    history: HistoryHandle,
    database: std::path::PathBuf,
    send_calls: Arc<AtomicUsize>,
    _temp: tempfile::TempDir,
    _snapshot_sender: watch::Sender<Option<Arc<Snapshot>>>,
}

async fn fixture(behavior: FakeBehavior) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let token_file = temp.path().join("token");
    let token = auth::load_or_create_token(&token_file).unwrap();
    let database = temp.path().join("history.sqlite");
    let history = HistoryHandle::start(HistoryConfig {
        path: database.clone(),
        retention_days: 30,
    })
    .await
    .unwrap();
    let sampled_at_unix_ms = unix_ms();
    let snapshot = Snapshot {
        collected_at: Instant::now(),
        system: SystemMetrics {
            sampled_at_unix_ms,
            platform: "test".into(),
            architecture: "test".into(),
            scope: "visible_os".into(),
            uptime_seconds: 1,
            cpu_count: 1,
            cpu_percent: Some(10.0),
            memory_total_bytes: Some(1024),
            memory_used_bytes: Some(128),
            memory_available_bytes: Some(896),
            swap_total_bytes: Some(0),
            swap_used_bytes: Some(0),
            load_average: [0.0; 3],
            disks_sampled_at_unix_ms: sampled_at_unix_ms,
            disks: Arc::new(Vec::new()),
            networks: Vec::new(),
        },
        processes_sampled_at_unix_ms: sampled_at_unix_ms,
        processes_total: 0,
        processes: Arc::new(Vec::new()),
        process_threads: Arc::new(HashMap::new()),
        bot_samples: Arc::new(Vec::new()),
        main_desktop: None,
    };
    let (snapshot_sender, snapshots) = watch::channel(Some(Arc::new(snapshot)));
    let send_calls = Arc::new(AtomicUsize::new(0));
    let control = ProcessControlService::new(FakeBackend {
        behavior,
        send_calls: send_calls.clone(),
    });
    let router = api::router_with_services(
        AppState {
            snapshots,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            history: Some(history.service.clone()),
            process_control: Some(control),
            ..AppServices::default()
        },
    );
    Fixture {
        router,
        token: token.bearer(),
        history,
        database,
        send_calls,
        _temp: temp,
        _snapshot_sender: snapshot_sender,
    }
}

async fn signal_request(
    fixture: &Fixture,
    body: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/processes/424242/signal")
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", token);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let json =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    (status, json)
}

fn audit_rows(
    path: &std::path::Path,
) -> Vec<(String, String, String, Option<String>, String, String)> {
    let connection = Connection::open(path).unwrap();
    let mut statement = connection
        .prepare(
            "SELECT correlation_id, operation, path, destination, outcome, actor
             FROM operation_audit WHERE operation='process_signal' ORDER BY sequence",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

fn spawn_test_child() -> Child {
    Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg("temporary_signal_child_helper")
        .arg("--nocapture")
        .env(CHILD_MODE, "1")
        .spawn()
        .expect("spawn isolated child test process")
}

fn child_start_time(pid: u32) -> Option<u64> {
    let process_id = sysinfo::Pid::from_u32(pid);
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[process_id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system
        .process(process_id)
        .filter(|process| process.exists())
        .map(|process| process.start_time())
        .filter(|start_time| *start_time > 0)
}

fn wait_for_child_identity(pid: u32) -> ProcessIdentity {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(start_time_unix_seconds) = child_start_time(pid) {
            return ProcessIdentity {
                pid,
                start_time_unix_seconds,
            };
        }
        assert!(Instant::now() < deadline, "temporary child did not appear");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn temporary_signal_child_helper() {
    if std::env::var_os(CHILD_MODE).is_some() {
        loop {
            std::thread::sleep(Duration::from_secs(30));
        }
    }
}

#[test]
fn signal_names_are_a_finite_allowlist() {
    for signal in ["HUP", "INT", "TERM", "KILL"] {
        let parsed: ProcessSignal = serde_json::from_str(&format!("\"{signal}\"")).unwrap();
        assert_eq!(parsed.as_str(), signal);
    }
    for signal in ["0", "USR1", "STOP", "sh -c id", "TERM; id"] {
        assert!(serde_json::from_str::<ProcessSignal>(&format!("\"{signal}\"")).is_err());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn identity_change_does_not_signal_the_temporary_child() {
    let mut child = spawn_test_child();
    let current = wait_for_child_identity(child.id());
    let wrong = ProcessIdentity {
        start_time_unix_seconds: current.start_time_unix_seconds.saturating_add(1),
        ..current
    };
    let mut authorized = false;
    let error = ProcessControlService::system()
        .send(wrong, ProcessSignal::Term, &mut || {
            authorized = true;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error, ProcessControlError::IdentityChanged);
    assert!(
        !authorized,
        "an identity mismatch must not pass permission checks"
    );
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    let _ = child.wait();
}

#[cfg(target_os = "linux")]
#[test]
fn term_signals_only_the_matching_temporary_child() {
    use std::os::unix::process::ExitStatusExt;

    let mut child = spawn_test_child();
    let identity = wait_for_child_identity(child.id());
    let mut authorized = false;
    ProcessControlService::system()
        .send(identity, ProcessSignal::Term, &mut || {
            authorized = true;
            Ok(())
        })
        .unwrap();
    assert!(authorized);
    let status = child.wait().unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[cfg(all(unix, not(target_os = "linux")))]
#[test]
fn unsupported_unix_signaling_fails_closed_for_the_temporary_child() {
    let mut child = spawn_test_child();
    let identity = wait_for_child_identity(child.id());
    let mut authorized = false;
    let error = ProcessControlService::system()
        .send(identity, ProcessSignal::Term, &mut || {
            authorized = true;
            Ok(())
        })
        .unwrap_err();
    assert_eq!(error, ProcessControlError::Unsupported);
    assert!(!authorized);
    assert!(child.try_wait().unwrap().is_none());
    child.kill().unwrap();
    let _ = child.wait();
}

#[tokio::test]
async fn allowed_signal_persists_attempt_permission_and_execution() {
    let fixture = fixture(FakeBehavior::FinishAfterAuthorization(Ok(()))).await;
    let (status, body) = signal_request(
        &fixture,
        r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["data"]["result"], "sent");
    assert_eq!(fixture.send_calls.load(Ordering::SeqCst), 1);
    let rows = audit_rows(&fixture.database);
    assert_eq!(
        rows.iter().map(|row| row.4.as_str()).collect::<Vec<_>>(),
        vec!["attempt", "allowed", "success"]
    );
    assert!(rows.iter().all(|row| row.0 == rows[0].0));
    assert_eq!(rows[2].2, "process:424242@12345");
    assert_eq!(rows[2].3.as_deref(), Some("TERM"));
    assert_eq!(rows[2].5, "cli");
    drop(fixture.history);
}

#[tokio::test]
async fn final_audit_failure_reports_an_unknown_signal_result() {
    let fixture = fixture(FakeBehavior::FinishAfterAuthorization(Ok(()))).await;
    let connection = Connection::open(&fixture.database).unwrap();
    connection
        .execute_batch(
            "CREATE TRIGGER fail_process_signal_success
             BEFORE INSERT ON operation_audit
             WHEN NEW.operation='process_signal' AND NEW.outcome='success'
             BEGIN SELECT RAISE(FAIL, 'injected final audit failure'); END;",
        )
        .unwrap();
    drop(connection);

    let (status, body) = signal_request(
        &fixture,
        r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"]["code"], "process_signal_result_unknown");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("may have been sent")
    );
    assert_eq!(fixture.send_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        audit_rows(&fixture.database)
            .iter()
            .map(|row| row.4.as_str())
            .collect::<Vec<_>>(),
        vec!["attempt", "allowed"]
    );
    drop(fixture.history);
}

#[tokio::test]
async fn permission_denial_exit_race_and_unsupported_platform_are_audited() {
    let scenarios = [
        (
            FakeBehavior::RejectBeforeAuthorization(ProcessControlError::PermissionDenied),
            StatusCode::FORBIDDEN,
            "process_permission_denied",
            "permission_denied",
            0,
        ),
        (
            FakeBehavior::FinishAfterAuthorization(Err(ProcessControlError::ProcessExited)),
            StatusCode::CONFLICT,
            "process_exited",
            "process_exited",
            1,
        ),
        (
            FakeBehavior::RejectBeforeAuthorization(ProcessControlError::Unsupported),
            StatusCode::NOT_IMPLEMENTED,
            "process_signal_unsupported",
            "unsupported",
            0,
        ),
        (
            FakeBehavior::RejectBeforeAuthorization(ProcessControlError::ProcessNotFound),
            StatusCode::NOT_FOUND,
            "process_not_found",
            "process_not_found",
            0,
        ),
        (
            FakeBehavior::RejectBeforeAuthorization(ProcessControlError::IdentityChanged),
            StatusCode::CONFLICT,
            "process_identity_changed",
            "identity_changed",
            0,
        ),
        (
            FakeBehavior::RejectBeforeAuthorization(ProcessControlError::IdentityUnavailable),
            StatusCode::SERVICE_UNAVAILABLE,
            "process_identity_unavailable",
            "identity_unavailable",
            0,
        ),
    ];
    for (behavior, expected_status, expected_code, expected_detail, send_calls) in scenarios {
        let fixture = fixture(behavior).await;
        let (status, body) = signal_request(
            &fixture,
            r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
            Some(&fixture.token),
        )
        .await;
        assert_eq!(status, expected_status, "{body}");
        assert_eq!(body["error"]["code"], expected_code);
        assert_eq!(fixture.send_calls.load(Ordering::SeqCst), send_calls);
        let rows = audit_rows(&fixture.database);
        assert_eq!(rows.last().unwrap().4, "denied");
        let expected_destination = format!("TERM:{expected_detail}");
        assert_eq!(
            rows.last().unwrap().3.as_deref(),
            Some(expected_destination.as_str())
        );
        drop(fixture.history);
    }
}

#[tokio::test]
async fn authentication_and_csrf_rejections_are_audited_without_signaling() {
    let fixture = fixture(FakeBehavior::FinishAfterAuthorization(Ok(()))).await;
    let (status, _) = signal_request(
        &fixture,
        r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let raw_token = fixture.token.strip_prefix("Bearer ").unwrap();
    let login = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/session")
                .header("origin", "http://127.0.0.1:9876")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"token":raw_token}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let response = fixture
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/processes/424242/signal")
                .header("origin", "http://127.0.0.1:9876")
                .header("cookie", cookie)
                .header("content-type", "application/json")
                .body(Body::from(
                    r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(fixture.send_calls.load(Ordering::SeqCst), 0);
    let rows = audit_rows(&fixture.database);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.4 == "denied"));
    assert_eq!(rows[0].3.as_deref(), Some("http_401"));
    assert_eq!(rows[1].3.as_deref(), Some("http_403"));
    drop(fixture.history);
}

#[tokio::test]
async fn arbitrary_signal_or_shell_fields_are_rejected_and_persistently_denied() {
    let fixture = fixture(FakeBehavior::FinishAfterAuthorization(Ok(()))).await;
    for body in [
        r#"{"start_time_unix_seconds":12345,"signal":"sh -c id"}"#,
        r#"{"start_time_unix_seconds":12345,"signal":"TERM","command":"id"}"#,
    ] {
        let (status, _) = signal_request(&fixture, body, Some(&fixture.token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(fixture.send_calls.load(Ordering::SeqCst), 0);
    let rows = audit_rows(&fixture.database);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row.4 == "denied"));
    drop(fixture.history);
}

#[tokio::test]
async fn missing_durable_attempt_audit_prevents_signaling() {
    let fixture = fixture(FakeBehavior::FinishAfterAuthorization(Ok(()))).await;
    Connection::open(&fixture.database)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_signal_audit BEFORE INSERT ON operation_audit
             WHEN NEW.operation='process_signal'
             BEGIN SELECT RAISE(FAIL, 'injected signal audit failure'); END;",
        )
        .unwrap();
    let (status, body) = signal_request(
        &fixture,
        r#"{"start_time_unix_seconds":12345,"signal":"TERM"}"#,
        Some(&fixture.token),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(body["error"]["code"], "audit_unavailable");
    assert_eq!(fixture.send_calls.load(Ordering::SeqCst), 0);
    assert!(audit_rows(&fixture.database).is_empty());
    drop(fixture.history);
}
