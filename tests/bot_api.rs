use bot_vm_ops::{
    auth,
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        config::BOT_REGISTRY_FILE_NAME,
    },
    model::unix_ms,
};
use reqwest::{Client, StatusCode, header};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BINARY: &str = env!("CARGO_BIN_EXE_bot-vm-ops");

struct TemporaryPaths {
    _root: tempfile::TempDir,
    config_dir: PathBuf,
    data_dir: PathBuf,
    log_dir: PathBuf,
    history_db: PathBuf,
}

impl TemporaryPaths {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temporary Bot API directory");
        let config_dir = root.path().join("config");
        let data_dir = root.path().join("data");
        let log_dir = root.path().join("logs");
        for directory in [&config_dir, &data_dir, &log_dir] {
            fs::create_dir(directory).expect("create temporary service directory");
        }
        let history_db = data_dir.join("history.sqlite");
        Self {
            _root: root,
            config_dir,
            data_dir,
            log_dir,
            history_db,
        }
    }

    fn registry_path(&self) -> PathBuf {
        self.config_dir.join(BOT_REGISTRY_FILE_NAME)
    }

    fn token_path(&self) -> PathBuf {
        self.config_dir.join("token")
    }

    fn write_registry(&self, registry: &BotRegistry) {
        fs::write(
            self.registry_path(),
            registry.to_json().expect("serialize test Bot registry"),
        )
        .expect("write temporary Bot registry");
    }

    fn command(&self) -> Command {
        let mut command = Command::new(BINARY);
        command
            .args([
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--sample-interval-ms",
                "250",
                "--process-interval-ms",
                "250",
                "--disk-interval-ms",
                "1000",
            ])
            .arg("--config-dir")
            .arg(&self.config_dir)
            .arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--log-dir")
            .arg(&self.log_dir)
            .arg("--history-db")
            .arg(&self.history_db)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        command
    }
}

struct TemporaryServer {
    child: Child,
    base: String,
    token_path: PathBuf,
    _stderr: Option<mpsc::Receiver<String>>,
}

impl TemporaryServer {
    fn start(paths: &TemporaryPaths) -> Self {
        let child = paths.command().spawn().expect("start temporary service");
        let (sender, receiver) = mpsc::channel();
        let mut server = Self {
            child,
            base: String::new(),
            token_path: paths.token_path(),
            _stderr: None,
        };
        let stderr = server.child.stderr.take().expect("service stderr");
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut startup_output = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = receiver.recv_timeout(remaining).unwrap_or_else(|error| {
                panic!(
                    "temporary service did not start ({error}); stderr: {}",
                    startup_output.join("\n")
                )
            });
            if let Some(base) = line.strip_prefix("listening on ") {
                server.base = base.to_owned();
                break;
            }
            startup_output.push(line);
        }
        server._stderr = Some(receiver);
        server
    }

    fn bearer(&self) -> String {
        auth::read_token(&self.token_path)
            .expect("temporary service token")
            .bearer()
    }

    fn raw_token(&self) -> String {
        self.bearer()
            .strip_prefix("Bearer ")
            .expect("bearer prefix")
            .to_owned()
    }

    async fn get(
        &self,
        path: &str,
        bearer: Option<&str>,
        cookie: Option<&str>,
        origin: Option<&str>,
    ) -> (StatusCode, Value) {
        let mut request = Client::new().get(format!("{}{}", self.base, path));
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, bearer);
        }
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        let response = request.send().await.expect("GET temporary Bot API");
        let status = response.status();
        let body = response.json().await.expect("JSON Bot API response");
        (status, body)
    }

    fn stop(&mut self) {
        if self
            .child
            .try_wait()
            .expect("check service child")
            .is_some()
        {
            return;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(self.child.id() as i32, libc::SIGTERM);
        }
        let _ = self.child.wait();
    }
}

impl Drop for TemporaryServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct SimulatedBot(Child);

impl Drop for SimulatedBot {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn bot_definition(id: &str, process_name: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).expect("valid test Bot ID"),
        name: format!("Test Bot {id}"),
        adapter_kind: "generic".into(),
        working_dir: String::new(),
        log_root: None,
        match_conditions: BotMatchConditions {
            process_name: Some(process_name.into()),
            systemd_unit: None,
            cgroup: None,
            env: Default::default(),
        },
        capabilities: AdapterCapabilities::unsupported_all("test fixture only"),
    }
}

