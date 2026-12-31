use rusqlite::Connection;
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn has_audit_operation(database: &Path, operation: &str) -> bool {
    let connection = Connection::open(database).unwrap();
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM operation_audit WHERE operation=?1)",
            [operation],
            |row| row.get(0),
        )
        .unwrap()
}

const BINARY: &str = env!("CARGO_BIN_EXE_bot-vm-ops");

struct TestHome {
    root: tempfile::TempDir,
    home: PathBuf,
    config_base: PathBuf,
    data_base: PathBuf,
    state_base: PathBuf,
    cache_base: PathBuf,
    runtime_dir: PathBuf,
}

impl TestHome {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config_base = home.join("persistent/config");
        let data_base = home.join("persistent/data");
        let state_base = home.join("persistent/state");
        let cache_base = home.join("persistent/cache");
        let runtime_dir = root.path().join("runtime");
        std::fs::create_dir_all(&config_base).unwrap();
        std::fs::create_dir_all(&data_base).unwrap();
        std::fs::create_dir_all(&state_base).unwrap();
        std::fs::create_dir_all(&cache_base).unwrap();
        std::fs::create_dir(&runtime_dir).unwrap();
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        Self {
            root,
            home,
            config_base,
            data_base,
            state_base,
            cache_base,
            runtime_dir,
        }
    }

    fn app_config(&self) -> PathBuf {
        self.config_base.join("bot-vm-ops")
    }

    fn app_data(&self) -> PathBuf {
        self.data_base.join("bot-vm-ops")
    }

    fn app_state(&self) -> PathBuf {
        self.state_base.join("bot-vm-ops")
    }

    fn apply_environment(&self, command: &mut Command) {
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config_base)
            .env("XDG_DATA_HOME", &self.data_base)
            .env("XDG_STATE_HOME", &self.state_base)
            .env("XDG_CACHE_HOME", &self.cache_base)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir);
    }
}

struct Service {
    child: Child,
    binary: PathBuf,
    base: String,
    install_dir: PathBuf,
    home: PathBuf,
    config_base: PathBuf,
    data_base: PathBuf,
    state_base: PathBuf,
    cache_base: PathBuf,
    runtime_dir: PathBuf,
}

