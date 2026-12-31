use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;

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
        let temp = tempfile::tempdir().expect("temporary service directory");
        let token = temp.path().join("token");
        let child = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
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
            .arg(&token)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("start temporary service");
        let mut server = Self {
            child,
            base: String::new(),
            token,
            _temp: temp,
        };
        let stderr = server.child.stderr.take().expect("service stderr");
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
            .expect("temporary service did not start");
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

    async fn get(&self, path: &str, authenticate: bool) -> (reqwest::StatusCode, Value) {
        let mut request = reqwest::Client::new().get(format!("{}{}", self.base, path));
        if authenticate {
            request = request.header(reqwest::header::AUTHORIZATION, self.bearer());
        }
        let response = request
            .send()
            .await
            .expect("HTTP request to temporary service");
        let status = response.status();
        let json = response.json().await.expect("JSON API response");
        (status, json)
    }
}

#[tokio::test]
async fn temporary_service_authenticates_and_bounds_history_queries() {
    let server = Server::start();
    let now = bot_vm_ops::model::unix_ms();
    let from = now - 60_000;
    let path = format!("/api/history?from={from}&to={now}&limit=2000");

    let (status, denied) = server.get(&path, false).await;
    assert_eq!(status, reqwest::StatusCode::UNAUTHORIZED);
    assert_eq!(denied["error"]["code"], "unauthorized");

    let (status, response) = server.get(&path, true).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(response["schema_version"], 1);
    assert_eq!(response["data"]["object"], "system");
    assert_eq!(response["data"]["resolution_ms"], 10_000);
    assert!(response["data"]["bucket_width_ms"].as_u64().unwrap() >= 10_000);
    assert!(response["data"]["points"].as_array().unwrap().len() <= 2000);

    let invalid = [
        format!("/api/history?from={from}&to={now}&object=unknown"),
        format!("/api/history?from={from}&to={now}&limit=0"),
        format!("/api/history?from={from}&to={now}&limit=2001"),
        format!("/api/history?from={from}&to={now}&resolution=weekly"),
        format!(
            "/api/history?from={}&to={now}",
            now - 366 * bot_vm_ops::history::DAY_MS
        ),
        format!(
            "/api/history?from={}&to={}&object=system",
            now + 120_000,
            now + 120_001
        ),
        format!("/api/history?from={from}&to={now}&object=network&device_id=eth0"),
        format!("/api/history?from={from}&to={now}&object=process&pid=42"),
        format!("/api/history?from={from}&to={now}&object=process&pid=0&start_time_unix_seconds=1"),
        format!(
            "/api/history?from={}&to={now}&object=system&resolution=1m",
            now - 8 * bot_vm_ops::history::DAY_MS
        ),
    ];
    for path in invalid {
        let (status, response) = server.get(&path, true).await;
        assert_eq!(status, reqwest::StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(response["error"]["code"], "invalid_query", "{path}");
    }

    let too_many_source_buckets = format!(
        "/api/history?from={}&to={now}&object=system&resolution=10s",
        now - 2 * bot_vm_ops::history::DAY_MS
    );
    let (status, response) = server.get(&too_many_source_buckets, true).await;
    assert_eq!(status, reqwest::StatusCode::BAD_REQUEST);
    assert_eq!(response["error"]["code"], "invalid_query");

    let bounded = format!(
        "/api/history?from={}&to={now}&object=network&resolution=10s&limit=2",
        now - bot_vm_ops::history::DAY_MS + 120_000
    );
    let (status, response) = server.get(&bounded, true).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(response["data"]["object"], "network");
    assert_eq!(response["data"]["resolution_ms"], 10_000);
    assert!(response["data"]["bucket_width_ms"].as_u64().unwrap() > 10_000);
    assert!(response["data"]["points"].as_array().unwrap().len() <= 2);
    assert!(
        response["data"]["points"]
            .as_array()
            .unwrap()
            .iter()
            .all(|point| { point["disks"].as_array().is_some_and(Vec::is_empty) })
    );

    thread::sleep(Duration::from_millis(750));
    let process_to = now + 30_000;
    let process = format!(
        "/api/history?from={}&to={process_to}&object=process&resolution=30s&limit=2000",
        now - 60 * 60 * 1000
    );
    let (status, response) = server.get(&process, true).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    assert_eq!(response["data"]["resolution_ms"], 30_000);
    assert_eq!(response["data"]["bucket_width_ms"], 30_000);
    assert!(response["data"]["records"].as_array().unwrap().len() <= 2000);
    let process_record = response["data"]["records"]
        .as_array()
        .unwrap()
        .first()
        .expect("temporary service records a process sample");
    let pid = process_record["process"]["pid"].as_u64().unwrap();
    let start_time = process_record["process"]["start_time_unix_seconds"]
        .as_u64()
        .unwrap();
    let filtered = format!(
        "/api/history?from={}&to={process_to}&object=process&resolution=30s&limit=2000&pid={pid}&start_time_unix_seconds={start_time}",
        now - 60 * 60 * 1000
    );
    let (status, response) = server.get(&filtered, true).await;
    assert_eq!(status, reqwest::StatusCode::OK);
    let records = response["data"]["records"].as_array().unwrap();
    assert!(!records.is_empty());
    assert!(records.iter().all(|record| {
        record["process"]["pid"] == pid
            && record["process"]["start_time_unix_seconds"] == start_time
    }));
}
