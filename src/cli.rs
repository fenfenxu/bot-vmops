use crate::{
    auth,
    config::{
        CollectorConfig, DEFAULT_MAX_STREAM_CONNECTIONS, DEFAULT_TOKIO_WORKER_THREADS,
        MAX_MAX_STREAM_CONNECTIONS, MAX_TOKIO_WORKER_THREADS, MIN_MAX_STREAM_CONNECTIONS,
        MIN_TOKIO_WORKER_THREADS, resolve_token_file,
    },
    model::{ErrorResponse, Response},
    service::ProcessSort,
};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{net::SocketAddr, path::PathBuf, time::Duration};

#[path = "mcp/mod.rs"]
pub mod mcp;

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
// A 1 MiB log tail can expand sixfold in JSON, plus metadata for up to 1000 lines.
const MAX_BOT_LOG_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Parser)]
#[command(
    version,
    about = "Single-host system monitoring for Bot/Agent environments"
)]
pub struct Cli {
    #[arg(long, global = true, default_value = "http://127.0.0.1:9876")]
    pub server: String,
    /// Configuration directory (defaults to $XDG_CONFIG_HOME/bot-vm-ops).
    #[arg(long, global = true)]
    pub config_dir: Option<PathBuf>,
    /// Legacy credential file path; overrides --config-dir and keeps its old location semantics.
    #[arg(long, global = true)]
    pub token_file: Option<PathBuf>,
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the sole sampling service (loopback only).
    Serve(ServeArgs),
    /// Manage a background service instance launched by this CLI.
    #[command(subcommand)]
    Server(ServerCommand),
    /// Inspect local runtime capabilities without starting the service.
    Doctor,
    /// Disabled: local MCP stdio entry is not offered; use the JSON CLI instead.
    Mcp,
    /// Check service readiness without credentials.
    Health,
    /// Update this global npm installation (or use the standalone installer).
    Update {
        /// Check for an update without installing it.
        #[arg(long)]
        check: bool,
        /// Install an exact stable version instead of latest.
        #[arg(long)]
        version: Option<String>,
    },
    #[command(subcommand)]
    System(SystemCommand),
    #[command(subcommand)]
    Processes(ProcessCommand),
    /// Query registered Bots through the running service.
    #[command(subcommand)]
    Bots(BotCommand),
    #[command(subcommand)]
    Files(FileCommand),
    #[command(subcommand)]
    History(HistoryCommand),
    #[command(subcommand)]
    Audit(AuditCommand),
    /// Manage authorized folder roots (local CLI only; no HTTP mutation).
    #[command(subcommand)]
    Roots(RootsCommand),
}

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// Start the service in the background using serve options.
    // Boxed: two optional discovery paths pushed ServeArgs past the enum
    // variant size clippy accepts; CLI parsing cost is unchanged.
    Start(Box<ServeArgs>),
    /// Stop the managed service after checking its process identity.
    Stop,
    /// Restart the managed service with its saved serve options.
    Restart,
    /// Show the managed process and readiness status.
    Status,
    /// Print recent service output.
    #[command(alias = "logs")]
    Log {
        /// Number of recent lines to print (1–1000).
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(1..=1000))]
        lines: u16,
        /// Continue printing lines as the service writes them.
        #[arg(long)]
        follow: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum FileCommand {
    List {
        #[arg(default_value = "")]
        path: String,
    },
    Read {
        path: String,
    },
    Mkdir {
        path: String,
    },
    Move {
        path: String,
        destination: String,
        #[arg(long)]
        confirm: bool,
    },
    Delete {
        path: String,
        #[arg(long)]
        confirm: bool,
    },
    Upload {
        source: PathBuf,
        path: String,
    },
    Download {
        path: String,
        output: PathBuf,
    },
    Write {
        path: String,
        source: PathBuf,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq, clap::Args)]
