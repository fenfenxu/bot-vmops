use bot_vm_ops::{
    auth,
    cli::{
        Cli,
        mcp::{self, LocalService},
    },
};
use clap::Parser;
use serde_json::{Value, json};
use std::{future::pending, time::Duration};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream, ReadHalf, WriteHalf,
    },
    net::{TcpListener, TcpStream},
    sync::mpsc,
    task::JoinHandle,
    time::timeout,
};

const WAIT: Duration = Duration::from_secs(6);

struct Peer {
    cli: Cli,
    token: String,
    incoming: mpsc::Receiver<TcpStream>,
    accept: JoinHandle<()>,
    _temp: tempfile::TempDir,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

impl Peer {
    async fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("token");
        auth::load_or_create_token(&path).unwrap();
        let token = std::fs::read_to_string(&path).unwrap().trim().to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let cli = Cli::try_parse_from([
            "bot-vm-ops",
            "--server",
            &base,
            "--token-file",
            path.to_str().unwrap(),
            "health",
        ])
        .unwrap();
        let (sender, incoming) = mpsc::channel(8);
        let accept = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                if sender.send(socket).await.is_err() {
                    return;
                }
            }
        });
        Self {
            cli,
            token,
            incoming,
            accept,
            _temp: temp,
        }
    }

    async fn connection(&mut self) -> TcpStream {
        let mut socket = timeout(WAIT, self.incoming.recv()).await.unwrap().unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            headers.push(timeout(WAIT, socket.read_u8()).await.unwrap().unwrap());
            assert!(headers.len() < 8192);
        }
        let headers = String::from_utf8(headers).unwrap().to_ascii_lowercase();
        assert!(headers.starts_with("get /api/bots http/1.1\r\n"));
        assert!(headers.contains(&format!("authorization: bearer {}\r\n", self.token)));
        socket
    }

    async fn reply(&mut self, status: u16) {
        let mut socket = self.connection().await;
        // An untrusted service error body deliberately includes a credential.
        let body = if status == 200 {
            json!({"schema_version":1,"data":{"bots":[]}})
        } else {
            json!({"schema_version":1,"error":{"code":"denied","message":self.token}})
        }
        .to_string();
        let response = format!(
            "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(response.as_bytes()).await.unwrap();
    }
}

struct Host {
    input: WriteHalf<DuplexStream>,
    output: BufReader<ReadHalf<DuplexStream>>,
    server: JoinHandle<anyhow::Result<()>>,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Host {
    fn new(cli: &Cli) -> Self {
        let (host, server) = tokio::io::duplex(128 * 1024);
        let (input, output) = tokio::io::split(server);
        let service = LocalService::new(cli);
        let server = tokio::spawn(mcp::run(input, output, service, pending()));
        let (output, input) = tokio::io::split(host);
        Self {
            input,
            output: BufReader::new(output),
            server,
        }
    }

    async fn send(&mut self, message: Value) {
        let mut bytes = serde_json::to_vec(&message).unwrap();
        bytes.push(b'\n');
        timeout(WAIT, self.input.write_all(&bytes))
            .await
            .unwrap()
            .unwrap();
    }

    async fn receive(&mut self) -> Value {
        let mut text = String::new();
        let count = timeout(WAIT, self.output.read_line(&mut text))
            .await
            .unwrap()
            .unwrap();
        assert!(count > 0, "MCP stdout closed without response");
        serde_json::from_str(&text).unwrap()
    }

    async fn eof(&mut self, success: bool) {
        self.input.shutdown().await.unwrap();
        let result = timeout(WAIT, &mut self.server).await.unwrap().unwrap();
        assert_eq!(result.is_ok(), success, "{result:?}");
        let mut rest = String::new();
        timeout(WAIT, self.output.read_to_string(&mut rest))
            .await
            .unwrap()
            .unwrap();
        assert!(
            rest.is_empty(),
            "unexpected responses after cancellation/EOF: {rest}"
        );
    }
}

fn modern(id: Value, method: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":{"_meta":{
        "io.modelcontextprotocol/protocolVersion":mcp::PROTOCOL_VERSION,
        "io.modelcontextprotocol/clientCapabilities":{}
    }}})
}

fn initialize(id: i64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"initialize","params":{
        "protocolVersion":mcp::LEGACY_VERSION,"capabilities":{},"clientInfo":{"name":"fixture","version":"1"}
    }})
}

