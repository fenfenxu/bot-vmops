//! HTTP proof that management cards stay aggregate-only and path-bound.

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use bot_vm_ops::{
    api::{self, AppServices, AppState},
    auth,
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus, catalog::GrokCatalog,
    },
    history::{HistoryConfig, HistoryHandle},
};
use rusqlite::Connection;
use std::{fs, sync::Arc, time::Duration};
use tower::ServiceExt;

const UUID_A: &str = "11111111-1111-4111-8111-111111111111";
const BODY_SENTINEL: &str = "BODY_SENTINEL_MUST_NOT_LEAK";
const PROMPT_SENTINEL: &str = "PROMPT_SENTINEL_MUST_NOT_LEAK";
const SECRET_SENTINEL: &str = "MACHINE_SECRET_SENTINEL";

struct Fixture {
    _temp: tempfile::TempDir,
    router: axum::Router,
    token: String,
    _history: HistoryHandle,
    _sender: tokio::sync::watch::Sender<Option<Arc<bot_vm_ops::model::Snapshot>>>,
}

fn definition(uuid: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(format!("grok-agent-{uuid}")).unwrap(),
        name: "fixture".into(),
        adapter_kind: "grok".into(),
        working_dir: String::new(),
        log_root: None,
        match_conditions: BotMatchConditions::default(),
        capabilities: AdapterCapabilities {
            process_discovery: CapabilityStatus::Supported,
            resource_usage: CapabilityStatus::Supported,
            logs: CapabilityStatus::Unsupported {
                reason: "test".into(),
            },
            diagnostics: CapabilityStatus::Unsupported {
                reason: "test".into(),
            },
        },
    }
}

fn write_tree(root: &std::path::Path) {
    let account = root.join("agent-data");
    let agents = account.join("agents");
    let agent = agents.join(UUID_A);
    fs::create_dir_all(agent.join("automations").join("keep-alive")).unwrap();
    fs::write(
        agent.join("profile.json"),
        r#"{"name":"Demo Bot","description":"短介绍"}"#,
    )
    .unwrap();
    fs::write(agent.join("avatar.png"), b"\x89PNG\r\n\x1a\nfixture").unwrap();
    fs::write(
        agent
            .join("automations")
            .join("keep-alive")
            .join("automation.json"),
        serde_json::json!({
            "name": "keep",
            "prompt": PROMPT_SENTINEL,
            "cron": "0 * * * *",
            "enabled": false,
            "lastRunAt": "2026-10-29T00:00:00Z"
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        account.join("settings.json"),
        serde_json::json!({
            "machineId": SECRET_SENTINEL,
            "sidebar": {"pinned": [UUID_A], "groups": [{"name": "demo-group", "agentIds": [UUID_A]}]}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        account.join("box-secrets.json"),
        r#"{"token":"BOX_SECRET_SENTINEL"}"#,
    )
    .unwrap();
    let db = account.join("search-index.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(&format!(
        "CREATE TABLE messages (agent_id TEXT, role TEXT, timestamp_ms INTEGER, body TEXT);
         INSERT INTO messages VALUES ('{UUID_A}', 'user', 1000, '{BODY_SENTINEL}');
         INSERT INTO messages VALUES ('{UUID_A}', 'assistant', 2000, '{BODY_SENTINEL}');"
    ))
    .unwrap();
    let outside = root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(
        outside.join("profile.json"),
        r#"{"name":"ESCAPED_PROFILE_NAME"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(
        &outside,
        agents.join("99999999-9999-4999-8999-999999999999"),
    )
    .unwrap();
}

async fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    write_tree(temp.path());
    let token_file = temp.path().join("token");
    let token = auth::load_or_create_token(&token_file).unwrap();
    let history = HistoryHandle::start(HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 7,
    })
    .await
    .unwrap();
    let agents = temp.path().join("agent-data").join("agents");
    let catalog = GrokCatalog::open(&agents, None).unwrap();
    assert!(
        catalog
            .granted_files()
            .iter()
            .all(|path| !path.ends_with("box-secrets.json"))
    );
    let registry = BotRegistry::new(vec![
        definition(UUID_A),
        definition("99999999-9999-4999-8999-999999999999"),
    ])
    .unwrap();
    let service = api::bot_service::BotService::new(registry, history.service.clone())
        .with_catalog(Some(Arc::new(catalog)));
    let (sender, snapshots) = tokio::sync::watch::channel(None);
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
            bots: Some(service),
            history: Some(history.service.clone()),
            ..AppServices::default()
        },
    );
    Fixture {
        _temp: temp,
        router,
        token: token.bearer(),
        _history: history,
        _sender: sender,
    }
}

async fn get(f: &Fixture, path: &str) -> (StatusCode, Vec<u8>, Option<String>) {
    let response = f
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri(path)
                .header("authorization", &f.token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = to_bytes(response.into_body(), 1024 * 1024)
        .await
        .unwrap()
        .to_vec();
    (status, bytes, content_type)
}

#[tokio::test]
async fn api_returns_counts_without_message_bodies_or_foreign_roots() {
    let f = fixture().await;
    let (status, body_bytes, _) = get(&f, "/api/bots?page=1&per_page=50").await;
    assert_eq!(status, StatusCode::OK);
    let body = String::from_utf8(body_bytes).unwrap();
    for sentinel in [
        BODY_SENTINEL,
        PROMPT_SENTINEL,
        SECRET_SENTINEL,
        "BOX_SECRET_SENTINEL",
        "ESCAPED_PROFILE_NAME",
    ] {
        assert!(!body.contains(sentinel), "{sentinel} leaked: {body}");
    }
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    let bots = json["data"]["bots"].as_array().unwrap();
    let real = bots
        .iter()
        .find(|bot| bot["id"] == format!("grok-agent-{UUID_A}"))
        .unwrap();
    assert_eq!(real["card"]["identity"]["group"], "demo-group");
    assert_eq!(real["card"]["identity"]["pinned"], true);
    assert_eq!(real["card"]["activity"]["user_messages"], 1);
    assert_eq!(real["card"]["activity"]["assistant_messages"], 1);
    assert_eq!(real["card"]["activity"]["last_message_unix_ms"], 2000);
    assert!(real["card"]["activity"].get("body").is_none());
    assert_eq!(real["card"]["routines"]["routines"][0]["enabled"], false);
    assert!(
        real["card"]["routines"]["notice"]
            .as_str()
            .unwrap()
            .contains("可能不完整")
    );
    assert!(
        real["card"]["routines"]["routines"][0]
            .get("prompt")
            .is_none()
    );
    let escaped = bots
        .iter()
        .find(|bot| bot["id"] == "grok-agent-99999999-9999-4999-8999-999999999999")
        .unwrap();
    assert!(escaped["card"]["identity"]["name"].is_null());
    assert!(escaped["card"]["disk"]["total_bytes"].is_null());
    assert_eq!(json["data"]["main_desktop"]["label"], "box 主桌面");
    assert!(json["data"]["main_desktop"]["rss_bytes"].is_null());

    let (status, bytes, content_type) =
        get(&f, &format!("/api/bots/grok-agent-{UUID_A}/avatar")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type.as_deref(), Some("image/png"));
    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    let (status, _, _) = get(
        &f,
        "/api/bots/grok-agent-99999999-9999-4999-8999-999999999999/avatar",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body, _) = get(&f, "/api/bots/bad.id/avatar").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(!String::from_utf8_lossy(&body).contains(BODY_SENTINEL));
}
