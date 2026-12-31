use bot_vm_ops::{
    cli::{Cli, Command},
    config::{
        DEFAULT_TOKIO_WORKER_THREADS, MAX_TOKIO_WORKER_THREADS, MIN_TOKIO_WORKER_THREADS,
        TokioRuntimeConfig,
    },
};
use clap::Parser;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command as ProcessCommand, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn worker_thread_defaults_and_boundaries_are_explicit() {
    let default = TokioRuntimeConfig::default();
    assert_eq!(DEFAULT_TOKIO_WORKER_THREADS, 1);
    assert_eq!(default.worker_threads(), 1);
    assert!(!default.uses_multi_thread());
    let parsed_default = Cli::try_parse_from(["bot-vm-ops", "serve"]).unwrap();
    let Command::Serve(default_args) = parsed_default.command else {
        panic!("expected serve command");
    };
    assert_eq!(default_args.worker_threads, DEFAULT_TOKIO_WORKER_THREADS);

    for value in [
        MIN_TOKIO_WORKER_THREADS as u16,
        MAX_TOKIO_WORKER_THREADS as u16,
    ] {
        let config = TokioRuntimeConfig::new(value).unwrap();
        assert_eq!(config.worker_threads(), usize::from(value));
        assert_eq!(config.uses_multi_thread(), value > 1);
        let parsed = Cli::try_parse_from([
            "bot-vm-ops",
            "serve",
            "--worker-threads",
            &value.to_string(),
        ])
        .unwrap();
        let Command::Serve(args) = parsed.command else {
            panic!("expected serve command");
        };
        assert_eq!(args.worker_threads, value);
    }
    assert!(TokioRuntimeConfig::new(0).is_err());
    assert!(TokioRuntimeConfig::new((MAX_TOKIO_WORKER_THREADS + 1) as u16).is_err());
    for value in ["0", "9", "-1"] {
        assert!(
            Cli::try_parse_from(["bot-vm-ops", "serve", "--worker-threads", value]).is_err(),
            "accepted worker count {value}"
        );
    }
}

#[test]
fn invalid_worker_counts_fail_before_bind_or_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let env = IsolatedEnv::new(temp.path());
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = occupied.local_addr().unwrap().to_string();
    for value in ["0", "9"] {
        let token = temp.path().join(format!("token-{value}"));
        let output = ProcessCommand::new(binary())
            .envs(env.vars())
            .args([
                "serve",
                "--bind",
                &address,
                "--worker-threads",
                value,
                "--token-file",
            ])
            .arg(&token)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("worker-threads"), "{stderr}");
        assert!(!token.exists());
    }
    drop(occupied);
}

#[test]
fn configured_service_uses_worker_pool_and_sigterm_closes_service_threads() {
    let mut single = RunningService::start(None);
    let single_threads = wait_for_stable_thread_count(single.child.id());
    single.stop();
    assert_history_is_closed_and_valid(single.history_path());

    let mut multi = RunningService::start(Some(3));
    let multi_threads = wait_for_stable_thread_count(multi.child.id());
    eprintln!(
        "observed service threads: default={}, configured worker_threads=3 -> {}",
        single_threads, multi_threads
    );
    assert!(
        multi_threads >= single_threads + 2,
        "multi-thread runtime should have at least 2 additional threads: default={single_threads}, configured={multi_threads}"
    );
    multi.stop();
    assert_history_is_closed_and_valid(multi.history_path());
}

/// Tokio worker threads are spawned lazily, so a single read right after startup
/// races with thread creation. Poll until the count is stable or the deadline hits.
fn wait_for_stable_thread_count(pid: u32) -> usize {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut previous = 0;
    let mut stable_rounds = 0;
    loop {
        let current = process_thread_count(pid);
        if current == previous && current > 0 {
            stable_rounds += 1;
            if stable_rounds >= 3 {
                return current;
            }
        } else {
            stable_rounds = 0;
            previous = current;
        }
        assert!(Instant::now() < deadline, "thread count did not stabilize");
        thread::sleep(Duration::from_millis(50));
    }
}

fn assert_history_is_closed_and_valid(path: std::path::PathBuf) {
    assert!(path.is_file(), "SQLite database was not persisted");
    let connection = rusqlite::Connection::open(path).unwrap();
    let integrity: String = connection
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
}