fn write_simulated_process(directory: &Path) -> (SimulatedBot, String) {
    let name = format!("b07sim{}", std::process::id());
    // macOS 对复制到临时目录的未签名二进制可能触发 dyld 无限等待（UE 状态），
    // 直接通过 bash exec -a 启动系统 /bin/sleep 并设置唯一进程名，避免复制。
    let _ = directory;
    let child = Command::new("/bin/bash")
        .args(["-c", &format!("exec -a '{}' /bin/sleep 120", name)])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("start simulated Bot process");
    let pid = sysinfo::Pid::from_u32(child.id());
    let pids = [pid];
    let mut system = sysinfo::System::new();
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&pids),
        true,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    let process_name = system
        .process(pid)
        .expect("read simulated Bot process name")
        .name()
        .to_string_lossy()
        .into_owned();
    (SimulatedBot(child), process_name)
}

fn bot_sample_count(database: &Path, bot_id: &str) -> u64 {
    Connection::open(database)
        .expect("open temporary history database")
        .query_row(
            "SELECT COUNT(*) FROM bot_resource_history WHERE bot_id=?1",
            [bot_id],
            |row| row.get::<_, i64>(0).map(|count| count as u64),
        )
        .expect("count temporary Bot samples")
}

fn wait_for_bot_samples(database: &Path, bot_id: &str, minimum: u64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let count = bot_sample_count(database, bot_id);
        if count >= minimum {
            return count;
        }
        assert!(
            Instant::now() < deadline,
            "collector did not persist {minimum} samples for {bot_id}"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(target_os = "linux")]
fn assert_one_collector_thread(server: &TemporaryServer) {
    let tasks = PathBuf::from(format!("/proc/{}/task", server.child.id()));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let collector_threads = fs::read_dir(&tasks)
            .expect("read temporary service thread table")
            .filter_map(Result::ok)
            .filter_map(|entry| fs::read_to_string(entry.path().join("comm")).ok())
            .filter(|name| name.trim() == "metrics-collect")
            .count();
        if collector_threads > 0 {
            assert_eq!(
                collector_threads, 1,
                "the production Bot API must reuse one collector thread"
            );
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the production Bot API did not start its collector thread"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(not(target_os = "linux"))]
fn assert_one_collector_thread(_server: &TemporaryServer) {}

#[tokio::test]
async fn production_router_lists_bot_details_and_history_across_restart() {
    let paths = TemporaryPaths::new();
    let (simulated, process_name) = write_simulated_process(paths._root.path());
    let registry = BotRegistry::new(vec![
        bot_definition("b07-simulated", &process_name),
        bot_definition("b07-idle", "b07-no-such-process"),
    ])
    .unwrap();
    paths.write_registry(&registry);

    let mut first = TemporaryServer::start(&paths);
    assert_one_collector_thread(&first);
    let bearer = first.bearer();
    let (status, list) = first
        .get("/api/bots?page=1&per_page=1", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list["schema_version"], 1);
    assert_eq!(list["data"]["total"], 2);
    assert_eq!(list["data"]["total_pages"], 2);
    assert_eq!(list["data"]["bots"][0]["id"], "b07-simulated");

    let (status, detail) = first
        .get("/api/bots/b07-simulated", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail["data"]["name"], "Test Bot b07-simulated");
    assert_eq!(
        detail["data"]["match_conditions"]["process_name"],
        process_name
    );

    let before_restart = wait_for_bot_samples(&paths.history_db, "b07-simulated", 1);
    let now = unix_ms();
    let history_path = format!(
        "/api/bots/b07-simulated/history?from={}&to={now}&limit=10",
        now.saturating_sub(10 * 60 * 1000)
    );
    let (status, history) = first.get(&history_path, Some(&bearer), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(history["data"]["bot_id"], "b07-simulated");
    assert!(!history["data"]["records"].as_array().unwrap().is_empty());
    assert_eq!(
        history["data"]["records"][0]["sample"]["bot_id"],
        "b07-simulated"
    );
    first.stop();

    let mut second = TemporaryServer::start(&paths);
    let bearer = second.bearer();
    let (status, detail_after_restart) = second
        .get("/api/bots/b07-simulated", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(detail_after_restart["data"]["id"], "b07-simulated");
    let now = unix_ms();
    let history_path = format!(
        "/api/bots/b07-simulated/history?from={}&to={now}&limit=10",
        now.saturating_sub(10 * 60 * 1000)
    );
    let (status, history_after_restart) =
        second.get(&history_path, Some(&bearer), None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        !history_after_restart["data"]["records"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(bot_sample_count(&paths.history_db, "b07-simulated") >= before_restart);
    second.stop();
    drop(simulated);
}

#[tokio::test]
async fn bot_routes_enforce_auth_origin_csrf_pagination_and_history_limits() {
    let paths = TemporaryPaths::new();
    let registry = BotRegistry::new(vec![
        bot_definition("b07-one", "b07-never-match-one"),
        bot_definition("b07-two", "b07-never-match-two"),
        bot_definition("b07-three", "b07-never-match-three"),
    ])
    .unwrap();
    paths.write_registry(&registry);
    // Keep the empty-history assertion deterministic even if the collector
    // records unmatched Bot samples before the API request reaches the server.
    let empty_history_to = unix_ms().saturating_sub(60 * 60 * 1000);
    let server = TemporaryServer::start(&paths);
    let bearer = server.bearer();

    let (status, unauthorized) = server.get("/api/bots", None, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauthorized["error"]["code"], "unauthorized");

    let (status, origin_error) = server
        .get(
            "/api/bots",
            Some(&bearer),
            None,
            Some("http://evil.example"),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(origin_error["error"]["code"], "invalid_origin");

    let (status, first_page) = server
        .get("/api/bots?page=1&per_page=2", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first_page["data"]["page"], 1);
    assert_eq!(first_page["data"]["per_page"], 2);
    assert_eq!(first_page["data"]["total"], 3);
    assert_eq!(first_page["data"]["total_pages"], 2);
    assert_eq!(first_page["data"]["bots"].as_array().unwrap().len(), 2);
    let (status, second_page) = server
        .get("/api/bots?page=2&per_page=2", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second_page["data"]["bots"].as_array().unwrap().len(), 1);
    assert_eq!(second_page["data"]["bots"][0]["id"], "b07-three");

    for path in [
        "/api/bots?page=0",
        "/api/bots?page=129",
        "/api/bots?per_page=0",
        "/api/bots?per_page=51",
        "/api/bots?unexpected=value",
    ] {
        let (status, body) = server.get(path, Some(&bearer), None, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert_eq!(body["error"]["code"], "invalid_query", "{path}");
    }

    let (status, missing) = server
        .get("/api/bots/not-registered", Some(&bearer), None, None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(missing["error"]["code"], "bot_not_found");

    let now = unix_ms();
    let valid_range = format!(
        "from={}&to={empty_history_to}&limit=10",
        empty_history_to.saturating_sub(60_000)
    );
    let (status, empty_history) = server
        .get(
            &format!("/api/bots/b07-one/history?{valid_range}"),
            Some(&bearer),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        empty_history["data"]["records"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    for suffix in [
        format!("from={}&to={now}&limit=0", now.saturating_sub(60_000)),
        format!("from={}&to={now}&limit=2001", now.saturating_sub(60_000)),
        format!(
            "from={}&to={now}&limit=10",
            now.saturating_sub(366 * 24 * 60 * 60 * 1000)
        ),
        format!(
            "from={}&to={now}&limit=10",
            now.saturating_sub(31 * 24 * 60 * 60 * 1000)
        ),
        format!("from={}&to={}&limit=10", now + 120_000, now + 120_001),
    ] {
        let (status, body) = server
            .get(
                &format!("/api/bots/b07-one/history?{suffix}"),
                Some(&bearer),
                None,
                None,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{suffix}");
        assert_eq!(body["error"]["code"], "invalid_query", "{suffix}");
    }

    let (status, history_missing) = server
        .get(
            &format!("/api/bots/not-registered/history?{valid_range}"),
            Some(&bearer),
            None,
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(history_missing["error"]["code"], "bot_not_found");

    let client = Client::new();
    let bad_login = client
        .post(format!("{}/api/session", server.base))
        .header(header::ORIGIN, "http://evil.example")
        .json(&json!({"token": server.raw_token()}))
        .send()
        .await
        .expect("login with a bad Origin");
    assert_eq!(bad_login.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        bad_login.json::<Value>().await.unwrap()["error"]["code"],
        "invalid_origin"
    );

    let login = client
        .post(format!("{}/api/session", server.base))
        .header(header::ORIGIN, &server.base)
        .json(&json!({"token": server.raw_token()}))
        .send()
        .await
        .expect("same-origin browser login");
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let csrf = login.json::<Value>().await.unwrap()["data"]["csrf_token"]
        .as_str()
        .unwrap()
        .to_owned();

    let (status, browser_list) = server
        .get("/api/bots", None, Some(&cookie), Some(&server.base))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(browser_list["data"]["total"], 3);

    for token in [None, Some("invalid-csrf")] {
        let mut logout = client
            .delete(format!("{}/api/session", server.base))
            .header(header::ORIGIN, &server.base)
            .header(header::COOKIE, &cookie);
        if let Some(token) = token {
            logout = logout.header("x-csrf-token", token);
        }
        let response = logout.send().await.expect("reject invalid CSRF token");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            response.json::<Value>().await.unwrap()["error"]["code"],
            "invalid_csrf"
        );
    }
    let logout = client
        .delete(format!("{}/api/session", server.base))
        .header(header::ORIGIN, &server.base)
        .header(header::COOKIE, &cookie)
        .header("x-csrf-token", &csrf)
        .send()
        .await
        .expect("logout with valid CSRF token");
    assert_eq!(logout.status(), StatusCode::OK);
    let (status, revoked) = server
        .get("/api/bots", None, Some(&cookie), Some(&server.base))
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(revoked["error"]["code"], "unauthorized");
}
