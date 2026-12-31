use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn standalone_update_reports_installation_channel_without_connecting_to_a_service() {
    let result = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args(["update", "--check", "--json"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("npm-installed")
    );
}

struct Server {
    child: Child,
    base: String,
    token: std::path::PathBuf,
    _temp: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start() -> Self {
        Self::start_with_files(false)
    }

    fn start_with_files(files: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let token = temp.path().join("token");
        let mut command = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"));
        command
            .args([
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--sample-interval-ms",
                "250",
                "--process-interval-ms",
                "500",
                "--disk-interval-ms",
                "1000",
                "--token-file",
            ])
            .arg(&token);
        if files {
            let root = temp.path().join("files");
            std::fs::create_dir(&root).unwrap();
            command.arg("--file-root").arg(root);
        }
        let child = command
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut server = Self {
            child,
            base: String::new(),
            token,
            _temp: temp,
        };
        let stderr = server.child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(base) = line.strip_prefix("listening on ") {
                    let _ = sender.send(base.to_owned());
                }
            }
        });
        server.base = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("service did not start");
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if server.cli(&["health", "--json"]).status.success() {
                break;
            }
            assert!(Instant::now() < deadline, "service never became ready");
            thread::sleep(Duration::from_millis(50));
        }
        server
    }

    fn cli(&self, args: &[&str]) -> std::process::Output {
        Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
            .args(args)
            .arg("--server")
            .arg(&self.base)
            .arg("--token-file")
            .arg(&self.token)
            .output()
            .unwrap()
    }
}

