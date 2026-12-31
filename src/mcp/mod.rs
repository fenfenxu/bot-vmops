//! Local stdio binding for MCP 2026-07-28, with 2025-11-25 initialization.
//! This module owns no collector, database, listener, or background task.
//! Authentication and future tool operations use the existing CLI API client.

use super::{ApiClient, Cli, ClientError};
use anyhow::{Result, anyhow};
use futures_util::{FutureExt, StreamExt, future::BoxFuture, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{collections::HashMap, future::Future, sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::time::{Instant, timeout, timeout_at};

#[cfg(unix)]
mod stdio;

pub const PROTOCOL_VERSION: &str = "2026-07-28";
pub const LEGACY_VERSION: &str = "2025-11-25";
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
pub const MAX_IN_FLIGHT: usize = 4;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
pub const FRAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Fixed application error codes outside the JSON-RPC/MCP reserved range.
pub const MESSAGE_TOO_LARGE: i64 = 1001;
pub const BUSY: i64 = 1002;
pub const UNAUTHORIZED: i64 = 1003;
pub const SERVICE_UNAVAILABLE: i64 = 1004;
pub const FORBIDDEN: i64 = 1005;
pub const TIMED_OUT: i64 = 1006;

/// The credential file is resolved exactly as for CLI commands. Neither a
/// configuration error nor a remote error body is copied to protocol output.
pub struct LocalService(Option<Arc<ApiClient>>);

impl LocalService {
    pub fn new(cli: &Cli) -> Self {
        Self(ApiClient::new(cli, true).ok().map(Arc::new))
    }

    async fn authenticate(&self) -> std::result::Result<(), (i64, &'static str)> {
        let client = self.0.as_ref().ok_or((
            UNAUTHORIZED,
            "Local service configuration or credentials unavailable",
        ))?;
        // Unlike /api/health, this endpoint requires the shared service token
        // and is available even before the first collector sample arrives.
        client
            .get::<Value>("/api/bots", &[])
            .await
            .map(|_| ())
            .map_err(|error| match error.downcast_ref::<ClientError>() {
                Some(error) if error.status == 401 => {
                    (UNAUTHORIZED, "Service authentication failed")
                }
                Some(error) if error.status == 403 => (FORBIDDEN, "Service permission denied"),
                _ => (SERVICE_UNAVAILABLE, "Local service unavailable"),
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Id {
    Text(String),
    Number(serde_json::Number),
}

impl Id {
    fn parse(value: &Value) -> Option<Self> {
        match value {
            Value::String(text) if text.len() <= 128 => Some(Self::Text(text.clone())),
            Value::Number(number) if number.is_i64() || number.is_u64() => {
                Some(Self::Number(number.clone()))
            }
            _ => None,
        }
    }

    fn value(&self) -> Value {
        match self {
            Self::Text(text) => json!(text),
            Self::Number(number) => json!(number),
        }
    }
}

fn error(id: Value, code: i64, message: &str) -> Value {
    let mut response = json!({"jsonrpc":"2.0", "error":{"code":code, "message":message}});
    if !id.is_null() {
        response["id"] = id;
    }
    response
}

fn identity() -> Value {
    json!({"name":"bot-vm-ops", "version":env!("CARGO_PKG_VERSION")})
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    New,
    Initializing,
    AwaitingInitialized,
    Ready,
}

struct Completed {
    id: Id,
    initialize: bool,
    response: Option<Value>,
}

#[derive(Default)]
struct Frame {
    bytes: Vec<u8>,
    deadline: Option<Instant>,
}

impl Frame {
    // Partial input and its deadline survive cancellation by select!.
    async fn read<R: AsyncRead + Unpin>(&mut self, input: &mut BufReader<R>) -> Result<bool> {
        loop {
            let available = match self.deadline {
                Some(deadline) => timeout_at(deadline, input.fill_buf()).await??,
                None => input.fill_buf().await?,
            };
            if available.is_empty() {
                return Ok(false);
            }
            self.deadline.get_or_insert(Instant::now() + FRAME_TIMEOUT);
            let newline = available.iter().position(|byte| *byte == b'\n');
            let length = newline.unwrap_or(available.len());
            if self.bytes.len() + length > MAX_MESSAGE_BYTES {
                return Err(anyhow!("message limit"));
            }
            self.bytes.extend_from_slice(&available[..length]);
            input.consume(length + usize::from(newline.is_some()));
            if newline.is_some() {
                self.deadline = None;
                return Ok(true);
            }
        }
    }
}

async fn send<W: AsyncWrite + Unpin>(output: &mut W, response: &Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(response)?;
    anyhow::ensure!(
        bytes.len() <= MAX_MESSAGE_BYTES,
        "MCP response exceeds limit"
    );
    bytes.push(b'\n');
    timeout(WRITE_TIMEOUT, async {
        output.write_all(&bytes).await?;
        output.flush().await
    })
    .await??;
    Ok(())
}

/// Serve one stdio session over cancellable asynchronous streams. EOF and
/// shutdown drop all in-flight futures and their HTTP connections. No task is
/// spawned, and no response queue can grow behind a slow stdout reader.
pub async fn run<R, W, S>(input: R, mut output: W, service: LocalService, shutdown: S) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    S: Future<Output = ()>,
{
    let service = Arc::new(service);
    let mut input = BufReader::with_capacity(4096, input);
    let mut frame = Frame::default();
    let mut phase = Phase::New;
    let mut active = HashMap::<Id, (futures_util::future::AbortHandle, bool)>::new();
    let mut pending = FuturesUnordered::<BoxFuture<'static, Completed>>::new();
    tokio::pin!(shutdown);
    loop {
        tokio::select! {
            _ = &mut shutdown => return Ok(()),
            completed = pending.next(), if !pending.is_empty() => {
                let Some(completed) = completed else { continue };
                active.remove(&completed.id);
                if completed.initialize {
                    phase = if completed.response.as_ref().is_some_and(|reply| reply.get("result").is_some()) {
                        Phase::AwaitingInitialized
                    } else { Phase::New };
                }
                if let Some(response) = completed.response { send(&mut output, &response).await?; }
            },
            read = frame.read(&mut input) => {
                match read {
                    Ok(false) => {
                        if !frame.bytes.is_empty() {
                            send(&mut output, &error(Value::Null, -32700, "Incomplete message at EOF")).await?;
                            return Err(anyhow!("MCP incomplete input"));
                        }
                        return Ok(());
                    },
                    Err(_) => {
                        send(&mut output, &error(Value::Null, MESSAGE_TOO_LARGE, "Message exceeds size or framing deadline")).await?;
                        return Err(anyhow!("MCP input limit exceeded"));
                    }
                    Ok(true) => {}
                }
                let parsed = serde_json::from_slice::<Value>(&frame.bytes);
                frame.bytes.clear();
                let message = match parsed {
                    Ok(message) => message,
                    Err(_) => {
                        send(&mut output, &error(Value::Null, -32700, "Parse error")).await?;
                        continue;
                    }
                };
                let method = message.get("method").and_then(Value::as_str);
                if !message.is_object() || message["jsonrpc"] != "2.0" || method.is_none()
                    || message.get("result").is_some() || message.get("error").is_some() {
                    send(&mut output, &error(Value::Null, -32600, "Invalid request")).await?;
                    continue;
                }
                let method = method.unwrap_or_default();
                if message.get("id").is_none() {
                    match method {
                        "notifications/initialized" if phase == Phase::AwaitingInitialized => phase = Phase::Ready,
                        "notifications/cancelled" => {
                            if let Some(id) = Id::parse(&message["params"]["requestId"])
                                && let Some((handle, initialize)) = active.get(&id)
                                && !initialize {
                                handle.abort();
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                let Some(id) = Id::parse(&message["id"]) else {
                    send(&mut output, &error(Value::Null, -32600, "Invalid request ID")).await?;
                    continue;
                };
                if message.get("params").is_some_and(|params| !params.is_object()) {
                    send(&mut output, &error(id.value(), -32602, "Invalid params")).await?;
                    continue;
                }
                let initialize = method == "initialize";
                let modern = message["params"]["_meta"].get("io.modelcontextprotocol/protocolVersion").is_some();
                let params = &message["params"];
                let reply_error = if initialize {
                    if phase != Phase::New { Some((-32600, "Already initialized or initializing")) }
                    else if !params["protocolVersion"].is_string() || !params["capabilities"].is_object()
                        || !params["clientInfo"]["name"].is_string() || !params["clientInfo"]["version"].is_string() {
                        Some((-32602, "Invalid initialization params"))
                    } else { None }
                } else if modern {
                    if !params["_meta"]["io.modelcontextprotocol/protocolVersion"].is_string() {
                        send(&mut output, &error(id.value(), -32602, "Invalid protocol version")).await?;
                        continue;
                    }
                    if params["_meta"]["io.modelcontextprotocol/protocolVersion"] != PROTOCOL_VERSION {
                        let mut response = error(id.value(), -32022, "Unsupported protocol version");
                        response["error"]["data"] = json!({"supported":[PROTOCOL_VERSION],"requested":params["_meta"]["io.modelcontextprotocol/protocolVersion"]});
                        send(&mut output, &response).await?;
                        continue;
                    }
                    if !params["_meta"]["io.modelcontextprotocol/clientCapabilities"].is_object() {
                        Some((-32602, "Missing client capabilities"))
                    } else { None }
                } else if phase != Phase::Ready && method != "ping" {
                    Some((-32602, "Initialize or supply per-request protocol metadata"))
                } else { None };
                if let Some((code, reason)) = reply_error {
                    send(&mut output, &error(id.value(), code, reason)).await?;
                    continue;
                }
                if active.contains_key(&id) {
                    send(&mut output, &error(id.value(), -32600, "Duplicate active request ID")).await?;
                    continue;
                }
                if pending.len() >= MAX_IN_FLIGHT {
                    send(&mut output, &error(id.value(), BUSY, "Too many in-flight requests")).await?;
                    continue;
                }
                let result = match method {
                    "initialize" => json!({"protocolVersion":LEGACY_VERSION, "capabilities":{}, "serverInfo":identity()}),
                    "server/discover" if modern => json!({"resultType":"complete", "supportedVersions":[PROTOCOL_VERSION,LEGACY_VERSION], "capabilities":{}}),
                    "ping" if !modern => json!({}),
                    _ => {
                        send(&mut output, &error(id.value(), -32601, "Method not found")).await?;
                        continue;
                    }
                };
                if initialize { phase = Phase::Initializing; }
                let service = service.clone();
                let (abort, registration) = futures_util::future::AbortHandle::new_pair();
                // Keep initialization IDs for duplicate detection, but handle
                // its non-cancellable lifecycle in the notification branch.
                active.insert(id.clone(), (abort, initialize));
                let request_id = id.clone();
                pending.push(async move {
                    let operation = async move {
                        match timeout(REQUEST_TIMEOUT, service.authenticate()).await {
                            Ok(Ok(())) => {
                                let mut result = result;
                                if modern { result["_meta"] = json!({"io.modelcontextprotocol/serverInfo":identity()}); }
                                json!({"jsonrpc":"2.0", "id":request_id.value(), "result":result})
                            }
                            Ok(Err((code, reason))) => error(request_id.value(), code, reason),
                            Err(_) => error(request_id.value(), TIMED_OUT, "Request timed out"),
                        }
                    };
                    let response = futures_util::future::Abortable::new(operation, registration).await.ok();
                    Completed { id, initialize, response }
                }.boxed());
            }
        }
    }
}

/// Use OS readiness for pipes, rather than Tokio's blocking stdin worker,
/// whose pending read would keep the runtime alive after cancellation.
#[cfg(unix)]
pub async fn run_stdio(cli: &Cli) -> Result<()> {
    let (input, output) = stdio::pipes()?;
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    run(input, output, LocalService::new(cli), async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = terminate.recv() => {},
        }
    })
    .await
}
