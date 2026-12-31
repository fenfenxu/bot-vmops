use bot_vm_ops::bot::{
    AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry, CapabilityStatus,
    config::{BOT_REGISTRY_FILE_NAME, MAX_REGISTRY_BYTES, load_registry_file},
};
use rusqlite::Connection;
use std::{
    fs,
    io::{BufRead, BufReader},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BINARY: &str = env!("CARGO_BIN_EXE_bot-vm-ops");

fn definition(id: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).unwrap(),
        name: format!("Test Bot {id}"),
        adapter_kind: "generic".into(),
        working_dir: String::new(),
        log_root: None,
        match_conditions: BotMatchConditions {
            process_name: Some(format!("b04i-no-process-{}-{id}", std::process::id())),
            systemd_unit: None,
            cgroup: None,
            env: Default::default(),
        },
        capabilities: AdapterCapabilities {
            process_discovery: CapabilityStatus::Supported,
            resource_usage: CapabilityStatus::Supported,
            logs: CapabilityStatus::Unsupported {
                reason: "Not part of this runtime test".into(),
            },
            diagnostics: CapabilityStatus::Unsupported {
                reason: "Not part of this runtime test".into(),
            },
        },
    }
}

#[test]
fn registry_file_is_optional_bounded_and_preserves_stable_ids() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(BOT_REGISTRY_FILE_NAME);

    let missing = load_registry_file(&path).expect("a missing registry means no Bots");
    assert!(missing.bots().is_empty());

    let original = BotRegistry::new(vec![definition("b04i-stable")]).unwrap();
    fs::write(&path, original.to_json().unwrap()).unwrap();
    let first_load = load_registry_file(&path).unwrap();
    assert_eq!(
        first_load.get(&BotId::new("b04i-stable").unwrap()),
        original.bots().first()
    );
    drop(first_load);
    let second_load = load_registry_file(&path).unwrap();
    assert_eq!(second_load.bots()[0].id.as_str(), "b04i-stable");

    fs::write(&path, b"{not-json").unwrap();
    let invalid = load_registry_file(&path).unwrap_err().to_string();
    assert!(invalid.contains("invalid Bot registry"), "{invalid}");

    fs::write(&path, vec![b' '; MAX_REGISTRY_BYTES + 1]).unwrap();
    let oversized = load_registry_file(&path).unwrap_err().to_string();
    assert!(oversized.contains("exceeds"), "{oversized}");
}

#[test]
fn engineering_guide_registry_example_matches_the_runtime_schema() {
    let documentation = include_str!("../docs/dev/engineering.md");
    let example = documentation
        .split_once("示例：\n\n```json\n")
        .expect("engineering guide should include a JSON registry example")
        .1
        .split_once("\n```")
        .expect("JSON registry example should close its code block")
        .0;
    let registry = BotRegistry::from_json(example).unwrap();

    assert_eq!(registry.bots().len(), 1);
    assert_eq!(registry.bots()[0].id.as_str(), "worker-a");
}

#[test]
fn registry_file_defaults_omitted_match_conditions_to_empty() {
    let original = BotRegistry::new(vec![definition("b04i-default-match-conditions")]).unwrap();
    let mut json = serde_json::to_value(original).unwrap();
    let bot = json["bots"][0]
        .as_object_mut()
        .expect("serialized Bot should be an object");
    assert!(bot.remove("match_conditions").is_some());

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join(BOT_REGISTRY_FILE_NAME);
    fs::write(path, json.to_string()).unwrap();
    let registry = load_registry_file(&temp.path().join(BOT_REGISTRY_FILE_NAME)).unwrap();

    assert_eq!(
        registry.bots()[0].match_conditions,
        BotMatchConditions::default()
    );
}

#[test]
fn serve_starts_without_a_registry_file_in_a_temporary_config_directory() {
    let paths = TemporaryPaths::new();
    assert!(!paths.registry().exists());

    let service = TemporaryServe::start(&paths);
    service.stop();
}

#[test]
fn serve_passes_the_registry_to_the_collector_and_reuses_bot_id_after_restart() {
    let paths = TemporaryPaths::new();
    let registry = BotRegistry::new(vec![definition("b04i-stable")]).unwrap();
    fs::write(paths.registry(), registry.to_json().unwrap()).unwrap();

    let first = TemporaryServe::start(&paths);
    wait_for_bot_sample(&paths.history_db, "b04i-stable", 0);
    let first_sampled_at = latest_bot_sample(&paths.history_db, "b04i-stable");
    first.stop();

    let second = TemporaryServe::start(&paths);
    wait_for_bot_sample(&paths.history_db, "b04i-stable", first_sampled_at);
    let sample = latest_bot_sample_json(&paths.history_db, "b04i-stable");
    assert_eq!(sample["bot_id"], "b04i-stable");
    second.stop();
}

