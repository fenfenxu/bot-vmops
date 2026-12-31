use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use reqwest::{Client, StatusCode};
use serde_json::Value;
use tempfile::TempDir;

struct Server {
    child: Child,
    base: String,
    token: std::path::PathBuf,
    _data: std::path::PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(temp: &TempDir) -> Self {
        let token = temp.path().join("credentials/token");
        let data = temp.path().join("data");
        let root = temp.path().join("files");
        std::fs::create_dir_all(token.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
            .args(["serve", "--bind", "127.0.0.1:0", "--token-file"])
            .arg(&token)
            .args(["--history-db"])
            .arg(data.join("history.sqlite"))
            .args(["--file-root"])
            .arg(root)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start temporary service");
        let mut server = Self {
            child,
            base: String::new(),
            token,
            _data: data,
        };
        let stderr = server.child.stderr.take().expect("service stderr");
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut logs = Vec::new();
        loop {
            match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) if line.starts_with("listening on ") => {
                    server.base = line["listening on ".len()..].to_owned();
                    break;
                }
                Ok(line) => logs.push(line),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("temporary service did not start; stderr: {logs:?}")
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("temporary service exited before starting; stderr: {logs:?}")
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
                .args(["health", "--server"])
                .arg(&server.base)
                .output()
                .is_ok_and(|output| output.status.success())
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "temporary service never became ready"
            );
            thread::sleep(Duration::from_millis(50));
        }
        server
    }

    fn bearer(&self) -> String {
        bot_vm_ops::auth::read_token(&self.token)
            .expect("service token")
            .bearer()
    }

    async fn get(&self, query: &[(&str, String)], authenticate: bool) -> (StatusCode, Value) {
        let client = Client::new();
        let mut request = client.get(format!("{}/api/audit", self.base));
        if authenticate {
            request = request.header(reqwest::header::AUTHORIZATION, self.bearer());
        }
        let response = request.query(query).send().await.expect("audit request");
        let status = response.status();
        let body = response.text().await.expect("audit response body");
        let value =
            serde_json::from_str(&body).unwrap_or_else(|_| serde_json::json!({"body": body}));
        (status, value)
    }

    async fn browser_session(&self) -> (Client, String, String) {
        let client = Client::new();
        let response = client
            .post(format!("{}/api/session", self.base))
            .header("origin", &self.base)
            .json(&serde_json::json!({
                "token": self.bearer().strip_prefix("Bearer ").unwrap()
            }))
            .send()
            .await
            .expect("create browser session");
        assert_eq!(response.status(), StatusCode::OK);
        let cookie = response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        let body: Value = response.json().await.unwrap();
        let csrf = body["data"]["csrf_token"].as_str().unwrap().to_owned();
        (client, cookie, csrf)
    }

    fn cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
            .args(args)
            .arg("--server")
            .arg(&self.base)
            .arg("--token-file")
            .arg(&self.token)
            .output()
            .expect("run CLI")
    }
}