pub struct ServeArgs {
    #[arg(long, default_value = "127.0.0.1:9876")]
    pub bind: SocketAddr,
    /// Exact public browser origin when using an SSH tunnel or reverse proxy.
    #[arg(long)]
    pub web_origin: Option<String>,
    /// Origin used in review-pack share links. Overrides --web-origin.
    #[arg(long)]
    #[serde(default)]
    pub public_base: Option<String>,
    /// Peer addresses allowed to supply CF-Connecting-IP. Repeatable; commas ok.
    #[arg(long = "trusted-proxy")]
    #[serde(default)]
    pub trusted_proxy: Vec<String>,
    /// Directory capability exposed by the file manager; disabled when omitted.
    #[arg(long)]
    pub file_root: Option<PathBuf>,
    /// Persistent data directory (defaults to $XDG_DATA_HOME/bot-vm-ops).
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// Directory for local logs and file-operation audit (XDG state by default; --token-file keeps its legacy sibling location unless overridden).
    #[arg(long)]
    pub log_dir: Option<PathBuf>,
    /// SQLite history file (defaults to the data directory; --token-file retains its legacy sibling behavior).
    #[arg(long)]
    pub history_db: Option<PathBuf>,
    #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u16).range(1..=365))]
    pub history_retention_days: u16,
    #[arg(long, default_value_t = 2000)]
    pub sample_interval_ms: u64,
    #[arg(long, default_value_t = 10000)]
    pub process_interval_ms: u64,
    #[arg(long, default_value_t = 10000)]
    pub disk_interval_ms: u64,
    #[arg(long, default_value_t = 4096)]
    pub max_cached_processes: usize,
    /// Opt-in per-agent Grok discovery: directory containing one UUID
    /// subdirectory per agent (e.g. /home/box/agent-data/agents). Requires
    /// --grok-window-assignments. Linux only.
    #[arg(long)]
    pub grok_agent_root: Option<PathBuf>,
    /// Opt-in per-agent Grok discovery: window assignments file (e.g.
    /// /home/box/.sand-window-assignments.json). Only its "assignments"
    /// object is read; "tokens" are never logged or stored. Linux only.
    #[arg(long)]
    pub grok_window_assignments: Option<PathBuf>,
    /// Tokio worker threads for the service (1 keeps the current-thread runtime; range 1..=8).
    #[arg(
        long,
        default_value_t = DEFAULT_TOKIO_WORKER_THREADS,
        value_parser = clap::value_parser!(u16).range(
            MIN_TOKIO_WORKER_THREADS..=MAX_TOKIO_WORKER_THREADS
        )
    )]
    pub worker_threads: u16,
    /// Maximum active authenticated real-time WebSocket clients (range 1..=256).
    #[arg(
        long,
        default_value_t = DEFAULT_MAX_STREAM_CONNECTIONS,
        value_parser = clap::value_parser!(u16).range(
            MIN_MAX_STREAM_CONNECTIONS..=MAX_MAX_STREAM_CONNECTIONS
        )
    )]
    pub max_stream_connections: u16,
    /// Disable the built-in locked read-only grant used for Grok agent discovery.
    #[arg(long)]
    pub no_grok_discovery: bool,
}

impl ServeArgs {
    pub fn collector_config(&self) -> CollectorConfig {
        CollectorConfig {
            sample_interval: Duration::from_millis(self.sample_interval_ms),
            process_interval: Duration::from_millis(self.process_interval_ms),
            disk_interval: Duration::from_millis(self.disk_interval_ms),
            max_cached_processes: self.max_cached_processes,
        }
    }

    /// Append every serve flag to a command, so a saved configuration can be
    /// replayed verbatim (used by `server start` and `server restart`).
    pub fn command_args(&self, command: &mut std::process::Command) {
        for argument in self.command_args_vec() {
            command.arg(argument);
        }
    }

