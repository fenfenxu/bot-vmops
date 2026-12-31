use bot_vm_ops::doctor::{CheckStatus, DOCTOR_MAX_CHECKS, DoctorInputs, inspect_with};
use std::{
    fs, io,
    net::{SocketAddr, TcpListener},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    process::Command,
    sync::mpsc,
    thread::JoinHandle,
    time::{Duration, Instant},
};

fn fixture(root: &std::path::Path) -> DoctorInputs {
    let proc_root = root.join("proc");
    fs::create_dir_all(proc_root.join("self")).unwrap();
    let sys_root = root.join("sys");
    fs::create_dir_all(sys_root.join("devices")).unwrap();
    let config_dir = root.join("config");
    let data_dir = root.join("data");
    let state_dir = root.join("state");
    for path in [&config_dir, &data_dir, &state_dir] {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    DoctorInputs {
        os: "linux".into(),
        architecture: "x86_64".into(),
        proc_root,
        sys_root,
        config_dir: Some(config_dir),
        data_dir: Some(data_dir),
        state_dir: Some(state_dir),
        config_dir_explicit: false,
        path_resolution_error: None,
        service_port: SocketAddr::from(([127, 0, 0, 1], 0)),
        system_manager_socket: root.join("system-manager.sock"),
        user_manager_socket: None,
    }
}

fn check<'a>(
    report: &'a bot_vm_ops::doctor::DoctorReport,
    id: &str,
) -> &'a bot_vm_ops::doctor::DoctorCheck {
    report.checks.iter().find(|check| check.id == id).unwrap()
}

fn manager_check(inputs: DoctorInputs) -> bot_vm_ops::doctor::DoctorCheck {
    inspect_with(inputs)
        .checks
        .into_iter()
        .find(|check| check.id == "process_manager")
        .unwrap()
}

#[test]
fn fixture_report_is_bounded_and_reports_visible_capabilities() {
    let temp = tempfile::tempdir().unwrap();
    let report = inspect_with(fixture(temp.path()));

    assert_eq!(report.checks.len(), DOCTOR_MAX_CHECKS);
    assert_eq!(check(&report, "platform").status, CheckStatus::Available);
    assert_eq!(check(&report, "proc").status, CheckStatus::Available);
    assert_eq!(check(&report, "sys").status, CheckStatus::Available);
    assert_eq!(check(&report, "config_dir").status, CheckStatus::Available);
    assert_eq!(check(&report, "data_dir").status, CheckStatus::Available);
    assert_eq!(check(&report, "state_dir").status, CheckStatus::Available);
    assert_eq!(
        check(&report, "service_port").status,
        CheckStatus::Available
    );
    assert_eq!(
        check(&report, "process_manager").status,
        CheckStatus::Unavailable
    );
    for item in &report.checks {
        assert!(!item.evidence.is_empty());
        assert!(!item.recommendation.is_empty());
        assert!(item.evidence.chars().count() <= 256);
        assert!(item.recommendation.chars().count() <= 256);
        assert!(
            item.target
                .as_ref()
                .is_none_or(|value| value.chars().count() <= 256)
        );
    }
    let encoded = serde_json::to_vec(&report).unwrap();
    assert!(encoded.len() < 16 * 1024);
}

#[test]
fn denied_and_missing_directories_are_unavailable_and_never_created() {
    let temp = tempfile::tempdir().unwrap();
    let mut inputs = fixture(temp.path());
    let denied = inputs.data_dir.as_ref().unwrap();
    fs::set_permissions(denied, fs::Permissions::from_mode(0o500)).unwrap();
    let missing = temp.path().join("explicit-config-missing");
    let alias = temp.path().join("writable-parent-alias");
    std::os::unix::fs::symlink(temp.path(), &alias).unwrap();
    let default_state = alias.join("default-state");
    inputs.config_dir = Some(missing.clone());
    inputs.config_dir_explicit = true;
    inputs.state_dir = Some(default_state.clone());

    let report = inspect_with(inputs);
    assert_eq!(check(&report, "data_dir").status, CheckStatus::Unavailable);
    assert_eq!(
        check(&report, "config_dir").status,
        CheckStatus::Unavailable
    );
    assert_eq!(check(&report, "state_dir").status, CheckStatus::Available);
    assert!(!missing.exists());
    assert!(!default_state.exists());
}

