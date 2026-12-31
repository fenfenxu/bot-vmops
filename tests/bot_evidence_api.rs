use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{
        self, AppServices, AppState,
        bot_service::{BotLogQuery, BotResourceHistoryQuery, BotService},
    },
    audit::AuditQuery,
    auth,
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    },
    files::FileService,
    history::{HistoryConfig, HistoryHandle},
    model::unix_ms,
};
use serde_json::Value;
use std::{fs, path::PathBuf, time::Duration};
use tokio::sync::watch;
use tower::ServiceExt;

struct Fixture {
    router: axum::Router,
    service: BotService,
    files: FileService,
    history: HistoryHandle,
    bearer: String,
    root: PathBuf,
    _temp: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("files");
    fs::create_dir_all(root.join("logs")).unwrap();
    fs::create_dir_all(root.join("other-bot")).unwrap();
    fs::write(
        root.join("logs/app.log"),
        "1700000000 old-secret\nno timestamp\n1700000001 middle-secret\n1700000002 newest-secret\n",
    )
    .unwrap();
    fs::write(root.join("other-bot/private.log"), "private-secret\n").unwrap();
    let token_path = root.join("logs/token");
    let token = auth::load_or_create_token(&token_path).unwrap();
    let history = HistoryHandle::start(HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    })
    .await
    .unwrap();
    let files =
        FileService::open_with_history(&root, history.service.clone(), &[token_path]).unwrap();
    let make_bot = |id: &str, log_root: Option<&str>, supported: bool| BotDefinition {
        id: BotId::new(id).unwrap(),
        name: id.into(),
        adapter_kind: "generic".into(),
        working_dir: String::new(),
        log_root: log_root.map(str::to_owned),
        match_conditions: BotMatchConditions::default(),
        capabilities: if supported {
            AdapterCapabilities {
                process_discovery: CapabilityStatus::Supported,
                resource_usage: CapabilityStatus::Supported,
                logs: CapabilityStatus::Supported,
                diagnostics: CapabilityStatus::Supported,
            }
        } else {
            AdapterCapabilities::unsupported_all("fixture unsupported")
        },
    };
    let registry = BotRegistry::new(vec![
        make_bot("active", Some("logs"), true),
        make_bot("no-root", None, true),
        make_bot("unsupported", Some("logs"), false),
    ])
    .unwrap();
    let service =
        BotService::new(registry, history.service.clone()).with_files(Some(files.clone()));
    let (_, snapshots) = watch::channel(None);
    let router = api::router_with_services(
        AppState {
            snapshots,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://localhost".into(),
            web_origin: "http://localhost".into(),
            roots: None,
        },
        token.clone(),
        AppServices {
            files: Some(files.clone()),
            history: Some(history.service.clone()),
            bots: Some(service.clone()),
            ..AppServices::default()
        },
    );
    Fixture {
        router,
        service,
        files,
        history,
        bearer: token.bearer(),
        root,
        _temp: temp,
    }
}