    pub fn command_args_vec(&self) -> Vec<String> {
        let mut arguments = vec![
            "--bind".to_string(),
            self.bind.to_string(),
            "--history-retention-days".to_string(),
            self.history_retention_days.to_string(),
            "--sample-interval-ms".to_string(),
            self.sample_interval_ms.to_string(),
            "--process-interval-ms".to_string(),
            self.process_interval_ms.to_string(),
            "--disk-interval-ms".to_string(),
            self.disk_interval_ms.to_string(),
            "--max-cached-processes".to_string(),
            self.max_cached_processes.to_string(),
            "--worker-threads".to_string(),
            self.worker_threads.to_string(),
            "--max-stream-connections".to_string(),
            self.max_stream_connections.to_string(),
        ];
        if let Some(origin) = &self.web_origin {
            arguments.push("--web-origin".to_string());
            arguments.push(origin.clone());
        }
        if let Some(base) = &self.public_base {
            arguments.push("--public-base".to_string());
            arguments.push(base.clone());
        }
        for proxy in &self.trusted_proxy {
            arguments.push("--trusted-proxy".to_string());
            arguments.push(proxy.clone());
        }
        if let Some(root) = &self.file_root {
            arguments.push("--file-root".to_string());
            arguments.push(root.display().to_string());
        }
        if let Some(dir) = &self.data_dir {
            arguments.push("--data-dir".to_string());
            arguments.push(dir.display().to_string());
        }
        if let Some(dir) = &self.log_dir {
            arguments.push("--log-dir".to_string());
            arguments.push(dir.display().to_string());
        }
        if let Some(db) = &self.history_db {
            arguments.push("--history-db".to_string());
            arguments.push(db.display().to_string());
        }
        if let Some(root) = &self.grok_agent_root {
            arguments.push("--grok-agent-root".to_string());
            arguments.push(root.display().to_string());
        }
        if let Some(file) = &self.grok_window_assignments {
            arguments.push("--grok-window-assignments".to_string());
            arguments.push(file.display().to_string());
        }
        if self.no_grok_discovery {
            arguments.push("--no-grok-discovery".to_string());
        }
        arguments
    }
}

impl Default for ServeArgs {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:9876".parse().expect("default bind parses"),
            web_origin: None,
            public_base: None,
            trusted_proxy: Vec::new(),
            file_root: None,
            data_dir: None,
            log_dir: None,
            history_db: None,
            history_retention_days: 30,
            sample_interval_ms: 2000,
            process_interval_ms: 10000,
            disk_interval_ms: 10000,
            max_cached_processes: 4096,
            worker_threads: DEFAULT_TOKIO_WORKER_THREADS,
            max_stream_connections: DEFAULT_MAX_STREAM_CONNECTIONS,
            grok_agent_root: None,
            grok_window_assignments: None,
            no_grok_discovery: false,
        }
    }
}

impl Cli {
    pub fn resolved_token_file(&self) -> Result<PathBuf> {
        resolve_token_file(self.config_dir.as_deref(), self.token_file.as_deref())
    }
}

#[derive(Debug, Subcommand)]
pub enum SystemCommand {
    Current,
}

#[derive(Debug, Subcommand)]
pub enum BotCommand {
    /// List registered Bots and their latest resource samples.
    List {
        #[arg(long, default_value = "1", allow_negative_numbers = true)]
        page: String,
        #[arg(long, default_value_t = crate::api::bot_service::DEFAULT_BOT_PAGE_SIZE.to_string(), allow_negative_numbers = true)]
        per_page: String,
    },
    /// Show a registered Bot's definition and capabilities.
    Show { bot_id: String },
    /// Read a bounded log tail relative to the Bot's configured log root.
    Logs {
        bot_id: String,
        #[arg(long)]
        path: String,
        #[arg(long, default_value = "200", allow_negative_numbers = true)]
        tail_lines: String,
        #[arg(long, default_value = "262144", allow_negative_numbers = true)]
        max_bytes: String,
        /// Inclusive lower timestamp boundary in Unix milliseconds.
        #[arg(long, allow_negative_numbers = true)]
        since_unix_ms: Option<String>,
        /// Inclusive upper timestamp boundary in Unix milliseconds.
        #[arg(long, allow_negative_numbers = true)]
        until_unix_ms: Option<String>,
    },
    /// Diagnose persisted Bot resource history in a bounded time window.
    Diagnose {
        bot_id: String,
        /// Start of the window in Unix milliseconds.
        #[arg(long, allow_negative_numbers = true)]
        from: String,
        /// End of the window in Unix milliseconds.
        #[arg(long, allow_negative_numbers = true)]
        to: String,
        #[arg(long, default_value = "1000", allow_negative_numbers = true)]
        limit: String,
    },
}