#[test]
fn proc_and_sys_must_be_openable_for_read_without_enumerating_entries() {
    let temp = tempfile::tempdir().unwrap();
    let inputs = fixture(temp.path());
    let proc_mode = fs::metadata(&inputs.proc_root)
        .unwrap()
        .permissions()
        .mode();
    let devices = inputs.sys_root.join("devices");
    let devices_mode = fs::metadata(&devices).unwrap().permissions().mode();
    fs::set_permissions(&inputs.proc_root, fs::Permissions::from_mode(0o311)).unwrap();
    fs::set_permissions(&devices, fs::Permissions::from_mode(0o311)).unwrap();

    let report = inspect_with(inputs.clone());
    let proc_status = check(&report, "proc").status;
    let sys_status = check(&report, "sys").status;

    fs::set_permissions(&inputs.proc_root, fs::Permissions::from_mode(proc_mode)).unwrap();
    fs::set_permissions(&devices, fs::Permissions::from_mode(devices_mode)).unwrap();

    assert_eq!(proc_status, CheckStatus::Unavailable);
    assert_eq!(sys_status, CheckStatus::Unavailable);
    assert!(check(&report, "proc").evidence.contains("cannot be read"));
    assert!(check(&report, "sys").evidence.contains("cannot be read"));
}

#[test]
fn unsupported_platform_and_kernel_probes_are_not_reported_as_available() {
    let temp = tempfile::tempdir().unwrap();
    let mut inputs = fixture(temp.path());
    inputs.os = "macos".into();
    inputs.architecture = "aarch64".into();

    let report = inspect_with(inputs);
    assert_eq!(report.status, CheckStatus::Unsupported);
    assert_eq!(check(&report, "platform").status, CheckStatus::Unsupported);
    assert_eq!(check(&report, "proc").status, CheckStatus::Unsupported);
    assert_eq!(check(&report, "sys").status, CheckStatus::Unsupported);
    assert_eq!(
        check(&report, "process_manager").status,
        CheckStatus::Unsupported
    );
}

#[test]
fn port_conflict_is_unavailable_and_connectable_manager_socket_is_available() {
    let temp = tempfile::tempdir().unwrap();
    let mut inputs = fixture(temp.path());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    inputs.service_port = listener.local_addr().unwrap();

    let manager_path = temp.path().join("manager.sock");
    let manager = UnixListener::bind(&manager_path).unwrap();
    inputs.system_manager_socket = manager_path;
    let accept = std::thread::spawn(move || {
        let _ = manager.accept().unwrap();
    });

    let report = inspect_with(inputs);
    accept.join().unwrap();
    assert_eq!(
        check(&report, "service_port").status,
        CheckStatus::Unavailable
    );
    assert_eq!(
        check(&report, "process_manager").status,
        CheckStatus::Available
    );
}

type FixtureConnectResultReceiver = mpsc::Receiver<io::Result<UnixStream>>;

struct BlockedFixtureConnector {
    thread: JoinHandle<()>,
    result: FixtureConnectResultReceiver,
}

struct SaturatedListenerFixture {
    listener: UnixListener,
    clients: Vec<UnixStream>,
    blocked_connector: Option<BlockedFixtureConnector>,
}

