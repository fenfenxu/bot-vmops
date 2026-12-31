use serde_json::Value;
#[cfg(target_os = "linux")]
use std::net::TcpListener;
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Output},
    time::Duration,
};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_bot-vm-ops");

struct Fixture {
    _root: TempDir,
    root: PathBuf,
    token: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let root = temp.path().to_path_buf();
        let token = root.join("data/token");
        Self {
            _root: temp,
            root,
            token,
        }
    }

    fn command(&self, args: &[&str]) -> Output {
        let mut command = Command::new(PROGRAM);
        command
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_DATA_HOME", self.root.join("data-root"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .args(["--token-file"])
            .arg(&self.token)
            .args(args);
        command.output().unwrap()
    }

    #[cfg(target_os = "linux")]
    fn start(&self, bind: &str) -> Value {
        let output = self.command(&["--json", "server", "start", "--bind", bind]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: Value = serde_json::from_slice(&output.stdout).unwrap();
        value["data"].clone()
    }

    #[cfg(target_os = "linux")]
    fn stop(&self) {
        let output = self.command(&["server", "stop"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(target_os = "linux")]
struct ServiceGuard<'a>(&'a Fixture);

#[cfg(target_os = "linux")]
impl Drop for ServiceGuard<'_> {
    fn drop(&mut self) {
        let mut command = Command::new(PROGRAM);
        let _ = command
            .current_dir(&self.0.root)
            .env("HOME", &self.0.root)
            .args(["--token-file"])
            .arg(&self.0.token)
            .args(["server", "stop"])
            .output();
    }
}

#[cfg(target_os = "linux")]
fn free_loopback_port() -> u16 {
    TcpListener::bind(("127.0.0.1", 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[test]
fn server_status_reports_stopped_without_creating_runtime_directories() {
    let fixture = Fixture::new();
    let output = fixture.command(&["--json", "server", "status"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["data"]["status"], "stopped");
    assert!(!fixture.root.join("data").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn server_start_is_idempotent_and_restart_reuses_saved_configuration() {
    let fixture = Fixture::new();
    let _guard = ServiceGuard(&fixture);
    let bind = format!("127.0.0.1:{}", free_loopback_port());
    let started = fixture.start(&bind);
    assert_eq!(started["status"], "ready");
    let first_pid = started["pid"].as_u64().unwrap();

    let repeated = fixture.start(&bind);
    assert_eq!(repeated["pid"].as_u64().unwrap(), first_pid);

    let log = fixture.command(&["--json", "server", "log", "--lines", "20"]);
    assert!(
        log.status.success(),
        "{}",
        String::from_utf8_lossy(&log.stderr)
    );
    let log: Value = serde_json::from_slice(&log.stdout).unwrap();
    assert!(
        log["data"]["text"]
            .as_str()
            .unwrap()
            .contains("listening on")
    );

    let restarted = fixture.command(&["--json", "server", "restart"]);
    assert!(
        restarted.status.success(),
        "{}",
        String::from_utf8_lossy(&restarted.stderr)
    );
    let restarted: Value = serde_json::from_slice(&restarted.stdout).unwrap();
    assert_eq!(restarted["data"]["status"], "ready");
    assert_ne!(restarted["data"]["pid"].as_u64().unwrap(), first_pid);

    fixture.stop();
    fixture.stop();
    let stopped = fixture.command(&["--json", "server", "status"]);
    assert!(
        stopped.status.success(),
        "{}",
        String::from_utf8_lossy(&stopped.stderr)
    );
    let stopped: Value = serde_json::from_slice(&stopped.stdout).unwrap();
    assert_eq!(stopped["data"]["status"], "stopped");
}

#[cfg(not(target_os = "linux"))]
#[test]
fn server_start_fails_closed_when_pidfd_signaling_is_unavailable() {
    let fixture = Fixture::new();
    let output = fixture.command(&["server", "start"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Linux"));
}

#[allow(dead_code)]
fn _keep_imports_used(path: &Path, child: &mut Child) {
    let _ = (path, child, Duration::from_millis(1));
}