#[test]
fn invalid_and_oversized_registries_fail_before_bind_or_collector_start() {
    let paths = TemporaryPaths::new();
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let bind = occupied.local_addr().unwrap().to_string();

    for (contents, expected_error) in [
        (b"{not-json".to_vec(), "invalid Bot registry"),
        (
            serde_json::to_vec(&serde_json::json!({"bots": [{"id": "bad id"}]})).unwrap(),
            "invalid Bot registry",
        ),
        (vec![b' '; MAX_REGISTRY_BYTES + 1], "exceeds"),
    ] {
        fs::write(paths.registry(), contents).unwrap();
        let output = paths.command(&bind).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains(expected_error), "{stderr}");
        assert!(
            !stderr.contains("cannot bind local service port"),
            "registry validation must happen before bind: {stderr}"
        );
        assert!(
            !paths.history_db.exists(),
            "invalid startup must not create the history database"
        );
        assert!(
            !paths.config_dir.join("token").exists(),
            "invalid startup must not create credentials"
        );
    }
}

struct TemporaryPaths {
    _root: tempfile::TempDir,
    config_dir: PathBuf,
    data_dir: PathBuf,
    log_dir: PathBuf,
    history_db: PathBuf,
}

impl TemporaryPaths {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let config_dir = root.path().join("config");
        let data_dir = root.path().join("data");
        let log_dir = root.path().join("logs");
        for directory in [&config_dir, &data_dir, &log_dir] {
            fs::create_dir(directory).unwrap();
        }
        let history_db = root.path().join("history.sqlite");
        Self {
            _root: root,
            config_dir,
            data_dir,
            log_dir,
            history_db,
        }
    }

    fn registry(&self) -> PathBuf {
        self.config_dir.join(BOT_REGISTRY_FILE_NAME)
    }

    fn command(&self, bind: &str) -> Command {
        let mut command = Command::new(BINARY);
        command
            .args([
                "serve",
                "--bind",
                bind,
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

struct TemporaryServe {
    child: Child,
}

impl TemporaryServe {
    fn start(paths: &TemporaryPaths) -> Self {
        let mut child = paths.command("127.0.0.1:0").spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut announced_ready = false;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !announced_ready && line.starts_with("listening on ") {
                    let _ = sender.send(line);
                    announced_ready = true;
                }
            }
        });
        receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("temporary serve did not reach its listening state");
        Self { child }
    }

    fn stop(mut self) {
        stop_child(&mut self.child);
    }
}

impl Drop for TemporaryServe {
    fn drop(&mut self) {
        stop_child(&mut self.child);
    }
}

fn stop_child(child: &mut Child) {
    if child.try_wait().unwrap().is_some() {
        return;
    }
    // The child is the isolated test service launched above; SIGTERM follows
    // the same graceful shutdown path as a deployed serve process.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let _ = child.wait();
}

fn wait_for_bot_sample(database: &Path, bot_id: &str, newer_than: u64) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if latest_bot_sampled_at(database, bot_id).is_some_and(|sampled_at| sampled_at > newer_than)
        {
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
    panic!("collector did not persist a Bot sample for {bot_id} newer than {newer_than}");
}

fn latest_bot_sample(database: &Path, bot_id: &str) -> u64 {
    latest_bot_sampled_at(database, bot_id).expect("registered Bot sample should be persisted")
}

fn latest_bot_sampled_at(database: &Path, bot_id: &str) -> Option<u64> {
    let connection = Connection::open(database).ok()?;
    connection
        .query_row(
            "SELECT MAX(sampled_at_unix_ms) FROM bot_resource_history WHERE bot_id=?1",
            [bot_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .ok()?
        .and_then(|value| u64::try_from(value).ok())
}

fn latest_bot_sample_json(database: &Path, bot_id: &str) -> serde_json::Value {
    let connection = Connection::open(database).unwrap();
    let data: String = connection
        .query_row(
            "SELECT data FROM bot_resource_history WHERE bot_id=?1 ORDER BY sampled_at_unix_ms DESC LIMIT 1",
            [bot_id],
            |row| row.get(0),
        )
        .unwrap();
    serde_json::from_str(&data).unwrap()
}