#[test]
fn doctor_and_health_cli_use_temporary_paths_without_starting_collection() {
    let temp = tempfile::tempdir().unwrap();
    let env = IsolatedEnv::new(temp.path());
    let config_dir = temp.path().join("explicit-config");
    let missing_token = config_dir.join("missing-token");
    let doctor = ProcessCommand::new(binary())
        .envs(env.vars())
        .args(["--json", "--config-dir"])
        .arg(&config_dir)
        .arg("--token-file")
        .arg(&missing_token)
        .arg("doctor")
        .output()
        .unwrap();
    assert!(!doctor.stdout.is_empty());
    assert!(serde_json::from_slice::<serde_json::Value>(&doctor.stdout).is_ok());
    assert!(
        !config_dir.exists(),
        "doctor must not create credentials or config paths"
    );
    assert!(!env.config_home.exists());
    assert!(!env.data_home.exists());
    assert!(!env.state_home.exists());

    let health = ProcessCommand::new(binary())
        .envs(env.vars())
        .args(["health", "--json", "--server", "http://127.0.0.1:1"])
        .output()
        .unwrap();
    assert!(!health.status.success());
    assert!(health.stdout.is_empty());
    assert!(!env.config_home.exists());
    assert!(!env.data_home.exists());
    assert!(!env.state_home.exists());
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_bot-vm-ops")
}

struct IsolatedEnv {
    home: std::path::PathBuf,
    config_home: std::path::PathBuf,
    data_home: std::path::PathBuf,
    state_home: std::path::PathBuf,
    cache_home: std::path::PathBuf,
    runtime_dir: std::path::PathBuf,
}

impl IsolatedEnv {
    fn new(root: &std::path::Path) -> Self {
        Self {
            home: root.join("home"),
            config_home: root.join("xdg-config"),
            data_home: root.join("xdg-data"),
            state_home: root.join("xdg-state"),
            cache_home: root.join("xdg-cache"),
            runtime_dir: root.join("xdg-runtime"),
        }
    }

    fn vars(&self) -> [(&'static str, &std::ffi::OsStr); 6] {
        [
            ("HOME", self.home.as_os_str()),
            ("XDG_CONFIG_HOME", self.config_home.as_os_str()),
            ("XDG_DATA_HOME", self.data_home.as_os_str()),
            ("XDG_STATE_HOME", self.state_home.as_os_str()),
            ("XDG_CACHE_HOME", self.cache_home.as_os_str()),
            ("XDG_RUNTIME_DIR", self.runtime_dir.as_os_str()),
        ]
    }
}

struct RunningService {
    child: Child,
    temp: tempfile::TempDir,
    stderr_reader: Option<thread::JoinHandle<()>>,
}

impl RunningService {
    fn start(worker_threads: Option<u16>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let env = IsolatedEnv::new(temp.path());
        let config = temp.path().join("config");
        let data = temp.path().join("data");
        let state = temp.path().join("state");
        for path in [&config, &data, &state] {
            std::fs::create_dir(path).unwrap();
        }
        let token = config.join("token");
        let mut command = ProcessCommand::new(binary());
        command
            .envs(env.vars())
            .args(["serve", "--bind", "127.0.0.1:0", "--token-file"])
            .arg(token)
            .arg("--data-dir")
            .arg(data)
            .arg("--log-dir")
            .arg(state)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(worker_threads) = worker_threads {
            command.args(["--worker-threads", &worker_threads.to_string()]);
        }
        let mut child = command.spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        let stderr_reader = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(address) = line.strip_prefix("listening on ") {
                    let _ = sender.send(address.to_owned());
                }
            }
        });
        let address = match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(address) => address,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                panic!("temporary service did not start: {error}");
            }
        };
        assert!(address.starts_with("http://127.0.0.1:"));
        Self {
            child,
            temp,
            stderr_reader: Some(stderr_reader),
        }
    }

    fn history_path(&self) -> std::path::PathBuf {
        self.temp.path().join("data/history.sqlite")
    }

    fn stop(&mut self) {
        let pid = self.child.id();
        #[cfg(unix)]
        assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
        #[cfg(not(unix))]
        self.child.kill().unwrap();
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "service exited unsuccessfully: {status}");
                break;
            }
            assert!(
                Instant::now() < deadline,
                "service did not stop after SIGTERM"
            );
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(reader) = self.stderr_reader.take() {
            reader.join().unwrap();
        }
        assert!(
            !process_is_alive(pid),
            "service process remained after wait"
        );
    }
}

impl Drop for RunningService {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
    }
}

#[cfg(target_os = "linux")]
fn process_thread_count(pid: u32) -> usize {
    std::fs::read_dir(format!("/proc/{pid}/task"))
        .unwrap()
        .count()
}

#[cfg(target_os = "macos")]
fn process_thread_count(pid: u32) -> usize {
    let output = ProcessCommand::new("/bin/ps")
        .args(["-M", "-p", &pid.to_string()])
        .output()
        .expect("macOS ps must be available to count service threads");
    assert!(
        output.status.success(),
        "ps failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .skip(1)
        .filter(|line| !line.trim().is_empty())
        .count()
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn process_thread_count(_pid: u32) -> usize {
    panic!("runtime thread-count assertion supports Linux and macOS only");
}

#[cfg(unix)]
fn process_is_alive(pid: u32) -> bool {
    let result = unsafe { libc::kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
fn process_is_alive(_pid: u32) -> bool {
    false
}
