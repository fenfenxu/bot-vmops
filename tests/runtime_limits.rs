use bot_vm_ops::{
    cli::{Cli, Command},
    config::{
        DEFAULT_MAX_STREAM_CONNECTIONS, MAX_MAX_STREAM_CONNECTIONS, MIN_MAX_STREAM_CONNECTIONS,
        StreamLimitConfig,
    },
};
use clap::Parser;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpStream},
    process::{Child, Command as ProcessCommand, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn stream_limit_default_and_cli_boundaries_are_explicit() {
    assert_eq!(DEFAULT_MAX_STREAM_CONNECTIONS, 32);
    assert_eq!(StreamLimitConfig::default().max_connections(), 32);
    let parsed_default = Cli::try_parse_from(["bot-vm-ops", "serve"]).unwrap();
    let Command::Serve(default_args) = parsed_default.command else {
        panic!("expected serve command");
    };
    assert_eq!(
        default_args.max_stream_connections,
        DEFAULT_MAX_STREAM_CONNECTIONS
    );

    let minimum = MIN_MAX_STREAM_CONNECTIONS as u16;
    let maximum = MAX_MAX_STREAM_CONNECTIONS as u16;
    for value in [minimum, maximum] {
        let config = StreamLimitConfig::new(value).unwrap();
        assert_eq!(config.max_connections(), usize::from(value));
        let parsed = Cli::try_parse_from([
            "bot-vm-ops",
            "serve",
            "--max-stream-connections",
            &value.to_string(),
        ])
        .unwrap();
        let Command::Serve(args) = parsed.command else {
            panic!("expected serve command");
        };
        assert_eq!(args.max_stream_connections, value);
    }
    assert!(StreamLimitConfig::new(0).is_err());
    assert!(StreamLimitConfig::new(maximum + 1).is_err());
    for value in ["0", "257", "-1"] {
        assert!(
            Cli::try_parse_from(["bot-vm-ops", "serve", "--max-stream-connections", value])
                .is_err(),
            "accepted stream connection limit {value}"
        );
    }
}

#[test]
fn invalid_limits_fail_before_bind_or_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let isolated = IsolatedEnv::new(temp.path());
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = occupied.local_addr().unwrap().to_string();

    for value in ["0", "257"] {
        let token = temp.path().join(format!("token-{value}"));
        let output = ProcessCommand::new(binary())
            .envs(isolated.vars())
            .args([
                "serve",
                "--bind",
                &address,
                "--max-stream-connections",
                value,
            ])
            .arg("--token-file")
            .arg(&token)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("max-stream-connections"), "{stderr}");
        assert!(stderr.contains("1..=256"), "{stderr}");
        assert!(!token.exists());
    }
    drop(occupied);
}

#[test]
fn authenticated_stream_cap_rejects_immediately_and_reuses_disconnected_slot() {
    let mut service = RunningService::start(Some(1));
    // Wait for the collector to produce its first snapshot; otherwise the
    // WebSocket stream closes immediately after upgrade and releases the permit.
    service.wait_ready();

    let (unauthenticated, status, body) = websocket_request(service.address, None);
    assert!(status.starts_with("HTTP/1.1 401"), "{status}");
    let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(error["error"]["code"], "unauthorized");
    drop(unauthenticated);

    let (mut first, status, _) = websocket_request(service.address, Some(&service.token));
    assert!(status.starts_with("HTTP/1.1 101"), "{status}");
    // Read the initial WebSocket frame to keep the connection alive.
    // The server sends a snapshot immediately after upgrade; if we don't read,
    // the send buffer fills and the connection drops, releasing the permit.
    let mut frame_header = [0u8; 2];
    first.read_exact(&mut frame_header).unwrap();
    let payload_len = match frame_header[1] & 0x7f {
        126 => {
            let mut ext = [0u8; 2];
            first.read_exact(&mut ext).unwrap();
            u16::from_be_bytes(ext) as usize
        }
        127 => {
            let mut ext = [0u8; 8];
            first.read_exact(&mut ext).unwrap();
            u64::from_be_bytes(ext) as usize
        }
        len => len as usize,
    };
    let mut payload = vec![0u8; payload_len];
    first.read_exact(&mut payload).unwrap();

    // The server-side permit is acquired asynchronously after the upgrade
    // completes. Poll until a second connection is rejected, proving the
    // first connection holds the permit. If a probe connects successfully,
    // read its initial frame and close it to avoid leaking the permit.
    let permit_deadline = Instant::now() + Duration::from_secs(5);
    let rejected_at = loop {
        let probe_at = Instant::now();
        let (mut probe, status, body) = websocket_request(service.address, Some(&service.token));
        if status.starts_with("HTTP/1.1 503") {
            let error: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(error["error"]["code"], "stream_limit");
            assert_eq!(
                error["error"]["message"],
                "maximum 1 active WebSocket connection"
            );
            drop(probe);
            break probe_at;
        }
        // Probe got 101: the first connection has not acquired its permit
        // yet. Drain the probe's initial frame and close it, then retry.
        if status.starts_with("HTTP/1.1 101") {
            let mut frame_header = [0u8; 2];
            if probe.read_exact(&mut frame_header).is_ok() {
                let payload_len = match frame_header[1] & 0x7f {
                    126 => {
                        let mut ext = [0u8; 2];
                        if probe.read_exact(&mut ext).is_err() {
                            continue;
                        }
                        u16::from_be_bytes(ext) as usize
                    }
                    127 => {
                        let mut ext = [0u8; 8];
                        if probe.read_exact(&mut ext).is_err() {
                            continue;
                        }
                        u64::from_be_bytes(ext) as usize
                    }
                    len => len as usize,
                };
                let mut payload = vec![0u8; payload_len];
                let _ = probe.read_exact(&mut payload);
            }
        }
        drop(probe);
        assert!(
            Instant::now() < permit_deadline,
            "first connection did not hold the stream permit before deadline"
        );
        thread::sleep(Duration::from_millis(50));
    };

    assert!(
        rejected_at.elapsed() < Duration::from_secs(1),
        "over-limit WebSocket request waited instead of being rejected promptly"
    );

    drop(first);
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let (reused, status, body) = websocket_request(service.address, Some(&service.token));
        if status.starts_with("HTTP/1.1 101") {
            drop(reused);
            break;
        }
        assert!(
            Instant::now() < deadline,
            "stream slot was not returned after disconnect: {status} {}",
            String::from_utf8_lossy(&body)
        );
        thread::sleep(Duration::from_millis(20));
    }

    service.stop();
}

