#![allow(dead_code)]

//! Shared helpers for the CLI behavioral suite.
//!
//! Every command runs the compiled `bot-vm-ops` binary. Credentials, config,
//! and data stay under a temporary directory. Nothing here binds port 9876 or
//! reads a production data directory.

use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

pub const BIN: &str = env!("CARGO_BIN_EXE_bot-vm-ops");

pub struct Isolated {
    temp: tempfile::TempDir,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub token: PathBuf,
}

impl Isolated {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().expect("temp dir");
        let config = temp.path().join("config");
        let data = temp.path().join("data");
        let state = temp.path().join("state");
        for directory in [&config, &data, &state] {
            fs::create_dir_all(directory).unwrap();
            let mut permissions = fs::metadata(directory).unwrap().permissions();
            permissions.set_mode(0o700);
            fs::set_permissions(directory, permissions).unwrap();
        }
        let token = data.join("token");
        Self {
            config,
            data,
            state,
            token,
            temp,
        }
    }

    pub fn root(&self) -> &Path {
        self.temp.path()
    }

    pub fn command(&self) -> Command {
        let mut command = Command::new(BIN);
        command
            .current_dir(self.root())
            .env("HOME", self.root())
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CACHE_HOME", self.root().join("cache"))
            .arg("--config-dir")
            .arg(&self.config);
        command
    }

    pub fn run(&self, args: &[&str]) -> Output {
        let mut command = self.command();
        command.args(args);
        command.output().expect("spawn bot-vm-ops")
    }
}

pub struct Running {
    child: Child,
    pub base: String,
    pub token: PathBuf,
    pub files: Option<PathBuf>,
    isolated: Isolated,
    log: Arc<Mutex<String>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Running {
    pub fn start(isolated: Isolated, file_root: Option<&Path>) -> Self {
        let log = Arc::new(Mutex::new(String::new()));
        let mut command = isolated.command();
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
                "--max-cached-processes",
                "16384",
                "--worker-threads",
                "1",
                "--no-grok-discovery",
                "--data-dir",
            ])
            .arg(&isolated.data)
            .arg("--log-dir")
            .arg(&isolated.state)
            .arg("--history-db")
            .arg(isolated.data.join("history.sqlite"))
            .arg("--token-file")
            .arg(&isolated.token);
        let files = file_root.map(|path| {
            let canonical = path.canonicalize().expect("file root");
            command.arg("--file-root").arg(&canonical);
            canonical
        });
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn serve");
        let stderr = child.stderr.take().expect("stderr");
        let (sender, receiver) = std::sync::mpsc::channel();
        let captured = Arc::clone(&log);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(base) = line.strip_prefix("listening on ") {
                    let _ = sender.send(base.to_owned());
                }
                let mut buffer = captured.lock().expect("log");
                if buffer.len() < 16 * 1024 {
                    buffer.push_str(&line);
                    buffer.push('\n');
                }
            }
        });
        let base = receiver
            .recv_timeout(Duration::from_secs(15))
            .unwrap_or_else(|_| {
                let _ = child.kill();
                panic!("serve did not listen:\n{}", log.lock().expect("log"));
            });
        assert!(
            base.starts_with("http://127.0.0.1:") || base.starts_with("http://[::1]:"),
            "unexpected bind {base}"
        );
        let mut server = Self {
            child,
            base,
            token: isolated.token.clone(),
            files,
            isolated,
            log,
        };
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if server.child.try_wait().ok().flatten().is_some() {
                panic!("serve exited early:\n{}", server.log.lock().expect("log"));
            }
            let health = server.cli(&["health", "--json"]);
            if health.status.success() {
                break;
            }
            assert!(Instant::now() < deadline, "serve never became ready");
            thread::sleep(Duration::from_millis(50));
        }
        server
    }

    pub fn cli(&self, args: &[&str]) -> Output {
        let mut command = self.isolated.command();
        command
            .args(args)
            .arg("--server")
            .arg(&self.base)
            .arg("--token-file")
            .arg(&self.token);
        let output = command.output().expect("spawn cli");
        if let Ok(secret) = fs::read_to_string(&self.token) {
            let secret = secret.trim();
            if secret.len() == 64 {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(!stdout.contains(secret), "stdout leaked the service token");
                assert!(!stderr.contains(secret), "stderr leaked the service token");
            }
        }
        output
    }
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

pub fn parse_json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or_else(|error| {
        panic!("invalid JSON ({error}): {}", String::from_utf8_lossy(bytes))
    })
}

pub fn json_stdout(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "expected success, stderr={}",
        stderr(output)
    );
    let value = parse_json(&output.stdout);
    assert_eq!(value["schema_version"], 1, "stdout shape");
    assert!(value.get("data").is_some(), "missing data");
    value
}

pub fn json_error(output: &Output) -> Value {
    assert!(
        !output.status.success(),
        "expected failure, stdout={}",
        stdout(output)
    );
    assert!(output.stdout.is_empty(), "stdout={}", stdout(output));
    let value = parse_json(&output.stderr);
    assert_eq!(value["schema_version"], 1);
    assert!(value["error"]["code"].as_str().unwrap().len() > 1);
    assert!(value["error"]["message"].as_str().unwrap().len() > 1);
    value
}

pub fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    port
}