impl BotCommand {
    pub async fn run(&self, client: &ApiClient) -> Result<Response<serde_json::Value>> {
        let (path, query, response_limit) = match self {
            Self::List { page, per_page } => (
                "/api/bots".to_owned(),
                vec![
                    ("page".into(), page.clone()),
                    ("per_page".into(), per_page.clone()),
                ],
                MAX_RESPONSE_BYTES,
            ),
            Self::Show { bot_id } => (Self::bot_path(bot_id, "")?, Vec::new(), MAX_RESPONSE_BYTES),
            Self::Logs {
                bot_id,
                path,
                tail_lines,
                max_bytes,
                since_unix_ms,
                until_unix_ms,
            } => {
                let mut query = vec![
                    ("path".into(), path.clone()),
                    ("tail_lines".into(), tail_lines.clone()),
                    ("max_bytes".into(), max_bytes.clone()),
                ];
                if let Some(since) = since_unix_ms {
                    query.push(("since_unix_ms".into(), since.clone()));
                }
                if let Some(until) = until_unix_ms {
                    query.push(("until_unix_ms".into(), until.clone()));
                }
                (
                    Self::bot_path(bot_id, "/logs")?,
                    query,
                    MAX_BOT_LOG_RESPONSE_BYTES,
                )
            }
            Self::Diagnose {
                bot_id,
                from,
                to,
                limit,
            } => (
                Self::bot_path(bot_id, "/diagnose")?,
                vec![
                    ("from".into(), from.clone()),
                    ("to".into(), to.clone()),
                    ("limit".into(), limit.clone()),
                ],
                MAX_RESPONSE_BYTES,
            ),
        };
        client.get_bounded(&path, &query, response_limit).await
    }

    fn bot_path(bot_id: &str, suffix: &str) -> Result<String> {
        let id = crate::bot::BotId::new(bot_id).map_err(|_| ClientError {
            code: "invalid_query".into(),
            message: "invalid Bot ID".into(),
            status: 400,
        })?;
        Ok(format!("/api/bots/{}{suffix}", id.as_str()))
    }
}

#[derive(Debug, Subcommand)]
pub enum HistoryCommand {
    /// Query persisted system, device, or process history using Unix milliseconds.
    Query {
        #[arg(long)]
        from: u64,
        #[arg(long)]
        to: u64,
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u16).range(1..=2000))]
        limit: u16,
        /// History object: system, network, disk, or process.
        #[arg(long, default_value = "system")]
        object: String,
        /// Stored aggregation tier, or auto for the retention-based default.
        #[arg(long, default_value = "auto")]
        resolution: String,
        /// Stable device id returned by system history.
        #[arg(long)]
        device_id: Option<String>,
        /// Process id, paired with --start-time-unix-seconds to avoid PID reuse.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        pid: Option<u32>,
        #[arg(long)]
        start_time_unix_seconds: Option<u64>,
    },
}

#[derive(Debug, Subcommand)]
pub enum AuditCommand {
    /// Query the content-free operation audit log using Unix milliseconds.
    Query {
        #[arg(long)]
        from: u64,
        #[arg(long)]
        to: u64,
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u16).range(1..=200))]
        limit: u16,
        /// Exclusive sequence cursor returned by the previous page.
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..))]
        cursor: Option<u64>,
        /// Operation filter: mkdir, delete, move, upload, or edit.
        #[arg(long)]
        operation: Option<String>,
        /// Result filter: attempt, allowed, failure, denied, or success.
        #[arg(long)]
        outcome: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ProcessCommand {
    List {
        #[arg(long, value_enum, default_value = "memory")]
        sort: ProcessSort,
        #[arg(long, default_value_t = 50, value_parser = clap::value_parser!(u16).range(1..=500))]
        limit: u16,
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=100000))]
        offset: u32,
        #[arg(long)]
        name: Option<String>,
    },
    Show {
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        pid: u32,
    },
}