fn saturate_unix_listener(path: &std::path::Path) -> SaturatedListenerFixture {
    let listener = UnixListener::bind(path).unwrap();
    let mut clients = Vec::new();
    let mut blocked = None;
    let mut full = false;
    // Linux runner kernels can have somaxconn >= 4096, so 256 connections may
    // never fill the accept queue. Keep connecting until the queue is full,
    // the deadline expires, or we hit a hard attempt cap.
    let deadline = Instant::now() + Duration::from_secs(10);
    for _ in 0..8192 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let (sender, receiver) = mpsc::channel();
        let path = path.to_path_buf();
        let thread = std::thread::spawn(move || {
            let _ = sender.send(UnixStream::connect(path));
        });
        match receiver.recv_timeout(remaining.min(Duration::from_millis(250))) {
            Ok(Ok(client)) => {
                clients.push(client);
                thread.join().unwrap();
            }
            Ok(Err(error)) => {
                thread.join().unwrap();
                assert!(
                    error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::ConnectionRefused
                        || error.kind() == io::ErrorKind::TimedOut
                        || error.raw_os_error() == Some(11), // EAGAIN
                    "unexpected listener saturation error: {error}"
                );
                full = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                blocked = Some(BlockedFixtureConnector {
                    thread,
                    result: receiver,
                });
                full = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                thread.join().unwrap();
                panic!("fixture connector ended without reporting its result");
            }
        }
    }
    if !full {
        drop(listener);
        drop(clients);
        if let Some(blocked_connector) = blocked {
            if let Ok(result) = blocked_connector
                .result
                .recv_timeout(Duration::from_secs(1))
            {
                drop(result);
                blocked_connector.thread.join().unwrap();
            } else {
                drop(blocked_connector.thread);
            }
        }
        panic!("temporary Unix listener accept queue did not fill before deadline");
    }
    SaturatedListenerFixture {
        listener,
        clients,
        blocked_connector: blocked,
    }
}

#[test]
fn manager_probe_is_bounded_on_full_accept_queue_and_falls_back_to_user_manager() {
    let temp = tempfile::tempdir().unwrap();
    let system_path = temp.path().join("system-manager.sock");
    let SaturatedListenerFixture {
        listener: system_listener,
        clients,
        blocked_connector,
    } = saturate_unix_listener(&system_path);

    let started = Instant::now();
    let (sender, receiver) = mpsc::channel();
    let probe_path = system_path.clone();
    let probe_root = temp.path().join("probe-without-fallback");
    fs::create_dir(&probe_root).unwrap();
    let no_fallback = std::thread::spawn(move || {
        let mut inputs = fixture(&probe_root);
        inputs.system_manager_socket = probe_path;
        let _ = sender.send(manager_check(inputs));
    });
    let unavailable = receiver.recv_timeout(Duration::from_millis(600)).ok();
    let unavailable_elapsed = started.elapsed();

    let user_path = temp.path().join("user-manager.sock");
    let user_listener = UnixListener::bind(&user_path).unwrap();
    let (sender, receiver) = mpsc::channel();
    let fallback_root = temp.path().join("probe-with-fallback");
    fs::create_dir(&fallback_root).unwrap();
    let system_path = system_path.clone();
    let user_path_owned = user_path.clone();
    let with_fallback = std::thread::spawn(move || {
        let mut inputs = fixture(&fallback_root);
        inputs.system_manager_socket = system_path;
        inputs.user_manager_socket = Some(user_path_owned);
        let _ = sender.send(manager_check(inputs));
    });
    let fallback = receiver.recv_timeout(Duration::from_millis(600)).ok();

    drop(user_listener);
    drop(system_listener);
    drop(clients);
    if let Some(blocked_connector) = blocked_connector {
        let _ = blocked_connector
            .result
            .recv_timeout(Duration::from_secs(1));
        blocked_connector.thread.join().unwrap();
    }
    no_fallback.join().unwrap();
    with_fallback.join().unwrap();

    let unavailable = unavailable.expect("manager probe exceeded its external deadline");
    let fallback = fallback.expect("fallback manager probe exceeded its external deadline");
    assert!(unavailable_elapsed < Duration::from_millis(600));
    assert_eq!(unavailable.status, CheckStatus::Unavailable);
    assert!(
        unavailable.evidence.contains("timed out")
            || unavailable.evidence.contains("backlog is full")
            || unavailable.evidence.contains("connection refused"),
        "unexpected full-queue evidence: {}",
        unavailable.evidence
    );
    assert_eq!(fallback.status, CheckStatus::Available);
    assert_eq!(
        fallback.target.as_deref(),
        Some(user_path.to_str().unwrap())
    );
}