#[tokio::test]
async fn initialization_protocol_errors_and_notifications_have_deterministic_results() {
    let mut peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    host.send(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await;
    assert_eq!(host.receive().await["error"]["code"], -32602);
    host.send(json!({"jsonrpc":"2.0","id":"pre-init-ping","method":"ping"}))
        .await;
    peer.reply(200).await;
    assert_eq!(host.receive().await["result"], json!({}));
    host.send(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{}}))
        .await;
    assert_eq!(host.receive().await["error"]["code"], -32602);
    let mut request = initialize(3);
    request["params"]["protocolVersion"] = json!("unsupported-version");
    host.send(request).await;
    peer.reply(200).await;
    let response = host.receive().await;
    assert_eq!(response["result"]["protocolVersion"], mcp::LEGACY_VERSION);
    assert_eq!(response["result"]["capabilities"], json!({}));
    host.send(json!({"jsonrpc":"2.0","id":4,"method":"tools/list"}))
        .await;
    assert_eq!(host.receive().await["error"]["code"], -32602);
    host.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await;
    host.send(json!({"jsonrpc":"2.0","id":"ping","method":"ping"}))
        .await;
    peer.reply(200).await;
    assert_eq!(
        host.receive().await,
        json!({"jsonrpc":"2.0","id":"ping","result":{}})
    );
    host.send(initialize(5)).await;
    assert_eq!(host.receive().await["error"]["code"], -32600);
    host.send(json!({"jsonrpc":"2.0","id":6,"method":"tools/call"}))
        .await;
    assert_eq!(host.receive().await["error"]["code"], -32601);
    host.input.write_all(b"broken JSON\n[]\n").await.unwrap();
    assert_eq!(host.receive().await["error"]["code"], -32700);
    assert_eq!(host.receive().await["error"]["code"], -32600);
    host.eof(true).await;
}