impl Service {
    fn start(home: &TestHome, install_dir: &Path, extra_args: &[&str]) -> Self {
        std::fs::create_dir_all(install_dir).unwrap();
        let mut command = Command::new(BINARY);
        command
            .current_dir(install_dir)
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
            ])
            .args(extra_args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        home.apply_environment(&mut command);
        let mut child = command.spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut sent_address = false;
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if !sent_address && let Some(address) = line.strip_prefix("listening on ") {
                    let _ = sender.send(address.to_owned());
                    sent_address = true;
                }
            }
        });
        let base = receiver
            .recv_timeout(Duration::from_secs(10))
            .expect("temporary service did not start");
        Self {
            child,
            binary: PathBuf::from(BINARY),
            base,
            install_dir: install_dir.to_path_buf(),
            home: home.home.clone(),
            config_base: home.config_base.clone(),
            data_base: home.data_base.clone(),
            state_base: home.state_base.clone(),
            cache_base: home.cache_base.clone(),
            runtime_dir: home.runtime_dir.clone(),
        }
    }

    fn query_history(&self, from: u64, to: u64) -> Output {
        let from = from.to_string();
        let to = to.to_string();
        let mut command = Command::new(&self.binary);
        command.current_dir(&self.install_dir).args([
            "history", "query", "--from", &from, "--to", &to, "--limit", "1000", "--json",
            "--server", &self.base,
        ]);
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config_base)
            .env("XDG_DATA_HOME", &self.data_base)
            .env("XDG_STATE_HOME", &self.state_base)
            .env("XDG_CACHE_HOME", &self.cache_base)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .output()
            .unwrap()
    }

    fn cli(&self, token_file: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(&self.binary);
        command
            .current_dir(&self.install_dir)
            .args(args)
            .args(["--json", "--server"])
            .arg(&self.base)
            .arg("--token-file")
            .arg(token_file);
        command
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config_base)
            .env("XDG_DATA_HOME", &self.data_base)
            .env("XDG_STATE_HOME", &self.state_base)
            .env("XDG_CACHE_HOME", &self.cache_base)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .output()
            .unwrap()
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn history_points(output: &Output) -> Vec<u64> {
    assert!(
        output.status.success(),
        "history query failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    value["data"]["points"]
        .as_array()
        .unwrap()
        .iter()
        .map(|point| point["from_unix_ms"].as_u64().unwrap())
        .collect()
}

fn run_serve(home: &TestHome, args: &[&str]) -> Output {
    let mut command = Command::new(BINARY);
    command.args(args).arg("--json").stdout(Stdio::null());
    home.apply_environment(&mut command);
    command.output().unwrap()
}

#[test]
fn xdg_credentials_and_history_survive_a_change_in_install_working_directory() {
    let home = TestHome::new();
    let install_a = home.root.path().join("npm-release-a");
    let install_b = home.root.path().join("npm-release-b");
    let mut first = Service::start(&home, &install_a, &[]);
    let token_path = home.app_config().join("token");
    let history_path = home.app_data().join("history.sqlite");
    let token_before = std::fs::read(&token_path).unwrap();
    assert!(history_path.is_file());

    let from = now_ms().saturating_sub(60_000);
    let mut to = now_ms();
    let deadline = Instant::now() + Duration::from_secs(10);
    let first_points = loop {
        let points = history_points(&first.query_history(from, to));
        if !points.is_empty() {
            break points;
        }
        assert!(
            Instant::now() < deadline,
            "service did not persist a history sample"
        );
        thread::sleep(Duration::from_millis(200));
        to = now_ms();
    };
    let original_bucket = first_points[0];

    // Cross a history bucket boundary so the restarted service cannot recreate
    // the old point from a fresh sample in the same 10-second bucket.
    let remainder = now_ms() % 10_000;
    thread::sleep(Duration::from_millis(10_250 - remainder));
    to = now_ms();
    first.stop();

    let second = Service::start(&home, &install_b, &[]);
    assert_eq!(std::fs::read(&token_path).unwrap(), token_before);
    let restored_points = history_points(&second.query_history(from, to));
    assert!(
        restored_points.contains(&original_bucket),
        "existing history bucket disappeared after changing working directory"
    );
    assert!(history_path.metadata().unwrap().len() > 0);
}

#[test]
fn legacy_token_file_keeps_its_location_and_sibling_history_database() {
    let home = TestHome::new();
    let legacy_dir = home.root.path().join("legacy-data");
    let token_path = legacy_dir.join("token");
    let token_arg = token_path.to_str().unwrap();
    let service = Service::start(&home, home.root.path(), &["--token-file", token_arg]);
    assert!(service.base.starts_with("http://127.0.0.1:"));
    assert!(token_path.is_file());
    assert!(legacy_dir.join("history.sqlite").is_file());
    assert!(!home.app_config().join("token").exists());
}

#[test]
fn file_audit_uses_history_database_for_legacy_and_explicit_paths() {
    let home = TestHome::new();
    let legacy_dir = home.root.path().join("legacy-audit");
    let token_path = legacy_dir.join("token");
    let file_root = home.root.path().join("files");
    std::fs::create_dir(&file_root).unwrap();
    let token_arg = token_path.to_str().unwrap();
    let file_root_arg = file_root.to_str().unwrap();
    let service = Service::start(
        &home,
        home.root.path(),
        &["--token-file", token_arg, "--file-root", file_root_arg],
    );
    let modified = service.cli(&token_path, &["files", "mkdir", "legacy-created"]);
    assert!(
        modified.status.success(),
        "{}",
        String::from_utf8_lossy(&modified.stderr)
    );
    assert!(has_audit_operation(
        &legacy_dir.join("history.sqlite"),
        "mkdir"
    ));
    assert!(!legacy_dir.join("file-audit.jsonl").exists());
    assert!(!home.app_state().exists());
    drop(service);

    let explicit_home = TestHome::new();
    let explicit_legacy_dir = explicit_home.root.path().join("legacy-audit");
    let explicit_token = explicit_legacy_dir.join("token");
    let explicit_file_root = explicit_home.root.path().join("files");
    let explicit_log_dir = explicit_home.root.path().join("selected-logs");
    std::fs::create_dir(&explicit_file_root).unwrap();
    std::fs::create_dir(&explicit_log_dir).unwrap();
    let explicit_token_arg = explicit_token.to_str().unwrap();
    let explicit_file_root_arg = explicit_file_root.to_str().unwrap();
    let explicit_log_arg = explicit_log_dir.to_str().unwrap();
    let explicit_service = Service::start(
        &explicit_home,
        explicit_home.root.path(),
        &[
            "--token-file",
            explicit_token_arg,
            "--file-root",
            explicit_file_root_arg,
            "--log-dir",
            explicit_log_arg,
        ],
    );
    let modified = explicit_service.cli(&explicit_token, &["files", "mkdir", "explicit-created"]);
    assert!(
        modified.status.success(),
        "{}",
        String::from_utf8_lossy(&modified.stderr)
    );
    assert!(has_audit_operation(
        &explicit_legacy_dir.join("history.sqlite"),
        "mkdir"
    ));
    assert!(!explicit_log_dir.join("file-audit.jsonl").exists());
    assert!(!explicit_legacy_dir.join("file-audit.jsonl").exists());
    assert!(!explicit_home.app_state().exists());
}

#[test]
fn explicit_config_data_and_log_directories_are_used_by_the_service() {
    let home = TestHome::new();
    let config_dir = home.root.path().join("selected-config");
    let data_dir = home.root.path().join("selected-data");
    let log_dir = home.root.path().join("selected-logs");
    let file_root = home.root.path().join("files");
    for directory in [&config_dir, &data_dir, &log_dir, &file_root] {
        std::fs::create_dir(directory).unwrap();
    }
    let config_arg = config_dir.to_str().unwrap();
    let data_arg = data_dir.to_str().unwrap();
    let log_arg = log_dir.to_str().unwrap();
    let file_root_arg = file_root.to_str().unwrap();
    let _service = Service::start(
        &home,
        home.root.path(),
        &[
            "--config-dir",
            config_arg,
            "--data-dir",
            data_arg,
            "--log-dir",
            log_arg,
            "--file-root",
            file_root_arg,
        ],
    );

    assert!(config_dir.join("token").is_file());
    assert!(data_dir.join("history.sqlite").is_file());
    assert!(!log_dir.join("file-audit.jsonl").exists());
    assert!(!home.app_config().join("token").exists());
    assert!(!home.app_data().join("history.sqlite").exists());
}

#[test]
fn explicit_paths_override_xdg_and_unsafe_directories_fail_clearly() {
    let home = TestHome::new();
    let explicit_config = home.root.path().join("explicit-config");
    std::fs::create_dir(&explicit_config).unwrap();
    let readonly_config = home.root.path().join("readonly-config");
    std::fs::create_dir(&readonly_config).unwrap();
    std::fs::set_permissions(&readonly_config, std::fs::Permissions::from_mode(0o500)).unwrap();

    let readonly = run_serve(
        &home,
        &[
            "--config-dir",
            readonly_config.to_str().unwrap(),
            "serve",
            "--bind",
            "127.0.0.1:0",
        ],
    );
    assert!(!readonly.status.success());
    let message = String::from_utf8_lossy(&readonly.stderr);
    assert!(message.contains("configuration directory"), "{message}");
    assert!(
        message.contains("read, write, and search permission"),
        "{message}"
    );

    let target = home.root.path().join("data-target");
    std::fs::create_dir(&target).unwrap();
    let data_link = home.root.path().join("data-link");
    symlink(&target, &data_link).unwrap();
    let symlink_result = run_serve(
        &home,
        &[
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--data-dir",
            data_link.to_str().unwrap(),
        ],
    );
    assert!(!symlink_result.status.success());
    assert!(
        String::from_utf8_lossy(&symlink_result.stderr).contains("must not be a symbolic link")
    );

    let wrong_type = home.root.path().join("log-file");
    std::fs::write(&wrong_type, "not a directory").unwrap();
    let file_result = run_serve(
        &home,
        &[
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--log-dir",
            wrong_type.to_str().unwrap(),
        ],
    );
    assert!(!file_result.status.success());
    assert!(String::from_utf8_lossy(&file_result.stderr).contains("must be a directory"));

    let explicit_token = home.root.path().join("explicit-config/token");
    let _explicit = Service::start(
        &home,
        home.root.path(),
        &[
            "--config-dir",
            explicit_config.to_str().unwrap(),
            "--token-file",
            home.root.path().join("explicit-token").to_str().unwrap(),
        ],
    );
    assert!(home.root.path().join("explicit-token").is_file());
    assert!(
        !explicit_token.exists(),
        "--token-file should override --config-dir"
    );
}