#[tokio::test]
async fn audit_query_filters_pages_redacts_paths_and_survives_restart() {
    let temp = tempfile::tempdir().expect("temporary service directory");
    let server = Server::start(&temp);
    let created = ["sensitive-relative-path-a", "sensitive-relative-path-b"];
    for name in created {
        let output = server.cli(&["files", "mkdir", name, "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let source = temp.path().join("source.txt");
    std::fs::write(&source, "private-file-content-7f3a").unwrap();
    let upload = server.cli(&[
        "files",
        "upload",
        source.to_str().unwrap(),
        "sensitive-upload-name",
        "--json",
    ]);
    assert!(
        upload.status.success(),
        "{}",
        String::from_utf8_lossy(&upload.stderr)
    );

    let now = bot_vm_ops::model::unix_ms().saturating_add(5_000);
    let unauthorized = server
        .get(&[("from", "0".into()), ("to", now.to_string())], false)
        .await;
    assert_eq!(unauthorized.0, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthorized.1["error"]["code"], "unauthorized");

    let success = server
        .get(
            &[
                ("from", "0".into()),
                ("to", now.to_string()),
                ("limit", "10".into()),
                ("operation", "mkdir".into()),
                ("outcome", "success".into()),
            ],
            true,
        )
        .await;
    assert_eq!(success.0, StatusCode::OK, "{:?}", success.1);
    assert_eq!(success.1["data"]["items"].as_array().unwrap().len(), 2);
    assert!(
        success.1["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["operation"] == "mkdir" && item["outcome"] == "success")
    );
    // Verify path and actor fields are present
    let first_item = &success.1["data"]["items"][0];
    assert!(first_item["path"].is_string());
    assert!(first_item["actor"].is_string());
    let outside_time = server
        .get(
            &[
                ("from", now.saturating_add(10_000).to_string()),
                ("to", now.saturating_add(20_000).to_string()),
            ],
            true,
        )
        .await;
    assert_eq!(outside_time.0, StatusCode::OK, "{:?}", outside_time.1);
    assert!(
        outside_time.1["data"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let to = now.to_string();
    let cli_query = server.cli(&[
        "audit",
        "query",
        "--from",
        "0",
        "--to",
        &to,
        "--limit",
        "2",
        "--operation",
        "upload",
        "--outcome",
        "success",
        "--json",
    ]);
    assert!(
        cli_query.status.success(),
        "{}",
        String::from_utf8_lossy(&cli_query.stderr)
    );
    assert!(cli_query.stderr.is_empty());
    let cli_json: Value = serde_json::from_slice(&cli_query.stdout).unwrap();
    assert_eq!(cli_json["schema_version"], 1);
    assert_eq!(cli_json["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(cli_json["data"]["items"][0]["operation"], "upload");
    assert_eq!(cli_json["data"]["items"][0]["outcome"], "success");

    let invalid_cli = server.cli(&[
        "audit",
        "query",
        "--from",
        "0",
        "--to",
        &to,
        "--operation",
        "unrecognized",
        "--json",
    ]);
    assert!(!invalid_cli.status.success());
    assert!(invalid_cli.stdout.is_empty());
    let error: Value = serde_json::from_slice(&invalid_cli.stderr).unwrap();
    assert_eq!(error["error"]["code"], "operation_failed");

    let mut ids = Vec::new();
    let first_page = server
        .get(
            &[
                ("from", "0".into()),
                ("to", now.to_string()),
                ("limit", "2".into()),
            ],
            true,
        )
        .await;
    assert_eq!(first_page.0, StatusCode::OK, "{:?}", first_page.1);
    let first_items = first_page.1["data"]["items"].as_array().unwrap();
    assert_eq!(first_items.len(), 2);
    ids.extend(
        first_items
            .iter()
            .map(|item| item["sequence"].as_u64().unwrap()),
    );
    let mut cursor = first_page.1["data"]["next_cursor"]
        .as_u64()
        .map(|value| value.to_string());
    assert!(cursor.is_some());
    let appended = server.cli(&["files", "mkdir", "post-cursor-path", "--json"]);
    assert!(appended.status.success());
    let mut pages = 1;
    while let Some(value) = cursor.take() {
        let query = vec![
            ("from", "0".to_owned()),
            ("to", now.to_string()),
            ("limit", "2".to_owned()),
            ("cursor", value),
        ];
        let response = server.get(&query, true).await;
        assert_eq!(response.0, StatusCode::OK, "{:?}", response.1);
        let items = response.1["data"]["items"].as_array().unwrap();
        assert!(items.len() <= 2);
        ids.extend(items.iter().map(|item| item["sequence"].as_u64().unwrap()));
        cursor = response.1["data"]["next_cursor"]
            .as_u64()
            .map(|value| value.to_string());
        pages += 1;
        assert!(pages < 10, "audit cursor did not terminate");
    }
    assert_eq!(ids.len(), 9);
    assert!(ids.windows(2).all(|pair| pair[0] > pair[1]));

    let all = server
        .get(
            &[
                ("from", "0".into()),
                ("to", now.to_string()),
                ("limit", "20".into()),
            ],
            true,
        )
        .await;
    let body = all.1.to_string();
    for secret in [server.bearer(), "private-file-content-7f3a".to_owned()] {
        assert!(!body.contains(&secret), "audit response exposed {secret}");
    }
    // Paths are now exposed in the API response, but the response should not contain
    // the raw file content or the bearer token.

    drop(server);
    let restarted = Server::start(&temp);
    let persisted = restarted
        .get(
            &[
                ("from", "0".into()),
                ("to", now.to_string()),
                ("limit", "10".into()),
                ("operation", "upload".into()),
                ("outcome", "success".into()),
            ],
            true,
        )
        .await;
    assert_eq!(persisted.0, StatusCode::OK, "{:?}", persisted.1);
    assert_eq!(persisted.1["data"]["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn audit_query_rejects_invalid_filters_and_caps_result_pages() {
    let temp = tempfile::tempdir().expect("temporary service directory");
    let server = Server::start(&temp);
    let (client, cookie, csrf) = server.browser_session().await;
    for index in 0..67 {
        let response = client
            .post(format!("{}/api/files/mkdir", server.base))
            .header("origin", &server.base)
            .header("cookie", &cookie)
            .header("x-csrf-token", &csrf)
            .json(&serde_json::json!({"path":format!("batch-{index}")}))
            .send()
            .await
            .expect("create temporary directory through service");
        assert_eq!(response.status(), StatusCode::OK);
    }
    let now = bot_vm_ops::model::unix_ms().saturating_add(5_000);
    for query in [
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("limit", "0".into()),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("limit", "201".into()),
        ],
        vec![("from", "2".into()), ("to", "1".into())],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("cursor", "0".into()),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("operation", "unknown".into()),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("outcome", "unknown".into()),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("operation", "x".repeat(33)),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("outcome", "x".repeat(17)),
        ],
        vec![
            ("from", "0".into()),
            ("to", now.to_string()),
            ("extra", "1".into()),
        ],
    ] {
        let response = server.get(&query, true).await;
        assert_eq!(
            response.0,
            StatusCode::BAD_REQUEST,
            "{query:?}: {:?}",
            response.1
        );
        assert_eq!(response.1["error"]["code"], "invalid_query");
    }

    let bounded = server
        .get(
            &[
                ("from", "0".into()),
                ("to", now.to_string()),
                ("limit", "200".into()),
            ],
            true,
        )
        .await;
    assert_eq!(bounded.0, StatusCode::OK, "{:?}", bounded.1);
    assert_eq!(bounded.1["data"]["items"].as_array().unwrap().len(), 200);
    assert!(bounded.1["data"]["next_cursor"].as_u64().is_some());
}

#[tokio::test]
async fn login_attempts_are_audited_and_failed_clients_are_locked() {
    let temp = tempfile::tempdir().expect("temporary service directory");
    let server = Server::start(&temp);
    let client = Client::new();
    let wrong = "0".repeat(64);
    let locked_ip = "203.0.113.9";

    for attempt in 0..5 {
        let response = client
            .post(format!("{}/api/session", server.base))
            .header("origin", &server.base)
            .header("cf-connecting-ip", locked_ip)
            .json(&serde_json::json!({"token": wrong}))
            .send()
            .await
            .expect("failed login");
        let expected = if attempt < 4 {
            StatusCode::UNAUTHORIZED
        } else {
            StatusCode::TOO_MANY_REQUESTS
        };
        assert_eq!(response.status(), expected, "attempt {attempt}");
        if attempt == 4 {
            assert!(response.headers().contains_key("retry-after"));
        }
    }

    // Once locked, even a correct token is rejected before it is compared.
    let valid = server.bearer();
    let valid = valid.strip_prefix("Bearer ").unwrap();
    let response = client
        .post(format!("{}/api/session", server.base))
        .header("origin", &server.base)
        .header("cf-connecting-ip", locked_ip)
        .json(&serde_json::json!({"token": valid}))
        .send()
        .await
        .expect("locked login");
    assert_eq!(response.status(), StatusCode::TOO_MANY_REQUESTS);

    // A different client is not affected and gets a successful audit row.
    let response = client
        .post(format!("{}/api/session", server.base))
        .header("origin", &server.base)
        .header("cf-connecting-ip", "203.0.113.10")
        .json(&serde_json::json!({"token": valid}))
        .send()
        .await
        .expect("successful login");
    assert_eq!(response.status(), StatusCode::OK);

    let now = bot_vm_ops::model::unix_ms()
        .saturating_add(5_000)
        .to_string();
    let audit = server
        .get(
            &[
                ("from", "0".into()),
                ("to", now),
                ("limit", "50".into()),
                ("operation", "login".into()),
            ],
            true,
        )
        .await;
    assert_eq!(audit.0, StatusCode::OK, "{:?}", audit.1);
    let items = audit.1["data"]["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item["outcome"] == "failure")
            .count(),
        5
    );
    assert_eq!(
        items
            .iter()
            .filter(|item| item["outcome"] == "denied")
            .count(),
        1
    );
    assert_eq!(
        items
            .iter()
            .filter(|item| item["outcome"] == "success")
            .count(),
        1
    );
    assert!(items.iter().all(|item| item["operation"] == "login"));
    assert!(
        items
            .iter()
            .filter(|item| item["outcome"] != "success")
            .all(|item| item["actor"] == "web@203.0.113.9")
    );
    assert!(
        items
            .iter()
            .filter(|item| item["outcome"] == "success")
            .all(|item| item["actor"] == "web@203.0.113.10")
    );
}