#[test]
fn file_cli_uses_service_streams_and_confirmation_without_touching_user_files() {
    let server = Server::start_with_files(true);
    let source = server._temp.path().join("source.txt");
    std::fs::write(&source, "original text").unwrap();
    let output = server.cli(&[
        "files",
        "upload",
        source.to_str().unwrap(),
        "document.txt",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let read = server.cli(&["files", "read", "document.txt", "--json"]);
    assert!(read.status.success());
    let result: serde_json::Value = serde_json::from_slice(&read.stdout).unwrap();
    assert_eq!(result["data"]["content"], "original text");
    std::fs::write(&source, "changed text").unwrap();
    let revision = result["data"]["revision"].as_str().unwrap();
    let write = server.cli(&[
        "files",
        "write",
        "document.txt",
        source.to_str().unwrap(),
        "--revision",
        revision,
        "--confirm",
        "--json",
    ]);
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    let preview = server.cli(&["files", "delete", "document.txt", "--json"]);
    assert!(preview.status.success());
    let result: serde_json::Value = serde_json::from_slice(&preview.stdout).unwrap();
    assert_eq!(result["data"]["preview"], true);
    let download = server._temp.path().join("download.txt");
    assert!(
        server
            .cli(&[
                "files",
                "download",
                "document.txt",
                download.to_str().unwrap(),
                "--json"
            ])
            .status
            .success()
    );
    assert_eq!(std::fs::read_to_string(&download).unwrap(), "changed text");
    assert!(
        !server
            .cli(&[
                "files",
                "download",
                "document.txt",
                download.to_str().unwrap(),
                "--json"
            ])
            .status
            .success()
    );
    assert!(
        server
            .cli(&[
                "files",
                "move",
                "document.txt",
                "moved.txt",
                "--confirm",
                "--json"
            ])
            .status
            .success()
    );
    assert!(
        server
            .cli(&["files", "delete", "moved.txt", "--confirm", "--json"])
            .status
            .success()
    );
    assert!(
        server
            .cli(&["files", "mkdir", "empty", "--json"])
            .status
            .success()
    );
    let list = server.cli(&["files", "list", "--json"]);
    assert!(list.status.success());
    let result: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(result["data"]["entries"].as_array().unwrap().len(), 1);
}

#[test]
fn real_daemon_and_cli_share_metrics_and_protect_credentials() {
    let mut server = Server::start();
    let output = server.cli(&["system", "current", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert!(json["data"]["memory_total_bytes"].as_u64().unwrap() > 0);
    assert!(json["data"]["cpu_percent"].is_number());
    let output = server.cli(&[
        "processes",
        "list",
        "--limit",
        "2",
        "--sort",
        "memory",
        "--json",
    ]);
    assert!(output.status.success());
    let list: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(list["data"]["processes"].as_array().unwrap().len() <= 2);
    let other_token = server._temp.path().join("wrong-token");
    bot_vm_ops::auth::load_or_create_token(&other_token).unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args(["system", "current", "--json", "--server"])
        .arg(&server.base)
        .arg("--token-file")
        .arg(&other_token)
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(3));
    assert!(denied.stdout.is_empty());
    let json: serde_json::Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert_eq!(json["error"]["code"], "unauthorized");

    #[cfg(unix)]
    {
        // Signal only the daemon created by this test, then require graceful exit.
        let result = unsafe { libc::kill(server.child.id() as i32, libc::SIGTERM) };
        assert_eq!(result, 0);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = server.child.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            assert!(Instant::now() < deadline, "SIGTERM did not stop daemon");
            thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn invalid_config_fails_before_creating_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let token = temp.path().join("token");
    let output = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args(["serve", "--bind", "0.0.0.0:9876", "--json", "--token-file"])
        .arg(&token)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!token.exists());
    let json: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(json["error"]["code"], "operation_failed");
}

#[tokio::test]
async fn browser_websocket_closes_when_its_session_is_revoked() {
    use futures_util::StreamExt;
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
    let server = Server::start();
    let token = std::fs::read_to_string(&server.token).unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let response = client
        .post(format!("{}/api/session", server.base))
        .header("Origin", &server.base)
        .json(&serde_json::json!({"token": token.trim()}))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let data: serde_json::Value = response.json().await.unwrap();
    let mut request = format!("{}/api/stream", server.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("Origin", server.base.parse().unwrap());
    request
        .headers_mut()
        .insert("Cookie", cookie.parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
    let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let snapshot: serde_json::Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
    assert_eq!(snapshot["schema_version"], 1);
    assert!(
        snapshot["data"]["system"]["memory_total_bytes"]
            .as_u64()
            .unwrap()
            > 0
    );
    let response = client
        .delete(format!("{}/api/session", server.base))
        .header("Origin", &server.base)
        .header("Cookie", &cookie)
        .header("X-CSRF-Token", data["data"]["csrf_token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match socket.next().await {
                None | Some(Ok(Message::Close(_))) => break,
                Some(Err(_)) => break,
                _ => {}
            }
        }
    })
    .await
    .expect("revoked stream stayed connected");
    assert_eq!(
        client
            .get(format!("{}/api/system/current", server.base))
            .header("Cookie", cookie)
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
}

#[cfg(unix)]
#[test]
fn incomplete_http_client_cannot_block_shutdown_indefinitely() {
    use std::io::Write;
    let mut server = Server::start();
    let address = server.base.strip_prefix("http://").unwrap();
    let mut stalled = std::net::TcpStream::connect(address).unwrap();
    stalled
        .write_all(b"GET /api/health HTTP/1.1\r\nHost: ")
        .unwrap();
    thread::sleep(Duration::from_millis(50));
    assert_eq!(
        unsafe { libc::kill(server.child.id() as i32, libc::SIGTERM) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(status) = server.child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            Instant::now() < deadline,
            "incomplete client prevented shutdown"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test]
async fn history_cli_queries_the_services_persisted_samples_with_json_and_limits() {
    let server = Server::start();
    let now = bot_vm_ops::model::unix_ms();
    let from = (now - 60_000).to_string();
    let to = now.to_string();
    let http = reqwest::Client::new()
        .get(format!("{}/api/history", server.base))
        .query(&[
            ("from", from.as_str()),
            ("to", to.as_str()),
            ("limit", "1"),
            ("object", "system"),
            ("resolution", "10s"),
        ])
        .header(
            reqwest::header::AUTHORIZATION,
            bot_vm_ops::auth::read_token(&server.token)
                .unwrap()
                .bearer(),
        )
        .send()
        .await
        .unwrap();
    assert!(http.status().is_success());
    let http_json: serde_json::Value = http.json().await.unwrap();
    let output = server.cli(&[
        "history",
        "query",
        "--from",
        &from,
        "--to",
        &to,
        "--limit",
        "1",
        "--object",
        "system",
        "--resolution",
        "10s",
        "--json",
    ]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json, http_json);
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["data"]["points"].as_array().unwrap().len(), 1);
    assert!(
        json["data"]["points"][0]["memory_used_bytes"]["average"]
            .as_f64()
            .unwrap()
            > 0.0
    );
    assert!(server._temp.path().join("history.sqlite").is_file());

    let network_id = "0000000000000000";
    let network_http = reqwest::Client::new()
        .get(format!("{}/api/history", server.base))
        .query(&[
            ("from", from.as_str()),
            ("to", to.as_str()),
            ("limit", "1"),
            ("object", "network"),
            ("resolution", "10s"),
            ("device_id", network_id),
        ])
        .header(
            reqwest::header::AUTHORIZATION,
            bot_vm_ops::auth::read_token(&server.token)
                .unwrap()
                .bearer(),
        )
        .send()
        .await
        .unwrap();
    assert!(network_http.status().is_success());
    let network_http_json: serde_json::Value = network_http.json().await.unwrap();
    let network_cli = server.cli(&[
        "history",
        "query",
        "--from",
        &from,
        "--to",
        &to,
        "--limit",
        "1",
        "--object",
        "network",
        "--resolution",
        "10s",
        "--device-id",
        network_id,
        "--json",
    ]);
    assert!(network_cli.status.success());
    assert!(network_cli.stderr.is_empty());
    let network_cli_json: serde_json::Value = serde_json::from_slice(&network_cli.stdout).unwrap();
    assert_eq!(network_cli_json, network_http_json);

    let process_from = (now - 60 * 60 * 1000).to_string();
    let process_http = reqwest::Client::new()
        .get(format!("{}/api/history", server.base))
        .query(&[
            ("from", process_from.as_str()),
            ("to", to.as_str()),
            ("limit", "2000"),
            ("object", "process"),
            ("resolution", "30s"),
        ])
        .header(
            reqwest::header::AUTHORIZATION,
            bot_vm_ops::auth::read_token(&server.token)
                .unwrap()
                .bearer(),
        )
        .send()
        .await
        .unwrap();
    assert!(process_http.status().is_success());
    let process_http_json: serde_json::Value = process_http.json().await.unwrap();
    let process_cli = server.cli(&[
        "history",
        "query",
        "--from",
        &process_from,
        "--to",
        &to,
        "--limit",
        "2000",
        "--object",
        "process",
        "--resolution",
        "30s",
        "--json",
    ]);
    assert!(
        process_cli.status.success(),
        "{}",
        String::from_utf8_lossy(&process_cli.stderr)
    );
    assert!(process_cli.stderr.is_empty());
    let process_cli_json: serde_json::Value = serde_json::from_slice(&process_cli.stdout).unwrap();
    assert_eq!(process_cli_json, process_http_json);

    let invalid = server.cli(&["history", "query", "--from", &to, "--to", &from, "--json"]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&invalid.stderr).unwrap();
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("earlier")
    );

    let invalid_object = server.cli(&[
        "history", "query", "--from", &from, "--to", &to, "--object", "unknown", "--json",
    ]);
    assert_eq!(invalid_object.status.code(), Some(1));
    assert!(invalid_object.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&invalid_object.stderr).unwrap();
    assert_eq!(error["error"]["code"], "operation_failed");

    let wrong_token = server._temp.path().join("wrong-token");
    bot_vm_ops::auth::load_or_create_token(&wrong_token).unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args([
            "history", "query", "--from", &from, "--to", &to, "--json", "--server",
        ])
        .arg(&server.base)
        .arg("--token-file")
        .arg(&wrong_token)
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(3));
    assert!(denied.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert_eq!(error["error"]["code"], "unauthorized");
}
