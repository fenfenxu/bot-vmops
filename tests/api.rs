use axum::{
    body::{Body, to_bytes},
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    collector::Collector,
    config::CollectorConfig,
    model::Snapshot,
};
use std::{
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;
use tower::ServiceExt;

struct Fixture {
    router: axum::Router,
    token: String,
    _sender: watch::Sender<Option<Arc<Snapshot>>>,
}

fn fixture(stale: bool) -> Fixture {
    fixture_with_web_origin(stale, "http://127.0.0.1:9876")
}

fn fixture_with_web_origin(stale: bool, web_origin: &str) -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let token = auth::load_or_create_token(&temp.path().join("token")).unwrap();
    let mut snapshot = Collector::new().sample(&CollectorConfig::default());
    snapshot.system.cpu_percent = Some(10.0);
    if stale {
        snapshot.collected_at = Instant::now() - Duration::from_secs(20);
    }
    let (sender, receiver) = watch::channel(Some(Arc::new(snapshot)));
    let router = api::router(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: web_origin.into(),
            roots: None,
        },
        token.clone(),
    );
    Fixture {
        router,
        token: token.bearer(),
        _sender: sender,
    }
}

async fn request(
    fixture: &Fixture,
    path: &str,
    token: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut builder = Request::builder().uri(path);
    if let Some(token) = token {
        builder = builder.header("Authorization", token);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let json = serde_json::from_slice(
        &to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, json)
}

#[tokio::test]
async fn health_is_public_but_metrics_require_a_valid_token() {
    let fixture = fixture(false);
    assert_eq!(
        request(&fixture, "/api/health", None).await.0,
        StatusCode::OK
    );
    for token in [None, Some("Bearer invalid"), Some("Basic invalid")] {
        let (status, json) = request(&fixture, "/api/system/current", token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(json["error"]["code"], "unauthorized");
    }
    let (status, json) = request(&fixture, "/api/system/current", Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["data"]["scope"], "visible_os");
}

#[tokio::test]
async fn stale_or_stopped_collector_does_not_serve_old_metrics() {
    let fixture = fixture(true);
    let (status, json) = request(&fixture, "/api/system/current", Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json["error"]["code"], "collector_unavailable");
    assert_eq!(
        request(&fixture, "/api/health", None).await.1["data"]["status"],
        "unavailable"
    );
    let mut snapshot = Collector::new().sample(&CollectorConfig::default());
    snapshot.system.cpu_percent = Some(1.0);
    fixture._sender.send_replace(Some(Arc::new(snapshot)));
    let receiver = fixture._sender.subscribe();
    drop(fixture._sender);
    // All remaining sender copies are absent; even a fresh snapshot is unhealthy.
    let temp = tempfile::tempdir().unwrap();
    let token = auth::load_or_create_token(&temp.path().join("token")).unwrap();
    let router = api::router(
        AppState {
            snapshots: receiver,
            stale_after: Duration::from_secs(10),
            listener_origin: "http://127.0.0.1:9876".into(),
            web_origin: "http://127.0.0.1:9876".into(),
            roots: None,
        },
        token,
    );
    let response = router
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn query_limits_and_invalid_inputs_have_machine_readable_errors() {
    let fixture = fixture(false);
    for path in [
        "/api/processes?limit=0",
        "/api/processes?limit=501",
        "/api/processes?offset=100001",
        "/api/processes?sort=unknown",
        "/api/processes?order=unknown",
        "/api/processes?limit=abc",
        "/api/processes?unknown=true",
        "/api/processes/abc",
        "/api/processes/0",
    ] {
        let (status, json) = request(&fixture, path, Some(&fixture.token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(json["error"]["code"], "invalid_query", "{path}");
    }
    let path = format!("/api/processes?name={}", "x".repeat(129));
    assert_eq!(
        request(&fixture, &path, Some(&fixture.token)).await.0,
        StatusCode::BAD_REQUEST
    );
    let path = format!("/api/processes?search={}", "x".repeat(129));
    assert_eq!(
        request(&fixture, &path, Some(&fixture.token)).await.0,
        StatusCode::BAD_REQUEST
    );
    let (status, json) = request(&fixture, "/api/processes/4294967295", Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(json["error"]["code"], "process_not_found");
}

#[tokio::test]
async fn clients_read_the_same_snapshot_and_pagination_is_bounded() {
    let fixture = fixture(false);
    let (_, first) = request(&fixture, "/api/system/current", Some(&fixture.token)).await;
    let (_, second) = request(&fixture, "/api/system/current", Some(&fixture.token)).await;
    assert_eq!(
        first["data"]["sampled_at_unix_ms"],
        second["data"]["sampled_at_unix_ms"]
    );
    let (_, list) = request(
        &fixture,
        "/api/processes?sort=pid&limit=3",
        Some(&fixture.token),
    )
    .await;
    let processes = list["data"]["processes"].as_array().unwrap();
    assert!(processes.len() <= 3);
    assert!(
        processes
            .windows(2)
            .all(|pair| pair[0]["pid"].as_u64() < pair[1]["pid"].as_u64())
    );
    let (_, empty) = request(
        &fixture,
        "/api/processes?offset=100000",
        Some(&fixture.token),
    )
    .await;
    assert!(empty["data"]["processes"].as_array().unwrap().is_empty());
    let (_, detail) = request(
        &fixture,
        &format!("/api/processes/{}", std::process::id()),
        Some(&fixture.token),
    )
    .await;
    assert_eq!(detail["data"]["process"]["pid"], std::process::id());
    assert!(detail["data"]["process"].get("command_line").is_none());
}

#[tokio::test]
async fn truncation_is_explicit_and_cpu_sort_puts_unknown_values_last() {
    let fixture = fixture(false);
    let mut snapshot = Collector::new().sample(&CollectorConfig::default());
    let mut process = snapshot.processes[0].clone();
    process.pid = 1;
    process.cpu_percent = None;
    let mut busy = process.clone();
    busy.pid = 2;
    busy.cpu_percent = Some(125.0);
    snapshot.processes = Arc::new(vec![process, busy]);
    snapshot.processes_total = 100;
    fixture._sender.send_replace(Some(Arc::new(snapshot)));
    let (_, list) = request(&fixture, "/api/processes?sort=cpu", Some(&fixture.token)).await;
    assert_eq!(list["data"]["cache_truncated"], true);
    assert_eq!(list["data"]["total_visible"], 100);
    assert_eq!(list["data"]["processes"][0]["pid"], 2);
    assert!(list["data"]["processes"][1]["cpu_percent"].is_null());
}

#[tokio::test]
async fn thread_details_stay_under_their_process_and_out_of_the_list() {
    use bot_vm_ops::model::{ProcessThreads, ThreadMetrics};
    let fixture = fixture(false);
    let mut snapshot = Collector::new().sample(&CollectorConfig::default());
    let mut process = snapshot.processes[0].clone();
    process.pid = 100;
    snapshot.processes = Arc::new(vec![process]);
    snapshot.processes_total = 1;
    snapshot.process_threads = Arc::new(std::collections::HashMap::from([(
        100,
        ProcessThreads::Available {
            threads: vec![ThreadMetrics {
                tid: 101,
                start_time_ticks: 500,
                name: "owned-worker".into(),
                status: "S".into(),
                cpu_percent: Some(25.0),
            }],
            cache_truncated: true,
        },
    )]));
    fixture._sender.send_replace(Some(Arc::new(snapshot)));
    let (status, list) = request(&fixture, "/api/processes", Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["data"]["total_visible"], 1);
    assert_eq!(list["data"]["matched_count"], 1);
    assert_eq!(list["data"]["processes"][0]["pid"], 100);
    assert!(list["data"]["processes"][0].get("threads").is_none());
    let (status, detail) = request(&fixture, "/api/processes/100", Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["data"]["threads"]["status"], "available");
    assert_eq!(detail["data"]["threads"]["threads"][0]["tid"], 101);
    assert_eq!(detail["data"]["threads"]["cache_truncated"], true);
    assert!(
        detail["data"]["threads"]["threads"][0]
            .get("rss_bytes")
            .is_none()
    );
    assert_eq!(
        request(&fixture, "/api/processes/101", Some(&fixture.token))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&fixture, "/api/processes/100", None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

fn process_query_fixture() -> Fixture {
    let fixture = fixture(false);
    let mut snapshot = fixture._sender.borrow().as_deref().unwrap().clone();
    snapshot.processes = Arc::new(
        [
            (1, "worker-alpha", "Sleep", Some("daemon"), Some(25.0), 100),
            (12345, "helper", "Run", Some("1001"), Some(0.0), 300),
            (77, "worker-beta", "Stop", None, None, 200),
            (8, "worker-gamma", "Sleep", Some("1001"), Some(25.0), 100),
        ]
        .into_iter()
        .map(
            |(pid, name, status, user, cpu, rss)| bot_vm_ops::model::ProcessMetrics {
                pid,
                parent_pid: None,
                start_time_unix_seconds: 100,
                name: name.into(),
                command_hint: None,
                exe_path: None,
                cwd: None,
                status: status.into(),
                cpu_percent: cpu,
                rss_bytes: rss,
                virtual_memory_bytes: rss,
                user_id: user.map(String::from),
            },
        )
        .collect(),
    );
    snapshot.processes_total = snapshot.processes.len();
    fixture._sender.send_replace(Some(Arc::new(snapshot)));
    fixture
}

#[tokio::test]
async fn process_search_matches_name_pid_status_and_user_before_pagination() {
    let fixture = process_query_fixture();
    for (query, pids, matched) in [
        ("search=WoRkEr&limit=2", vec![1, 8], 3),
        ("search=%20WoRkEr%20&offset=2&limit=2", vec![77], 3),
        ("search=234", vec![12345], 1),
        ("search=sLeEp", vec![1, 8], 2),
        ("search=DAEMON", vec![1], 1),
        ("search=1001", vec![8, 12345], 2),
        ("search=missing", vec![], 0),
        ("search=%E2%80%94", vec![], 0),
        ("search=%20%20", vec![1, 8, 77, 12345], 4),
        ("name=WORKER&search=1001", vec![8], 1),
        ("name=1001", vec![], 0),
    ] {
        let path = format!("/api/processes?sort=pid&{query}");
        let (status, list) = request(&fixture, &path, Some(&fixture.token)).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        assert_eq!(list["data"]["matched_count"], matched, "{query}");
        let actual: Vec<_> = list["data"]["processes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|process| process["pid"].as_u64().unwrap())
            .collect();
        assert_eq!(actual, pids, "{query}");
    }
}

#[tokio::test]
async fn process_resource_sort_supports_both_orders_with_unknown_cpu_last() {
    let fixture = process_query_fixture();
    for (query, pids) in [
        ("sort=cpu&order=desc", vec![1, 8, 12345, 77]),
        ("sort=cpu&order=asc", vec![12345, 1, 8, 77]),
        ("sort=memory&order=desc", vec![12345, 77, 1, 8]),
        ("sort=memory&order=asc", vec![1, 8, 77, 12345]),
        ("sort=memory&order=asc&limit=2&offset=2", vec![77, 12345]),
        ("sort=cpu", vec![1, 8, 12345, 77]),
        ("sort=memory", vec![12345, 77, 1, 8]),
        ("sort=pid", vec![1, 8, 77, 12345]),
    ] {
        let path = format!("/api/processes?{query}");
        let (status, list) = request(&fixture, &path, Some(&fixture.token)).await;
        assert_eq!(status, StatusCode::OK, "{query}");
        let actual: Vec<_> = list["data"]["processes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|process| process["pid"].as_u64().unwrap())
            .collect();
        assert_eq!(actual, pids, "{query}");
    }
}

async fn guarded(
    fixture: &Fixture,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, String, Vec<u8>) {
    let mut builder = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(builder.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    let body = to_bytes(response.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, content_type, body)
}

fn error_code(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body).unwrap()["error"]["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn browser_request(
    fixture: &Fixture,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: &str,
) -> (StatusCode, axum::http::HeaderMap, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("Origin", "http://127.0.0.1:9876")
        .header("Content-Type", "application/json");
    if let Some(cookie) = cookie {
        request = request.header("Cookie", cookie);
    }
    if let Some(csrf) = csrf {
        request = request.header("X-CSRF-Token", csrf);
    }
    let response = fixture
        .router
        .clone()
        .oneshot(request.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let json = serde_json::from_slice(
        &to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap();
    (status, headers, json)
}

#[tokio::test]
async fn browser_session_is_http_only_csrf_protected_and_revocable() {
    let fixture = fixture(false);
    let token = fixture.token.strip_prefix("Bearer ").unwrap();
    let body = serde_json::json!({"token": token}).to_string();
    let (status, headers, data) =
        browser_request(&fixture, "POST", "/api/session", None, None, &body).await;
    assert_eq!(status, StatusCode::OK);
    let raw_cookie = headers.get("Set-Cookie").unwrap().to_str().unwrap();
    assert!(raw_cookie.contains("HttpOnly") && raw_cookie.contains("SameSite=Strict"));
    assert!(!data.to_string().contains(token));
    let cookie = raw_cookie.split(';').next().unwrap();
    let csrf = data["data"]["csrf_token"].as_str().unwrap();
    assert_eq!(csrf.len(), 64);
    assert_eq!(
        browser_request(
            &fixture,
            "GET",
            "/api/system/current",
            Some(cookie),
            None,
            ""
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        browser_request(&fixture, "GET", "/api/session", Some(cookie), None, "")
            .await
            .2["data"]["csrf_token"],
        csrf
    );
    assert_eq!(
        browser_request(&fixture, "DELETE", "/api/session", Some(cookie), None, "")
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        browser_request(
            &fixture,
            "DELETE",
            "/api/session",
            Some(cookie),
            Some("wrong"),
            ""
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, headers, _) = browser_request(
        &fixture,
        "DELETE",
        "/api/session",
        Some(cookie),
        Some(csrf),
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get("Set-Cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(
        browser_request(
            &fixture,
            "GET",
            "/api/system/current",
            Some(cookie),
            None,
            ""
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        request(&fixture, "/api/system/current", Some(&fixture.token))
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn vite_dev_origin_can_create_a_browser_session_through_the_proxy() {
    let fixture = fixture_with_web_origin(false, "http://127.0.0.1:5173");
    let token = fixture.token.strip_prefix("Bearer ").unwrap();
    let request = Request::builder()
        .method("POST")
        .uri("/api/session")
        .header("Host", "127.0.0.1:5173")
        .header("Origin", "http://127.0.0.1:5173")
        .header("Sec-Fetch-Site", "same-origin")
        .header("Content-Type", "application/json")
        .body(Body::from(serde_json::json!({"token": token}).to_string()))
        .unwrap();
    let response = fixture.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().contains_key("set-cookie"));
}

#[tokio::test]
async fn browser_origin_host_and_login_body_are_constrained() {
    let fixture = fixture(false);
    let body =
        serde_json::json!({"token": fixture.token.strip_prefix("Bearer ").unwrap()}).to_string();
    for (key, value) in [
        ("Origin", "http://evil.example"),
        ("Host", "evil.example:9876"),
        ("Sec-Fetch-Site", "cross-site"),
    ] {
        let request = Request::builder()
            .method("POST")
            .uri("/api/session")
            .header("Origin", "http://127.0.0.1:9876")
            .header("Content-Type", "application/json")
            .header(key, value)
            .body(Body::from(body.clone()))
            .unwrap();
        let response = fixture.router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{key}");
    }
    assert_eq!(
        browser_request(&fixture, "POST", "/api/session", None, None, "{}")
            .await
            .0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(
        browser_request(
            &fixture,
            "POST",
            "/api/session",
            None,
            None,
            &format!("{{\"token\":\"{}\"}}", "x".repeat(5000))
        )
        .await
        .0,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(
        browser_request(
            &fixture,
            "POST",
            "/api/session",
            None,
            None,
            "{\"token\":\"wrong\"}"
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn top_level_document_navigation_accepts_access_and_cross_site_links() {
    let fixture = fixture_with_web_origin(false, "https://vmops.example.com");
    let host = "vmops.example.com";
    let navigate = [
        ("host", host),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
    ];

    for path in ["/", "/processes", "/files"] {
        let (status, content_type, body) = guarded(&fixture, "GET", path, &navigate).await;
        assert_eq!(status, StatusCode::OK, "{path}");
        assert!(content_type.contains("text/html"), "{path}");
        assert!(
            String::from_utf8_lossy(&body).contains("/assets/"),
            "{path}"
        );
    }
    let (status, content_type, body) = guarded(&fixture, "HEAD", "/", &navigate).await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.contains("text/html"));
    assert!(body.is_empty());

    for origin in ["null", "https://your-team.cloudflareaccess.com"] {
        let navigation = [
            ("host", host),
            ("origin", origin),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        let (status, content_type, _) = guarded(&fixture, "GET", "/", &navigation).await;
        assert_eq!(status, StatusCode::OK, "{origin}");
        assert!(content_type.contains("text/html"), "{origin}");

        // Older browsers omit Fetch Metadata. A console GET still must not
        // treat a missing, null, or foreign Origin as CSRF.
        let older = [("host", host), ("origin", origin)];
        let (status, content_type, _) = guarded(&fixture, "GET", "/", &older).await;
        assert_eq!(status, StatusCode::OK, "older browser {origin}");
        assert!(content_type.contains("text/html"), "{origin}");
    }

    for site in ["none", "same-origin"] {
        let headers = [
            ("host", host),
            ("sec-fetch-site", site),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ];
        let (status, content_type, _) = guarded(&fixture, "GET", "/", &headers).await;
        assert_eq!(status, StatusCode::OK, "{site}");
        assert!(content_type.contains("text/html"), "{site}");
    }

    // Either Fetch Metadata header may be absent. A cross-site value alone
    // does not describe fetch/XHR; those requests also send mode and dest.
    for headers in [
        &[("host", host), ("sec-fetch-site", "cross-site")][..],
        &[
            ("host", host),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
        ][..],
        &[
            ("host", host),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-dest", "document"),
        ][..],
    ] {
        let (status, content_type, _) = guarded(&fixture, "GET", "/", headers).await;
        assert_eq!(status, StatusCode::OK, "{headers:?}");
        assert!(content_type.contains("text/html"), "{headers:?}");
    }

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/api/system/current",
        &[
            ("host", host),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "cors"),
            ("sec-fetch-dest", "empty"),
            ("origin", "https://your-team.cloudflareaccess.com"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/",
        &[
            ("host", host),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "empty"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/api/stream",
        &[
            ("host", host),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "websocket"),
            ("sec-fetch-dest", "empty"),
            ("origin", "https://your-team.cloudflareaccess.com"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/api/bots",
        &[
            ("host", host),
            ("authorization", &fixture.token),
            ("origin", "https://your-team.cloudflareaccess.com"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/",
        &[
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    for headers in [
        [
            ("host", "vmops.example.com:443"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
            ("sec-fetch-site", "cross-site"),
        ],
        [
            ("host", host),
            ("host", host),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
        ],
        [
            ("host", host),
            ("origin", "null"),
            ("origin", "null"),
            ("sec-fetch-mode", "navigate"),
        ],
    ] {
        let (status, _, body) = guarded(&fixture, "GET", "/", &headers).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
        assert_eq!(error_code(&body), "invalid_origin", "{headers:?}");
    }

    let (status, _, body) = guarded(
        &fixture,
        "POST",
        "/api/session",
        &[
            ("host", host),
            ("origin", "https://your-team.cloudflareaccess.com"),
            ("sec-fetch-site", "cross-site"),
            ("sec-fetch-mode", "navigate"),
            ("sec-fetch-dest", "document"),
            ("content-type", "application/json"),
        ],
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(error_code(&body), "invalid_origin");

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/review/packs/not-a-pack/not-a-token/",
        &[("host", host), ("sec-fetch-site", "cross-site")],
    )
    .await;
    assert_ne!(status, StatusCode::FORBIDDEN);
    assert!(!body.windows(14).any(|window| window == b"invalid_origin"));

    let (status, _, body) = guarded(
        &fixture,
        "GET",
        "/__preview/abcd/index.html",
        &[
            ("host", host),
            ("origin", "null"),
            ("sec-fetch-site", "cross-site"),
        ],
    )
    .await;
    assert_ne!(status, StatusCode::FORBIDDEN);
    assert!(!body.windows(14).any(|window| window == b"invalid_origin"));
}

#[tokio::test]
async fn embedded_pages_and_assets_do_not_mask_api_errors() {
    let fixture = fixture(false);
    for path in [
        "/",
        "/processes",
        "/files",
        "/history",
        "/bots",
        "/review-packs",
    ] {
        let response = fixture
            .router
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()["content-type"],
            "text/html; charset=utf-8"
        );
        let content_security_policy = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        assert!(content_security_policy.contains("img-src 'self' data: blob:"));
        let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
        assert!(String::from_utf8_lossy(&bytes).contains("/assets/"));
    }
    for path in ["/api/missing", "/assets/missing.js", "/other"] {
        let (status, json) = request(&fixture, path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json["error"]["code"], "not_found");
    }
}

#[tokio::test]
async fn unavailable_memory_stays_null_and_does_not_report_ready() {
    let fixture = fixture(false);
    let mut snapshot = Collector::new().sample(&CollectorConfig::default());
    snapshot.system.memory_total_bytes = None;
    fixture._sender.send_replace(Some(Arc::new(snapshot)));
    let (status, json) = request(&fixture, "/api/health", None).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(json["data"]["status"], "unavailable");
    assert!(
        request(&fixture, "/api/system/current", Some(&fixture.token))
            .await
            .1["data"]["memory_total_bytes"]
            .is_null()
    );
}

#[tokio::test]
async fn browser_sessions_are_bounded_and_logout_releases_capacity() {
    let fixture = fixture(false);
    let body =
        serde_json::json!({"token": fixture.token.strip_prefix("Bearer ").unwrap()}).to_string();
    let mut first = None;
    for _ in 0..64 {
        let (status, headers, json) =
            browser_request(&fixture, "POST", "/api/session", None, None, &body).await;
        assert_eq!(status, StatusCode::OK);
        if first.is_none() {
            first = Some((
                headers["set-cookie"]
                    .to_str()
                    .unwrap()
                    .split(';')
                    .next()
                    .unwrap()
                    .to_owned(),
                json["data"]["csrf_token"].as_str().unwrap().to_owned(),
            ));
        }
    }
    assert_eq!(
        browser_request(&fixture, "POST", "/api/session", None, None, &body)
            .await
            .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    let (cookie, csrf) = first.unwrap();
    assert_eq!(
        browser_request(
            &fixture,
            "DELETE",
            "/api/session",
            Some(&cookie),
            Some(&csrf),
            ""
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        browser_request(&fixture, "POST", "/api/session", None, None, &body)
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn update_check_requires_auth() {
    let fixture = fixture(false);
    assert_eq!(
        request(&fixture, "/api/update/check", None).await.0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn update_check_returns_version_info_or_service_unavailable() {
    let fixture = fixture(false);
    let (status, json) = request(&fixture, "/api/update/check", Some(&fixture.token)).await;
    // npm registry may not have this package published; both outcomes are valid.
    assert!(
        status == StatusCode::OK || status == StatusCode::SERVICE_UNAVAILABLE,
        "unexpected status {status}: {json}"
    );
    if status == StatusCode::OK {
        assert_eq!(json["schema_version"], 1);
        let data = &json["data"];
        assert!(data["current_version"].is_string());
        assert!(data["latest_version"].is_string());
        assert!(data["update_available"].is_boolean());
        assert!(data["instructions"].is_string());
    } else {
        assert_eq!(json["error"]["code"], "update_check_failed");
    }
}

#[tokio::test]
async fn history_requires_auth_validates_bounds_and_survives_collector_unavailability() {
    use bot_vm_ops::history::{HistoryConfig, HistoryHandle};
    let temp = tempfile::tempdir().unwrap();
    let token = auth::load_or_create_token(&temp.path().join("token")).unwrap();
    let history = HistoryHandle::start(HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    })
    .await
    .unwrap();
    let (sender, snapshots) = watch::channel(None);
    let fixture = Fixture {
        router: api::router_with_services(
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
                ..AppServices::default()
            },
        ),
        token: token.bearer(),
        _sender: sender,
    };
    let now = bot_vm_ops::model::unix_ms();
    let path = format!("/api/system/history?from={}&to={now}", now - 3_600_000);
    assert_eq!(
        request(&fixture, &path, None).await.0,
        StatusCode::UNAUTHORIZED
    );
    let (status, data) = request(&fixture, &path, Some(&fixture.token)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data["data"]["retention_days"], 30);
    assert_eq!(data["data"]["points"], serde_json::json!([]));
    for path in [
        "/api/system/history".to_owned(),
        format!("{path}&limit=0"),
        format!("{path}&limit=2001"),
        format!("{path}&unknown=1"),
        format!("/api/system/history?from={now}&to={now}"),
        format!("/api/system/history?from=0&to={}", u64::MAX),
    ] {
        let (status, data) = request(&fixture, &path, Some(&fixture.token)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(data["error"]["code"], "invalid_query");
    }
    history.stop().await.unwrap();
    assert_eq!(
        request(&fixture, &path, Some(&fixture.token)).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn login_rate_limit_ignores_spoofed_cf_header_from_untrusted_peer() {
    let fixture = fixture(false);
    let body = serde_json::json!({"token": "0".repeat(64)}).to_string();
    let peer = SocketAddr::from(([198, 51, 100, 20], 40000));
    for attempt in 0..5 {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/session")
            .header("origin", "http://127.0.0.1:9876")
            .header("content-type", "application/json")
            .header("cf-connecting-ip", format!("203.0.113.{}", attempt + 10))
            .body(Body::from(body.clone()))
            .unwrap();
        request.extensions_mut().insert(ConnectInfo(peer));
        let response = fixture.router.clone().oneshot(request).await.unwrap();
        let expected = if attempt < 4 {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(response.status(), expected, "attempt {attempt}");
    }

    // A fresh spoofed CF address from the same untrusted peer stays locked.
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/session")
        .header("origin", "http://127.0.0.1:9876")
        .header("content-type", "application/json")
        .header("cf-connecting-ip", "203.0.113.99")
        .body(Body::from(body))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    let response = fixture.router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);
}