#[test]
fn doctor_json_does_not_open_credentials_start_service_or_create_xdg_paths() {
    let temp = tempfile::tempdir().unwrap();
    let xdg_config = temp.path().join("xdg-config");
    let xdg_data = temp.path().join("xdg-data");
    let xdg_state = temp.path().join("xdg-state");
    let token = temp.path().join("missing-token-file");
    let output = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args([
            "doctor",
            "--json",
            "--server",
            "http://127.0.0.1:1",
            "--token-file",
        ])
        .arg(&token)
        .env("HOME", temp.path().join("home"))
        .env("XDG_CONFIG_HOME", &xdg_config)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("XDG_RUNTIME_DIR", temp.path().join("runtime"))
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["schema_version"], 1);
    assert_eq!(json["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        json["data"]["checks"].as_array().unwrap().len(),
        DOCTOR_MAX_CHECKS
    );
    assert!(output.stdout.len() < 16 * 1024);
    assert!(!token.exists());
    assert!(!xdg_config.exists());
    assert!(!xdg_data.exists());
    assert!(!xdg_state.exists());
    assert!(output.stderr.len() < 2048);

    if json["data"]["status"] == "available" {
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
    } else {
        assert_eq!(output.status.code(), Some(1));
        let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(error["schema_version"], 1);
        assert_eq!(error["error"]["code"], "operation_failed");
    }
}

#[test]
fn legacy_token_parent_is_checked_instead_of_writable_xdg_directories() {
    let temp = tempfile::tempdir().unwrap();
    let xdg_config = temp.path().join("xdg-config");
    let xdg_data = temp.path().join("xdg-data");
    let xdg_state = temp.path().join("xdg-state");
    for base in [&xdg_config, &xdg_data, &xdg_state] {
        let app_dir = base.join("bot-vm-ops");
        fs::create_dir_all(&app_dir).unwrap();
        fs::set_permissions(&app_dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let legacy_parent = temp.path().join("legacy-private");
    fs::create_dir(&legacy_parent).unwrap();
    fs::set_permissions(&legacy_parent, fs::Permissions::from_mode(0o700)).unwrap();
    let token = legacy_parent.join("token");
    fs::write(&token, "fixture-secret-must-not-be-read").unwrap();
    fs::set_permissions(&legacy_parent, fs::Permissions::from_mode(0o500)).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args(["doctor", "--json", "--token-file"])
        .arg(&token)
        .env("HOME", temp.path().join("home"))
        .env("XDG_CONFIG_HOME", &xdg_config)
        .env("XDG_DATA_HOME", &xdg_data)
        .env("XDG_STATE_HOME", &xdg_state)
        .env("XDG_RUNTIME_DIR", temp.path().join("runtime"))
        .output()
        .unwrap();
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let check = |id: &str| {
        json["data"]["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|check| check["id"] == id)
            .unwrap()
    };
    assert_eq!(check("config_dir")["status"], "unavailable");
    assert_eq!(check("data_dir")["status"], "unavailable");
    assert_eq!(check("state_dir")["status"], "unavailable");
    assert_eq!(check("data_dir")["target"], legacy_parent.to_str().unwrap());
    assert_ne!(json["data"]["status"], "available");
    assert_eq!(output.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("fixture-secret-must-not-be-read"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("fixture-secret-must-not-be-read"));
    assert!(xdg_config.join("bot-vm-ops").exists());
    assert!(xdg_data.join("bot-vm-ops").exists());
    assert!(xdg_state.join("bot-vm-ops").exists());
    fs::set_permissions(&legacy_parent, fs::Permissions::from_mode(0o700)).unwrap();
}