#[test]
fn sigterm_releases_an_open_stream_and_exits_within_the_shutdown_bound() {
    let mut service = RunningService::start(Some(1));
    let (mut stream, status, _) = websocket_request(service.address, Some(&service.token));
    assert!(status.starts_with("HTTP/1.1 101"), "{status}");

    service.stop();

    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut buffer = [0; 1024];
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                panic!("WebSocket remained open after the service exited")
            }
            Err(error) => panic!("could not observe WebSocket closure: {error}"),
        }
    }
}

fn websocket_request(address: SocketAddr, token: Option<&str>) -> (TcpStream, String, Vec<u8>) {
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let mut request = format!(
        "GET /api/stream HTTP/1.1\r\nHost: {address}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
    );
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();

    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let status = line.trim_end().to_owned();
    let mut content_length = 0usize;
    loop {
        line.clear();
        reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            content_length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; content_length];
    reader.read_exact(&mut body).unwrap();
    (stream, status, body)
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

    fn vars(&self) -> HashMap<&'static str, &std::ffi::OsStr> {
        HashMap::from([
            ("HOME", self.home.as_os_str()),
            ("XDG_CONFIG_HOME", self.config_home.as_os_str()),
            ("XDG_DATA_HOME", self.data_home.as_os_str()),
            ("XDG_STATE_HOME", self.state_home.as_os_str()),
            ("XDG_CACHE_HOME", self.cache_home.as_os_str()),
            ("XDG_RUNTIME_DIR", self.runtime_dir.as_os_str()),
        ])
    }
}

struct RunningService {
    child: Child,
    address: SocketAddr,
    token: String,
    stderr_reader: Option<thread::JoinHandle<()>>,
    _temp: tempfile::TempDir,
}

impl RunningService {
    fn start(max_stream_connections: Option<u16>) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let isolated = IsolatedEnv::new(temp.path());
        let token_path = temp.path().join("credentials/token");
        let mut command = ProcessCommand::new(binary());
        command
            .envs(isolated.vars())
            .args(["serve", "--bind", "127.0.0.1:0", "--token-file"])
            .arg(&token_path)
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if let Some(max_stream_connections) = max_stream_connections {
            command.args([
                "--max-stream-connections",
                &max_stream_connections.to_string(),
            ]);
        }
        let mut child = command.spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::channel();
        let stderr_reader = thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut diagnostics = Vec::new();
        let address = loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stderr_reader.join();
                panic!(
                    "temporary service did not start: {}",
                    diagnostics.join(" | ")
                );
            }
            match receiver.recv_timeout(remaining) {
                Ok(line) => {
                    if let Some(address) = line.strip_prefix("listening on http://") {
                        break address.parse().unwrap();
                    }
                    diagnostics.push(line);
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stderr_reader.join();
                    panic!(
                        "temporary service did not start: {error}; {}",
                        diagnostics.join(" | ")
                    );
                }
            }
        };
        let token = std::fs::read_to_string(&token_path)
            .expect("temporary service did not create its token")
            .trim()
            .to_owned();
        Self {
            child,
            address,
            token,
            stderr_reader: Some(stderr_reader),
            _temp: temp,
        }
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let mut request =
                TcpStream::connect_timeout(&self.address, Duration::from_secs(2)).unwrap();
            request
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            request
                .write_all(
                    format!(
                        "GET /api/health HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\n\r\n",
                        self.address, self.token
                    )
                    .as_bytes(),
                )
                .unwrap();
            let mut reader = BufReader::new(request);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if line.trim_end().starts_with("HTTP/1.1 200") {
                return;
            }
            assert!(Instant::now() < deadline, "service did not become ready");
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn stop(&mut self) {
        let pid = self.child.id();
        #[cfg(unix)]
        assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
        #[cfg(not(unix))]
        self.child.kill().unwrap();

        let deadline = Instant::now() + Duration::from_secs(8);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < deadline,
                "service did not stop after SIGTERM"
            );
            thread::sleep(Duration::from_millis(20));
        };
        assert!(status.success(), "service exited with {status}");
        if let Some(stderr_reader) = self.stderr_reader.take() {
            stderr_reader.join().unwrap();
        }
    }
}

impl Drop for RunningService {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(stderr_reader) = self.stderr_reader.take() {
            let _ = stderr_reader.join();
        }
    }
}