#[derive(Debug, Subcommand)]
pub enum RootsCommand {
    /// List current authorized roots.
    List,
    /// Add an authorized root (validated, then serve is signaled to reload).
    Add {
        /// Absolute path to authorize.
        path: PathBuf,
        /// Access mode: ro (read-only) or rw (read-write).
        #[arg(long, value_enum, default_value = "ro")]
        mode: RootsMode,
        /// Purpose: files (file manager) or grok-agents (bot discovery only).
        #[arg(long, value_enum, default_value = "files")]
        purpose: RootsPurpose,
        /// Optional human-readable label.
        #[arg(long)]
        label: Option<String>,
    },
    /// Remove an authorized root by ID.
    Remove {
        /// Root ID (from `roots list`).
        id: String,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum RootsMode {
    #[value(name = "ro")]
    ReadOnly,
    #[value(name = "rw")]
    ReadWrite,
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum RootsPurpose {
    #[value(name = "files")]
    Files,
    #[value(name = "grok-agents")]
    GrokAgents,
}

/// The CLI never forwards credentials to a proxy, DNS name, or redirect.
pub fn server_url(value: &str) -> Result<Url> {
    let url = Url::parse(value).context("invalid server URL")?;
    ensure!(
        url.scheme() == "http",
        "this version requires an http loopback URL"
    );
    let loopback = url
        .host_str()
        .and_then(|host| {
            host.trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .ok()
        })
        .is_some_and(|ip| ip.is_loopback());
    ensure!(
        loopback,
        "server URL must use a numeric loopback address (127.0.0.1 or ::1)"
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/",
        "server URL must contain only scheme, loopback address and optional port"
    );
    Ok(url)
}

pub struct ApiClient {
    client: Client,
    base: Url,
    token: Option<auth::Token>,
}

impl ApiClient {
    pub fn new(cli: &Cli, authenticated: bool) -> Result<Self> {
        let base = server_url(&cli.server)?;
        let token = if authenticated {
            Some(auth::read_token(&cli.resolved_token_file()?)?)
        } else {
            None
        };
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            client,
            base,
            token,
        })
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
    ) -> Result<Response<T>> {
        self.get_bounded(path, query, MAX_RESPONSE_BYTES).await
    }

    async fn get_bounded<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(String, String)],
        max_response_bytes: usize,
    ) -> Result<Response<T>> {
        let mut request = self.client.get(self.base.join(path)?).query(query);
        if let Some(token) = &self.token {
            request = request.header(reqwest::header::AUTHORIZATION, token.bearer());
        }
        let response = request
            .send()
            .await
            .context("cannot reach service; start bot-vm-ops serve")?;
        Self::decode(response, max_response_bytes).await
    }

    async fn decode<T: DeserializeOwned>(
        mut response: reqwest::Response,
        max_response_bytes: usize,
    ) -> Result<Response<T>> {
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                bytes.len() + chunk.len() <= max_response_bytes,
                "response exceeds {} MiB limit",
                max_response_bytes / (1024 * 1024)
            );
            bytes.extend_from_slice(&chunk);
        }
        if !status.is_success() {
            if let Ok(error) = serde_json::from_slice::<ErrorResponse>(&bytes) {
                return Err(ClientError {
                    code: error.error.code,
                    message: error.error.message,
                    status: status.as_u16(),
                }
                .into());
            }
            return Err(ClientError {
                code: if status.as_u16() == 503 {
                    "warming_up"
                } else {
                    "http_error"
                }
                .into(),
                message: format!("service returned HTTP {status}"),
                status: status.as_u16(),
            }
            .into());
        }
        let response: Response<T> =
            serde_json::from_slice(&bytes).context("invalid service JSON response")?;
        ensure!(
            response.schema_version == crate::model::SCHEMA_VERSION,
            "unsupported response schema version"
        );
        Ok(response)
    }

    pub async fn change<T: DeserializeOwned>(
        &self,
        path: &str,
        method: reqwest::Method,
        body: serde_json::Value,
    ) -> Result<Response<T>> {
        let response = self
            .client
            .request(method, self.base.join(path)?)
            .header(
                reqwest::header::AUTHORIZATION,
                self.token
                    .as_ref()
                    .context("credentials required")?
                    .bearer(),
            )
            .json(&body)
            .send()
            .await?;
        Self::decode(response, MAX_RESPONSE_BYTES).await
    }
    pub async fn upload(
        &self,
        source: &std::path::Path,
        path: &str,
    ) -> Result<Response<serde_json::Value>> {
        let file = tokio::fs::File::open(source).await?;
        let length = file.metadata().await?.len();
        ensure!(
            length <= crate::files::TRANSFER_LIMIT,
            "upload exceeds 64 MiB"
        );
        let response = self
            .client
            .post(self.base.join("/api/files/upload")?)
            .query(&[("path", path)])
            .header(
                reqwest::header::AUTHORIZATION,
                self.token
                    .as_ref()
                    .context("credentials required")?
                    .bearer(),
            )
            .header(reqwest::header::CONTENT_LENGTH, length)
            .timeout(Duration::from_secs(120))
            .body(reqwest::Body::wrap_stream(
                tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024),
            ))
            .send()
            .await?;
        Self::decode(response, MAX_RESPONSE_BYTES).await
    }
    pub async fn download(
        &self,
        path: &str,
        output: &std::path::Path,
    ) -> Result<Response<serde_json::Value>> {
        use tokio::io::AsyncWriteExt;
        let mut response = self
            .client
            .get(self.base.join("/api/files/download")?)
            .query(&[("path", path)])
            .header(
                reqwest::header::AUTHORIZATION,
                self.token
                    .as_ref()
                    .context("credentials required")?
                    .bearer(),
            )
            .timeout(Duration::from_secs(120))
            .send()
            .await?;
        if !response.status().is_success() {
            return Self::decode(response, MAX_RESPONSE_BYTES).await;
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        options.mode(0o600);
        let mut file = options.open(output).await?;
        let mut size = 0u64;
        let result = async {
            while let Some(chunk) = response.chunk().await? {
                size += chunk.len() as u64;
                ensure!(
                    size <= crate::files::TRANSFER_LIMIT,
                    "download exceeds 64 MiB"
                );
                file.write_all(&chunk).await?;
            }
            file.flush().await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        drop(file);
        if let Err(error) = result {
            let _ = tokio::fs::remove_file(output).await;
            return Err(error);
        }
        Ok(Response::new(
            serde_json::json!({"success":true,"bytes":size,"output":output}),
        ))
    }
}

#[derive(Debug)]
pub struct ClientError {
    pub code: String,
    pub message: String,
    pub status: u16,
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for ClientError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn client_response_limits_accept_the_boundary_and_reject_overflow() {
        for (limit, label) in [
            (MAX_RESPONSE_BYTES, "2 MiB"),
            (MAX_BOT_LOG_RESPONSE_BYTES, "8 MiB"),
        ] {
            let mut body = br#"{"schema_version":1,"data":null}"#.to_vec();
            body.resize(limit, b' ');
            let response = axum::http::Response::new(body.clone()).into();
            let decoded = ApiClient::decode::<serde_json::Value>(response, limit)
                .await
                .unwrap();
            assert!(decoded.data.is_null());

            body.push(b' ');
            let response = axum::http::Response::new(body).into();
            let error = ApiClient::decode::<serde_json::Value>(response, limit)
                .await
                .unwrap_err();
            assert_eq!(error.to_string(), format!("response exceeds {label} limit"));
        }
    }

    #[test]
    fn token_cannot_be_sent_to_remote_hosts_or_embedded_credentials() {
        for url in [
            "http://example.com",
            "http://localhost:9876",
            "http://192.168.1.2",
            "https://127.0.0.1",
            "http://user@127.0.0.1",
            "http://127.0.0.1/api",
            "http://127.0.0.1?token=x",
        ] {
            assert!(server_url(url).is_err(), "{url}");
        }
        assert!(server_url("http://127.0.0.1:9876").is_ok());
        assert!(server_url("http://[::1]:9876").is_ok());
    }

    #[test]
    fn server_lifecycle_commands_are_available() {
        for action in ["start", "stop", "restart", "status", "log"] {
            Cli::try_parse_from(["bot-vm-ops", "server", action])
                .unwrap_or_else(|error| panic!("server {action} should parse: {error}"));
        }
        Cli::try_parse_from([
            "bot-vm-ops",
            "server",
            "start",
            "--bind",
            "127.0.0.1:9988",
            "--file-root",
            "/workspace",
        ])
        .expect("server start accepts serve configuration");
        Cli::try_parse_from(["bot-vm-ops", "server", "log", "--lines", "200", "--follow"])
            .expect("server log supports bounded tail and follow mode");
    }
}