#[tokio::test]
async fn modern_discovery_validates_each_request_and_never_trusts_previous_metadata() {
    let mut peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    host.send(modern(json!(1), "server/discover")).await;
    peer.reply(200).await;
    let response = host.receive().await;
    assert_eq!(
        response["result"]["supportedVersions"],
        json!([mcp::PROTOCOL_VERSION, mcp::LEGACY_VERSION])
    );
    assert_eq!(response["result"]["resultType"], "complete");
    let mut request = modern(json!(2), "server/discover");
    request["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("1900-01-01");
    host.send(request).await;
    assert_eq!(host.receive().await["error"]["code"], -32022);
    host.send(json!({"jsonrpc":"2.0","id":3,"method":"server/discover"}))
        .await;
    assert_eq!(host.receive().await["error"]["code"], -32602);
    let mut request = modern(json!(4), "server/discover");
    request["params"]["_meta"]
        .as_object_mut()
        .unwrap()
        .remove("io.modelcontextprotocol/clientCapabilities");
    host.send(request).await;
    assert_eq!(host.receive().await["error"]["code"], -32602);
    host.eof(true).await;
}

#[tokio::test]
async fn authentication_errors_permissions_and_missing_credentials_never_echo_secrets() {
    let mut peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    for (id, status, code) in [(1, 401, mcp::UNAUTHORIZED), (2, 403, mcp::FORBIDDEN)] {
        host.send(initialize(id)).await;
        peer.reply(status).await;
        let response = host.receive().await;
        assert_eq!(response["error"]["code"], code);
        assert!(!response.to_string().contains(&peer.token));
    }
    host.eof(true).await;
    std::fs::remove_file(peer.cli.token_file.as_ref().unwrap()).unwrap();
    let mut host = Host::new(&peer.cli);
    host.send(initialize(3)).await;
    assert_eq!(host.receive().await["error"]["code"], mcp::UNAUTHORIZED);
    host.eof(true).await;
    assert!(!peer.cli.token_file.as_ref().unwrap().exists());
    for remote in [
        "http://example.com",
        "http://0.0.0.0:9876",
        "http://127.0.0.1:9876/?secret=value",
    ] {
        peer.cli.server = remote.into();
        let mut host = Host::new(&peer.cli);
        host.send(initialize(4)).await;
        assert_eq!(host.receive().await["error"]["code"], mcp::UNAUTHORIZED);
        host.eof(true).await;
    }
    assert!(peer.incoming.try_recv().is_err());
}

async fn closed(socket: &mut TcpStream) {
    let mut byte = [0];
    assert_eq!(
        timeout(WAIT, socket.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn concurrency_cancellation_and_eof_release_inflight_http_connections() {
    let mut peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    let mut sockets = Vec::new();
    for id in 0..mcp::MAX_IN_FLIGHT {
        host.send(modern(json!(id), "server/discover")).await;
        sockets.push(peer.connection().await);
    }
    host.send(modern(json!(99), "server/discover")).await;
    assert_eq!(host.receive().await["error"]["code"], mcp::BUSY);
    host.send(modern(json!(0), "server/discover")).await;
    assert_eq!(host.receive().await["error"]["code"], -32600);
    host.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":0,"reason":peer.token}})).await;
    closed(&mut sockets[0]).await;
    host.send(modern(json!(100), "server/discover")).await;
    let mut replacement = peer.connection().await;
    host.eof(true).await;
    for socket in &mut sockets {
        closed(socket).await;
    }
    closed(&mut replacement).await;
}

#[tokio::test]
async fn initialization_cannot_be_cancelled_and_request_timeout_releases_connection() {
    let mut peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    host.send(initialize(1)).await;
    let mut socket = peer.connection().await;
    host.send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}))
        .await;
    let response = host.receive().await;
    assert_eq!(response["error"]["code"], mcp::TIMED_OUT);
    closed(&mut socket).await;
    // A failed initialization can be retried.
    host.send(initialize(2)).await;
    peer.reply(200).await;
    assert_eq!(host.receive().await["id"], 2);
    host.eof(true).await;
}

#[tokio::test]
async fn oversized_input_and_partial_frame_deadline_close_the_transport() {
    let peer = Peer::new().await;
    let mut host = Host::new(&peer.cli);
    // Exactly the byte limit is accepted for parsing.
    let mut line = vec![b' '; mcp::MAX_MESSAGE_BYTES];
    line[0] = b'0';
    line.push(b'\n');
    host.input.write_all(&line).await.unwrap();
    assert_eq!(host.receive().await["error"]["code"], -32600);
    host.input
        .write_all(&vec![b'x'; mcp::MAX_MESSAGE_BYTES + 1])
        .await
        .unwrap();
    assert_eq!(
        host.receive().await["error"]["code"],
        mcp::MESSAGE_TOO_LARGE
    );
    host.eof(false).await;
    let mut host = Host::new(&peer.cli);
    host.input.write_all(b"{").await.unwrap();
    assert_eq!(
        host.receive().await["error"]["code"],
        mcp::MESSAGE_TOO_LARGE
    );
    host.eof(false).await;
    let mut host = Host::new(&peer.cli);
    host.input.write_all(b"{").await.unwrap();
    host.input.shutdown().await.unwrap();
    assert_eq!(host.receive().await["error"]["code"], -32700);
    host.eof(false).await;
}

#[tokio::test]
async fn output_backpressure_and_explicit_shutdown_are_bounded() {
    let peer = Peer::new().await;
    let (host, server) = tokio::io::duplex(1);
    let (input, output) = tokio::io::split(server);
    let service = LocalService::new(&peer.cli);
    let server = tokio::spawn(mcp::run(input, output, service, pending()));
    let (_, mut writer) = tokio::io::split(host);
    writer.write_all(b"[]\n").await.unwrap();
    assert!(timeout(WAIT, server).await.unwrap().unwrap().is_err());

    let (host, server) = tokio::io::duplex(1024);
    let (input, output) = tokio::io::split(server);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let service = LocalService::new(&peer.cli);
    let server = tokio::spawn(mcp::run(input, output, service, async {
        let _ = stopped.await;
    }));
    stop.send(()).unwrap();
    assert!(timeout(WAIT, server).await.unwrap().unwrap().is_ok());
    drop(host);
}

#[tokio::test]
async fn redirect_does_not_forward_credentials_and_input_eof_cancels_pending_work() {
    let mut peer = Peer::new().await;
    let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut host = Host::new(&peer.cli);
    host.send(modern(json!(1), "server/discover")).await;
    let mut socket = peer.connection().await;
    socket.write_all(format!(
        "HTTP/1.1 302 Found\r\nLocation: http://{}/api/bots\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        destination.local_addr().unwrap()
    ).as_bytes()).await.unwrap();
    assert_eq!(
        host.receive().await["error"]["code"],
        mcp::SERVICE_UNAVAILABLE
    );
    assert!(
        timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
    host.send(modern(json!(2), "server/discover")).await;
    let mut socket = peer.connection().await;
    host.eof(true).await;
    closed(&mut socket).await;
}

#[tokio::test]
async fn real_temporary_service_and_mcp_use_the_same_credential_gate() {
    let temp = tempfile::tempdir().unwrap();
    let token_path = temp.path().join("token");
    let wrong_path = temp.path().join("wrong-token");
    auth::load_or_create_token(&wrong_path).unwrap();
    let mut service = tokio::process::Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
        .args(["serve", "--bind", "127.0.0.1:0", "--token-file"])
        .arg(&token_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut stderr = BufReader::new(service.stderr.take().unwrap()).lines();
    let base = timeout(WAIT, async {
        loop {
            let line = stderr
                .next_line()
                .await
                .unwrap()
                .expect("service exited before listening");
            if let Some(base) = line.strip_prefix("listening on ") {
                break base.to_owned();
            }
        }
    })
    .await
    .unwrap();
    let mut cli = Cli::try_parse_from([
        "bot-vm-ops",
        "--server",
        &base,
        "--token-file",
        wrong_path.to_str().unwrap(),
        "health",
    ])
    .unwrap();
    let mut denied = Host::new(&cli);
    denied.send(initialize(1)).await;
    assert_eq!(denied.receive().await["error"]["code"], mcp::UNAUTHORIZED);
    denied.eof(true).await;
    cli.token_file = Some(token_path);
    let mut allowed = Host::new(&cli);
    allowed.send(initialize(2)).await;
    assert_eq!(
        allowed.receive().await["result"]["protocolVersion"],
        mcp::LEGACY_VERSION
    );
    allowed.eof(true).await;
    // Stop only the temporary daemon belonging to this fixture.
    service.kill().await.unwrap();
    timeout(WAIT, service.wait()).await.unwrap().unwrap();
}