impl Fixture {
    async fn send(
        &self,
        path: &str,
        bearer: Option<&str>,
        origin: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Request::builder().uri(path);
        if let Some(bearer) = bearer {
            request = request.header("authorization", bearer);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = self
            .router
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }

    async fn get(&self, path: &str) -> (StatusCode, Value) {
        self.send(path, Some(&self.bearer), None).await
    }

    async fn audit(&self) -> bot_vm_ops::audit::AuditResult {
        self.history
            .service
            .query_audit(AuditQuery {
                from: 0,
                to: unix_ms() + 1000,
                limit: 200,
                cursor: None,
                operation: Some("download".into()),
                outcome: None,
            })
            .await
            .unwrap()
    }
}

fn diagnosis_query() -> String {
    let now = unix_ms();
    format!("from={}&to={now}&limit=100", now - 300_000)
}

#[tokio::test]
async fn temporary_http_server_returns_bounded_logs_and_diagnosis_missing_evidence() {
    let f = fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = f.router.clone();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = reqwest::Client::new();
    for (path, is_logs) in [
        (
            "/api/bots/active/logs?path=app.log&tail_lines=1&max_bytes=100".to_owned(),
            true,
        ),
        (
            format!("/api/bots/active/diagnose?{}", diagnosis_query()),
            false,
        ),
    ] {
        let response = client
            .get(format!("http://{address}{path}"))
            .header("authorization", &f.bearer)
            .header("host", "localhost")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["schema_version"], 1);
        if is_logs {
            assert_eq!(body["data"]["lines"][0]["text"], "1700000002 newest-secret");
            assert_eq!(body["data"]["lines"].as_array().unwrap().len(), 1);
            assert_eq!(body["data"]["truncated"], true);
        } else {
            assert_eq!(body["data"]["bot_id"], "active");
            assert!(body["data"]["observed_window"].is_null());
            assert!(
                !body["data"]["unavailable_metrics"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(body["data"]["findings"][0]["kind"], "insufficient_evidence");
        }
    }
    server.abort();
    let audit = f.audit().await;
    assert_eq!(audit.items.len(), 4);
    assert!(audit.items.iter().all(|item| item.actor == "cli"));
    assert_eq!(
        audit
            .items
            .iter()
            .filter(|item| item.outcome == "success")
            .count(),
        2
    );
    assert!(!serde_json::to_string(&audit).unwrap().contains("secret"));
    f.history.stop().await.unwrap();
}

#[tokio::test]
async fn log_byte_and_time_limits_and_diagnosis_window_are_preserved() {
    let f = fixture().await;
    let (status, bytes) = f
        .get("/api/bots/active/logs?path=app.log&max_bytes=25")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(bytes["data"]["returned_bytes"].as_u64().unwrap() <= 25);
    assert_eq!(bytes["data"]["truncated"], true);
    let (status, timed) = f.get("/api/bots/active/logs?path=app.log&since_unix_ms=1700000001000&until_unix_ms=1700000001000").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(timed["data"]["lines"].as_array().unwrap().len(), 1);
    assert_eq!(
        timed["data"]["lines"][0]["text"],
        "1700000001 middle-secret"
    );
    assert_eq!(timed["data"]["skipped_without_timestamp"], 1);
    let now = unix_ms();
    let (status, diagnosis) = f
        .get(&format!(
            "/api/bots/active/diagnose?from={}&to={now}&limit=1",
            now - 60_000
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        diagnosis["data"]["analysis_window"]["from_unix_ms"],
        now - 60_000
    );
    assert_eq!(diagnosis["data"]["analysis_window"]["to_unix_ms"], now);
    f.history.stop().await.unwrap();
}

#[tokio::test]
async fn diagnosis_returns_persisted_evidence_and_marks_query_truncation() {
    use bot_vm_ops::{
        bot::process::{AssociationStatus, BotResourceBatch, BotResourceSample, ProcessIdentity},
        model::{CgroupResourceMetrics, CgroupResourceScope, CgroupResourceUsage},
    };
    let f = fixture().await;
    let now = unix_ms();
    let start = now - 150_000;
    for index in 0..5 {
        let at = start + index * 30_000;
        f.history.service.record_bot_batch(&BotResourceBatch {
            sampled_at_unix_ms: at,
            samples: vec![BotResourceSample {
                bot_id: BotId::new("active").unwrap(),
                sampled_at_unix_ms: at,
                generation: Some(ProcessIdentity {
                    pid: 123,
                    start_time_unix_seconds: 10,
                }),
                association: AssociationStatus::Associated,
                cgroup: CgroupResourceUsage::Available {
                    metrics: CgroupResourceMetrics {
                        sampled_at_unix_ms: at,
                        scope: CgroupResourceScope::Current {
                            path: "/fixture".into(),
                        },
                        cpu_usage_usec_total: 100,
                        cpu_percent: Some(95.0),
                        memory_current_bytes: (100 + index * 20) * 1024 * 1024,
                        memory_limit_bytes: Some(1024 * 1024 * 1024),
                    },
                },
                tree_rss_bytes: None,
                rss_accounting: None,
                tree_rss_sampled_at_unix_ms: None,
                process_count: None,
                desktop: bot_vm_ops::bot::process::DesktopStack::default(),
            }],
            events: Vec::new(),
        });
    }
    let (status, history) = f
        .get(&format!("/api/bots/active/history?from={start}&to={now}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    let records = history["data"]["records"].as_array().unwrap();
    assert_eq!(records.len(), 5);
    for record in records {
        for field in [
            "tree_rss_bytes",
            "rss_accounting",
            "tree_rss_sampled_at_unix_ms",
        ] {
            assert_eq!(record["sample"].get(field), Some(&Value::Null), "{field}");
        }
    }
    let (status, full) = f
        .get(&format!("/api/bots/active/diagnose?from={start}&to={now}"))
        .await;
    assert_eq!(status, StatusCode::OK);
    let growth = full["data"]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|finding| finding["kind"] == "sustained_memory_growth")
        .expect("persisted samples must produce the B06 growth evidence");
    assert_eq!(growth["evidence"][0]["sample_count"], 5);
    assert_eq!(full["data"]["observed_window"]["from_unix_ms"], start);
    assert_eq!(
        full["data"]["observed_window"]["to_unix_ms"],
        start + 120_000
    );
    let (status, limited) = f
        .get(&format!(
            "/api/bots/active/diagnose?from={start}&to={now}&limit=1"
        ))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(limited["data"]["input_truncated"], true);
    assert!(
        !limited["data"]["unavailable_metrics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let audit = serde_json::to_string(&f.audit().await).unwrap();
    assert!(!audit.contains("sustained_memory_growth"));
    assert!(!audit.contains("memory_current_bytes"));
    f.history.stop().await.unwrap();
}

#[tokio::test]
async fn browser_session_can_read_both_endpoints_and_is_audited_as_web() {
    let f = fixture().await;
    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/session")
                .header("origin", "http://localhost")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"token": f.bearer.strip_prefix("Bearer ").unwrap()})
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap();
    for path in [
        "/api/bots/active/logs?path=app.log".to_owned(),
        format!("/api/bots/active/diagnose?{}", diagnosis_query()),
    ] {
        let response = f
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("cookie", cookie)
                    .header("origin", "http://localhost")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }
    let audit = f.audit().await;
    assert_eq!(audit.items.len(), 4);
    assert!(audit.items.iter().all(|item| item.actor == "web"));
    f.history.stop().await.unwrap();
}

#[tokio::test]
async fn authentication_origin_invalid_ranges_and_path_escapes_are_denied_and_audited() {
    use std::os::unix::fs::symlink;
    let f = fixture().await;
    symlink(f.root.join("other-bot"), f.root.join("logs/link")).unwrap();
    for endpoint in [
        "logs?path=app.log".to_owned(),
        format!("diagnose?{}", diagnosis_query()),
    ] {
        let path = format!("/api/bots/active/{endpoint}");
        for token in [None, Some("Bearer wrong")] {
            assert_eq!(f.send(&path, token, None).await.0, StatusCode::UNAUTHORIZED);
        }
        assert_eq!(
            f.send(&path, Some(&f.bearer), Some("https://evil.example"))
                .await
                .0,
            StatusCode::FORBIDDEN
        );
    }
    for query in [
        "tail_lines=0",
        "tail_lines=1001",
        "max_bytes=0",
        "max_bytes=1048577",
        "since_unix_ms=2&until_unix_ms=1",
        "tail_lines=invalid",
        "extra=secret",
    ] {
        assert_eq!(
            f.get(&format!("/api/bots/active/logs?path=app.log&{query}"))
                .await
                .0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
    for path in [
        "../other-bot/private.log",
        "/other-bot/private.log",
        "link/private.log",
        "token",
    ] {
        assert!(
            !f.get(&format!("/api/bots/active/logs?path={path}"))
                .await
                .0
                .is_success(),
            "{path}"
        );
    }
    let now = unix_ms();
    for query in [
        format!("from={now}&to={now}"),
        format!("from={}&to={now}", now + 1),
        format!("from=1&to={now}"),
        format!("from={now}&to={}", now + 120_000),
        format!("from={}&to={now}&limit=0", now - 1000),
        format!("from={}&to={now}&limit=2001", now - 1000),
        "from=bad&to=bad".into(),
        "extra=secret".into(),
    ] {
        let (status, body) = f.get(&format!("/api/bots/active/diagnose?{query}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
    }
    let audit = f.audit().await;
    assert!(
        audit
            .items
            .iter()
            .any(|item| item.actor == "anonymous" && item.outcome == "denied")
    );
    assert!(
        audit
            .items
            .iter()
            .filter(|item| item.outcome != "attempt")
            .all(|item| matches!(item.outcome.as_str(), "denied" | "failure"))
    );
    assert!(!serde_json::to_string(&audit).unwrap().contains("secret"));
    let db = f._temp.path().join("history.sqlite");
    f.history.stop().await.unwrap();
    let connection = rusqlite::Connection::open(db).unwrap();
    let bad_correlations: i64 = connection.query_row("SELECT COUNT(*) FROM (SELECT correlation_id FROM operation_audit GROUP BY correlation_id HAVING COUNT(*) != 2 OR SUM(outcome='attempt') != 1 OR SUM(outcome IN ('denied', 'failure')) != 1)", [], |row| row.get(0)).unwrap();
    assert_eq!(bad_correlations, 0);
}

#[tokio::test]
async fn missing_capabilities_sources_and_file_capacity_return_explicit_errors() {
    let f = fixture().await;
    for (path, expected) in [
        (
            "/api/bots/missing/logs?path=app.log".into(),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("/api/bots/missing/diagnose?{}", diagnosis_query()),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/bots/active/logs?path=missing.log".into(),
            StatusCode::NOT_FOUND,
        ),
        (
            "/api/bots/no-root/logs?path=app.log".into(),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            "/api/bots/unsupported/logs?path=app.log".into(),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
        (
            format!("/api/bots/unsupported/diagnose?{}", diagnosis_query()),
            StatusCode::SERVICE_UNAVAILABLE,
        ),
    ] {
        assert_eq!(f.get(&path).await.0, expected, "{path}");
    }
    let permits = (0..4)
        .map(|_| f.files.permit().unwrap())
        .collect::<Vec<_>>();
    let (status, body) = f.get("/api/bots/active/logs?path=app.log").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["error"]["code"], "file_busy");
    drop(permits);
    assert_eq!(
        f.get("/api/bots/active/logs?path=app.log").await.0,
        StatusCode::OK
    );
    assert!(
        f.audit()
            .await
            .items
            .iter()
            .any(|item| item.outcome == "failure")
    );
    f.history.stop().await.unwrap();
}

#[tokio::test]
async fn audit_storage_failure_withholds_evidence() {
    let f = fixture().await;
    let connection = rusqlite::Connection::open(f._temp.path().join("history.sqlite")).unwrap();
    connection.execute_batch("CREATE TRIGGER reject_audit BEFORE INSERT ON operation_audit BEGIN SELECT RAISE(FAIL, 'injected audit failure'); END;").unwrap();
    let (status, body) = f.get("/api/bots/active/logs?path=app.log").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "audit_unavailable");
    assert!(!body.to_string().contains("secret"));
    connection
        .execute_batch("DROP TRIGGER reject_audit;")
        .unwrap();
    connection.execute_batch("CREATE TRIGGER reject_terminal BEFORE INSERT ON operation_audit WHEN NEW.outcome='success' BEGIN SELECT RAISE(FAIL, 'injected final audit failure'); END;").unwrap();
    for path in [
        "/api/bots/active/logs?path=app.log".to_owned(),
        format!("/api/bots/active/diagnose?{}", diagnosis_query()),
    ] {
        let (status, body) = f.get(&path).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "audit_unavailable");
        assert!(body["data"].is_null());
        assert!(!body.to_string().contains("secret"));
    }
    connection
        .execute_batch("DROP TRIGGER reject_terminal;")
        .unwrap();
    f.history.stop().await.unwrap();
}

#[test]
fn actual_log_read_and_diagnosis_wait_for_blocking_pool_while_tokio_remains_responsive() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    runtime.block_on(async {
        let f = fixture().await;
        for diagnosis in [false, true] {
            let (entered, started) = std::sync::mpsc::sync_channel(1);
            let (release, released) = std::sync::mpsc::sync_channel(1);
            let blocker = tokio::task::spawn_blocking(move || {
                entered.send(()).unwrap();
                released.recv_timeout(Duration::from_secs(5)).unwrap();
            });
            started.recv_timeout(Duration::from_secs(2)).unwrap();
            let service = f.service.clone();
            let read = tokio::spawn(async move {
                let id = BotId::new("active").unwrap();
                if diagnosis {
                    let now = unix_ms();
                    service
                        .diagnose(
                            &id,
                            BotResourceHistoryQuery {
                                from: now - 60_000,
                                to: now,
                                limit: 100,
                            },
                        )
                        .await
                        .map(|_| ())
                } else {
                    service
                        .logs(
                            &id,
                            BotLogQuery {
                                path: "app.log".into(),
                                tail_lines: 1,
                                max_bytes: 1024,
                                since_unix_ms: None,
                                until_unix_ms: None,
                            },
                        )
                        .await
                        .map(|_| ())
                }
            });
            tokio::time::sleep(Duration::from_millis(30)).await;
            assert!(
                !read.is_finished(),
                "evidence work must use the occupied blocking pool"
            );
            release.send(()).unwrap();
            tokio::time::timeout(Duration::from_secs(2), read)
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            blocker.await.unwrap();
        }
        f.history.stop().await.unwrap();
    });
}
