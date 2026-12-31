//! Shared parsing and an isolated `serve` for the usage-skill tests.
//!
//! These tests follow the Agent Skills that teach an agent to use bot-vm-ops.
//! They are integration tests so `cargo test` (and therefore `make verify-app`)
//! runs them against the real binary. The review-pack skill is not part of this
//! repo; `tests/fixtures/review-pack-SKILL.md` is a pinned copy of that text.
//!
//! Each integration-test crate compiles this module alone, so helpers used by
//! only one of the two suites look unused here. That is intentional.
#![allow(dead_code)]

use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

pub const FORBIDDEN_DATA_DIR: &str = "/workspace/bot-vm-ops/data";
pub const FORBIDDEN_PORT: u16 = 9876;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliFlag {
    pub name: String,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliInvocation {
    pub subcommands: Vec<String>,
    pub flags: Vec<CliFlag>,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliSkillSpec {
    pub invocations: Vec<CliInvocation>,
    pub bare_flags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCall {
    pub method: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewSkillSpec {
    pub calls: Vec<ReviewCall>,
    pub body_fields: Vec<String>,
    pub response_fields: Vec<String>,
    pub hosts: Vec<String>,
    pub external_urls: Vec<String>,
}

pub fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

pub fn bot_skill_text() -> String {
    fs::read_to_string(workspace_root().join("skills/bot-vm-ops/SKILL.md")).unwrap()
}

pub fn review_skill_text() -> String {
    fs::read_to_string(workspace_root().join("tests/fixtures/review-pack-SKILL.md")).unwrap()
}

pub fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_bot-vm-ops")
}

pub fn parse_cli_skill(markdown: &str) -> CliSkillSpec {
    let (fences, prose) = split_markdown(markdown);
    let mut invocations = Vec::new();
    let mut bare_flags = Vec::new();
    for block in fences {
        for line in logical_lines(&block) {
            push_cli_line(&line, &mut invocations, &mut bare_flags);
        }
    }
    for span in inline_spans(&prose) {
        push_cli_line(&span, &mut invocations, &mut bare_flags);
    }
    CliSkillSpec {
        invocations,
        bare_flags,
    }
}

pub fn parse_review_skill(markdown: &str) -> ReviewSkillSpec {
    let (fences, prose) = split_markdown(markdown);
    let mut calls = Vec::new();
    let mut hosts = Vec::new();
    let mut external_urls = Vec::new();
    let mut body_fields = Vec::new();
    for block in &fences {
        for line in logical_lines(block) {
            absorb_review_line(
                &line,
                &mut calls,
                &mut hosts,
                &mut external_urls,
                &mut body_fields,
            );
        }
    }
    for span in inline_spans(&prose) {
        absorb_review_line(
            &span,
            &mut calls,
            &mut hosts,
            &mut external_urls,
            &mut body_fields,
        );
    }
    calls.sort_by(|left, right| (&left.method, &left.path).cmp(&(&right.method, &right.path)));
    calls.dedup();
    body_fields.sort();
    body_fields.dedup();
    hosts.sort();
    hosts.dedup();
    external_urls.sort();
    external_urls.dedup();
    let mut response_fields = response_field_paths(markdown);
    response_fields.sort();
    response_fields.dedup();
    ReviewSkillSpec {
        calls,
        body_fields,
        response_fields,
        hosts,
        external_urls,
    }
}

fn push_cli_line(line: &str, invocations: &mut Vec<CliInvocation>, bare_flags: &mut Vec<String>) {
    if line.contains("bot-review-publish") || line.contains("bot-vm-ops-ctl") {
        return;
    }
    let tokens = tokenize(line);
    if tokens.is_empty() {
        return;
    }
    if tokens.len() == 1
        && let Some(name) = tokens[0].strip_prefix("--")
        && !name.is_empty()
        && !name.contains('=')
    {
        bare_flags.push(name.to_string());
        return;
    }
    if let Some(invocation) = parse_cli_tokens(&tokens, line) {
        if invocation.subcommands.is_empty() && invocation.flags.is_empty() {
            return;
        }
        invocations.push(invocation);
    }
}

fn parse_cli_tokens(tokens: &[String], source: &str) -> Option<CliInvocation> {
    let mut index = if let Some(position) = tokens
        .iter()
        .position(|token| token == "bot-vm-ops" || token.ends_with("/bot-vm-ops"))
    {
        position + 1
    } else if tokens
        .first()
        .is_some_and(|token| token == "files" || token == "serve" || token.starts_with("--"))
    {
        0
    } else {
        return None;
    };
    let mut subcommands = Vec::new();
    let mut flags = Vec::new();
    while index < tokens.len() {
        let token = &tokens[index];
        if let Some(flag) = token.strip_prefix("--") {
            let name = flag.split('=').next().unwrap_or(flag);
            if name.is_empty() {
                index += 1;
                continue;
            }
            let value = if flag.contains('=') {
                flag.split_once('=').map(|(_, value)| value.to_string())
            } else if tokens
                .get(index + 1)
                .is_some_and(|next| !next.starts_with('-'))
            {
                index += 1;
                Some(tokens[index].clone())
            } else {
                None
            };
            flags.push(CliFlag {
                name: name.to_string(),
                value,
            });
            index += 1;
            continue;
        }
        if is_subcommand(token) {
            subcommands.push(token.clone());
        }
        index += 1;
    }
    Some(CliInvocation {
        subcommands,
        flags,
        source: source.to_string(),
    })
}

fn absorb_review_line(
    line: &str,
    calls: &mut Vec<ReviewCall>,
    hosts: &mut Vec<String>,
    external_urls: &mut Vec<String>,
    body_fields: &mut Vec<String>,
) {
    let tokens = tokenize(line);
    if tokens.iter().any(|token| token == "curl") {
        if let Some(parsed) = parse_curl(&tokens) {
            if parsed.external {
                external_urls.push(parsed.url);
            } else {
                calls.push(ReviewCall {
                    method: parsed.method,
                    path: parsed.path,
                });
            }
            hosts.extend(parsed.hosts);
            body_fields.extend(parsed.body_fields);
        }
        return;
    }
    if tokens.len() >= 2 && is_method(&tokens[0]) && tokens[1].starts_with('/') {
        calls.push(ReviewCall {
            method: tokens[0].to_ascii_uppercase(),
            path: normalize_review_path(&tokens[1]),
        });
        return;
    }
    for token in &tokens {
        if let Some(url) = token
            .strip_prefix("https://")
            .or_else(|| token.strip_prefix("http://"))
        {
            if url.contains("review.example.com") {
                external_urls.push(token.clone());
            } else if url.contains("vmops.example.com") && url.contains("/review/packs/") {
                let path = url
                    .find('/')
                    .map(|index| normalize_review_path(&url[index..]))
                    .unwrap_or_else(|| "/".to_string());
                if path.contains("/review/packs/") && !path.contains("...") {
                    calls.push(ReviewCall {
                        method: "GET".into(),
                        path,
                    });
                }
            }
        }
    }
}

struct ParsedCurl {
    method: String,
    path: String,
    url: String,
    external: bool,
    hosts: Vec<String>,
    body_fields: Vec<String>,
}

fn parse_curl(tokens: &[String]) -> Option<ParsedCurl> {
    let mut method = "GET".to_string();
    let mut url = None;
    let mut hosts = Vec::new();
    let mut body_fields = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        if token == "-X" || token == "--request" {
            method = tokens.get(index + 1)?.to_ascii_uppercase();
            index += 2;
            continue;
        }
        if token == "-d" || token == "--data" || token == "--data-raw" {
            if let Some(body) = tokens.get(index + 1) {
                body_fields.extend(json_keys(body));
            }
            index += 2;
            continue;
        }
        if token == "-H" || token == "--header" {
            if let Some(header) = tokens.get(index + 1)
                && let Some((name, value)) = header.split_once(':')
                && name.trim().eq_ignore_ascii_case("host")
            {
                hosts.push(value.trim().to_string());
            }
            index += 2;
            continue;
        }
        if token.starts_with("http://") || token.starts_with("https://") {
            url = Some(token.clone());
        }
        index += 1;
    }
    let url = url?;
    let external = url.contains("review.example.com") || url.contains("vmops.example.com");
    let path = if external {
        String::new()
    } else {
        path_from_url(&url)
    };
    Some(ParsedCurl {
        method,
        path,
        url,
        external,
        hosts,
        body_fields,
    })
}

fn path_from_url(url: &str) -> String {
    let after_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let path = after_scheme
        .find('/')
        .map(|index| &after_scheme[index..])
        .unwrap_or("/");
    normalize_review_path(path.split('?').next().unwrap_or(path))
}

fn normalize_review_path(path: &str) -> String {
    path.replace("<pack_id>", "{id}")
        .replace("{pack_id}", "{id}")
        .replace("<id>", "{id}")
}

fn json_keys(text: &str) -> Vec<String> {
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.as_object().cloned())
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default()
}

fn response_field_paths(text: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut rest = text;
    while let Some(index) = rest.find("data.") {
        let boundary_ok = rest[..index]
            .chars()
            .next_back()
            .is_none_or(|character| !character.is_ascii_alphanumeric() && character != '_');
        rest = &rest[index + "data.".len()..];
        if !boundary_ok {
            continue;
        }
        let end = rest
            .find(|character: char| {
                !character.is_ascii_alphanumeric() && character != '_' && character != '.'
            })
            .unwrap_or(rest.len());
        let field = &rest[..end];
        if !field.is_empty() && !field.ends_with('.') {
            fields.push(format!("data.{field}"));
        }
        rest = &rest[end..];
    }
    fields
}

fn is_method(token: &str) -> bool {
    matches!(
        token,
        "GET" | "POST" | "PUT" | "DELETE" | "HEAD" | "get" | "post"
    )
}

fn is_subcommand(token: &str) -> bool {
    let mut chars = token.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => chars.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        }),
        _ => false,
    }
}

fn split_markdown(markdown: &str) -> (Vec<String>, String) {
    let mut fences = Vec::new();
    let mut prose = String::new();
    let mut rest = markdown;
    while let Some(start) = rest.find("```") {
        prose.push_str(&rest[..start]);
        rest = &rest[start + 3..];
        let Some(newline) = rest.find('\n') else {
            break;
        };
        rest = &rest[newline + 1..];
        let Some(end) = rest.find("```") else {
            prose.push_str(rest);
            rest = "";
            break;
        };
        fences.push(rest[..end].to_string());
        rest = &rest[end + 3..];
    }
    prose.push_str(rest);
    (fences, prose)
}

fn inline_spans(prose: &str) -> Vec<String> {
    let mut spans = Vec::new();
    let mut rest = prose;
    while let Some(start) = rest.find('`') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find('`') else {
            break;
        };
        spans.push(rest[..end].to_string());
        rest = &rest[end + 1..];
    }
    spans
}

fn logical_lines(block: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for line in block.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with('\\') {
            current.push_str(trimmed.trim_end_matches('\\').trim_end());
            current.push(' ');
        } else {
            current.push_str(trimmed);
            if !current.trim().is_empty() {
                lines.push(current.trim().to_string());
            }
            current.clear();
        }
    }
    if !current.trim().is_empty() {
        lines.push(current.trim().to_string());
    }
    lines
}

pub fn tokenize(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut buffer = String::new();
    let mut quote = None;
    for character in line.chars() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            } else {
                buffer.push(character);
            }
            continue;
        }
        if character == '\'' || character == '"' {
            quote = Some(character);
            continue;
        }
        if character.is_whitespace() {
            if !buffer.is_empty() {
                tokens.push(std::mem::take(&mut buffer));
            }
            continue;
        }
        buffer.push(character);
    }
    if !buffer.is_empty() {
        tokens.push(buffer);
    }
    tokens
}

pub fn help_text(args: &[&str]) -> String {
    let output = Command::new(binary())
        .args(args)
        .arg("--help")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "`{} {} --help` failed\n{}",
        binary(),
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn help_has_flag(help: &str, flag: &str) -> bool {
    let exact = format!("--{flag}");
    let with_equals = format!("--{flag}=");
    help.split_whitespace().any(|word| {
        let word = word.trim_matches(|character: char| matches!(character, ',' | '[' | ']'));
        word == exact || word.starts_with(&with_equals)
    })
}

pub fn redact(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        text.to_string()
    } else {
        text.replace(secret, "<redacted-token>")
    }
}

pub fn explain(output: &Output, secret: &str) -> String {
    format!(
        "exit {}\nstdout: {}\nstderr: {}",
        output.status,
        redact(&String::from_utf8_lossy(&output.stdout), secret),
        redact(&String::from_utf8_lossy(&output.stderr), secret)
    )
}

pub struct Prepared {
    pub data_dir: PathBuf,
    pub token_file: PathBuf,
    pub file_root: PathBuf,
    pub config_dir: PathBuf,
    pub log_dir: PathBuf,
    pub history_db: PathBuf,
    temp: tempfile::TempDir,
}

pub struct StartOpts {
    pub file_root: bool,
    pub fast_sample: bool,
    pub web_origin: Option<String>,
}

impl Prepared {
    pub fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let data_dir = private_dir(&temp.path().join("data"));
        let file_root = private_dir(&temp.path().join("root"));
        let config_dir = private_dir(&temp.path().join("config"));
        let log_dir = private_dir(&temp.path().join("log"));
        assert!(
            !data_dir.starts_with(FORBIDDEN_DATA_DIR),
            "isolated data dir must not be the production path"
        );
        Self {
            token_file: data_dir.join("token"),
            history_db: data_dir.join("history.sqlite"),
            data_dir,
            file_root,
            config_dir,
            log_dir,
            temp,
        }
    }

    pub fn start(self, opts: StartOpts) -> IsolatedServer {
        let mut command = Command::new(binary());
        command
            .arg("serve")
            .arg("--bind")
            .arg("127.0.0.1:0")
            .arg("--data-dir")
            .arg(&self.data_dir)
            .arg("--token-file")
            .arg(&self.token_file)
            .arg("--config-dir")
            .arg(&self.config_dir)
            .arg("--log-dir")
            .arg(&self.log_dir)
            .arg("--history-db")
            .arg(&self.history_db)
            .arg("--no-grok-discovery");
        if opts.file_root {
            command.arg("--file-root").arg(&self.file_root);
        }
        if opts.fast_sample {
            command.args([
                "--sample-interval-ms",
                "250",
                "--process-interval-ms",
                "500",
                "--disk-interval-ms",
                "1000",
            ]);
        }
        if let Some(origin) = &opts.web_origin {
            command.arg("--web-origin").arg(origin);
            command.env("BOT_REVIEW_PUBLIC_BASE", origin);
        } else {
            command.env_remove("BOT_REVIEW_PUBLIC_BASE");
        }
        command
            .current_dir(self.temp.path())
            .env("HOME", self.temp.path())
            .env("XDG_CONFIG_HOME", self.temp.path().join("xdg-config"))
            .env("XDG_DATA_HOME", self.temp.path().join("xdg-data"))
            .env("XDG_STATE_HOME", self.temp.path().join("xdg-state"))
            .env_remove("BOT_REVIEW_ROOT")
            .env_remove("http_proxy")
            .env_remove("https_proxy")
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = command.spawn().unwrap();
        let stderr = child.stderr.take().unwrap();
        let log = Arc::new(Mutex::new(String::new()));
        let log_for_thread = Arc::clone(&log);
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if let Some(base) = line.strip_prefix("listening on ") {
                    let _ = sender.send(base.to_string());
                }
                let mut buffer = log_for_thread.lock().unwrap();
                buffer.push_str(&line);
                buffer.push('\n');
            }
        });
        let base = receiver
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| {
                panic!(
                    "isolated serve did not listen\n{}",
                    log.lock().unwrap().as_str()
                )
            });
        assert!(
            base.starts_with("http://127.0.0.1:"),
            "serve must bind numeric loopback, got {base}"
        );
        let port = base.rsplit_once(':').unwrap().1.parse::<u16>().unwrap();
        assert_ne!(
            port, FORBIDDEN_PORT,
            "isolated serve must not use port 9876"
        );
        IsolatedServer {
            child,
            base,
            port,
            token_file: self.token_file,
            data_dir: self.data_dir,
            file_root: self.file_root,
            config_dir: self.config_dir,
            log_dir: self.log_dir,
            stderr: log,
            temp: self.temp,
        }
    }
}

fn private_dir(path: &Path) -> PathBuf {
    fs::create_dir_all(path).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
    path.canonicalize().unwrap()
}

pub struct IsolatedServer {
    child: Child,
    pub base: String,
    pub port: u16,
    pub token_file: PathBuf,
    pub data_dir: PathBuf,
    pub file_root: PathBuf,
    pub config_dir: PathBuf,
    pub log_dir: PathBuf,
    stderr: Arc<Mutex<String>>,
    temp: tempfile::TempDir,
}

impl Drop for IsolatedServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl IsolatedServer {
    pub fn token(&self) -> String {
        let token = fs::read_to_string(&self.token_file)
            .unwrap()
            .trim()
            .to_string();
        assert!(token.len() >= 32, "token file was empty");
        token
    }

    pub fn stderr_text(&self) -> String {
        self.stderr.lock().unwrap().clone()
    }

    pub fn command(&self, args: &[&str]) -> Output {
        let mut command = Command::new(binary());
        command
            .args(args)
            .current_dir(self.temp.path())
            .env("HOME", self.temp.path())
            .env("XDG_CONFIG_HOME", self.temp.path().join("xdg-config"))
            .env("XDG_DATA_HOME", self.temp.path().join("xdg-data"))
            .env("XDG_STATE_HOME", self.temp.path().join("xdg-state"))
            .env_remove("http_proxy")
            .env_remove("https_proxy")
            .env_remove("HTTP_PROXY")
            .env_remove("HTTPS_PROXY")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy");
        command.output().unwrap()
    }

    /// Run a service command the way the skill does, pointed at this process.
    pub fn api(&self, args: &[&str]) -> Output {
        let mut owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        owned.push("--server".into());
        owned.push(self.base.clone());
        owned.push("--token-file".into());
        owned.push(self.token_file.display().to_string());
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        self.command(&refs)
    }

    pub fn ensure_hides_token(&self, output: &Output) {
        let token = self.token();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !stdout.contains(&token),
            "stdout printed the token file contents\n{}",
            explain(output, &token)
        );
        assert!(
            !stderr.contains(&token),
            "stderr printed the token file contents\n{}",
            explain(output, &token)
        );
    }

    pub fn wait_until_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut last = String::new();
        while Instant::now() < deadline {
            let output = self.command(&["health", "--json", "--server", &self.base]);
            self.ensure_hides_token(&output);
            if output.status.success() {
                let value: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
                    panic!(
                        "health stdout was not JSON\n{}",
                        explain(&output, &self.token())
                    )
                });
                assert_eq!(
                    value["schema_version"],
                    1,
                    "{}",
                    explain(&output, &self.token())
                );
                assert_eq!(
                    value["data"]["status"],
                    "ready",
                    "{}",
                    explain(&output, &self.token())
                );
                return;
            }
            last = explain(&output, &self.token());
            // Readiness wait for the collector's second sample. The assertion is
            // `data.status == ready`, not a fixed delay.
            thread::park_timeout(Duration::from_millis(25));
        }
        panic!(
            "health did not report ready\n{last}\nserver stderr:\n{}",
            redact(&self.stderr_text(), &self.token())
        );
    }
}

pub struct HttpExchange {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: String,
    pub stderr: String,
}

impl HttpExchange {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("response was not JSON ({error}): {}", self.text()))
    }

    pub fn header_value(&self, name: &str) -> Option<String> {
        self.headers.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
    }
}

/// Issue the skill's curl shape against the isolated server only.
pub fn curl_local(
    server: &IsolatedServer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> HttpExchange {
    assert!(
        path.starts_with('/'),
        "curl_local only accepts a path, got {path}"
    );
    let url = format!("{}{path}", server.base);
    assert!(
        url.starts_with(&format!("http://127.0.0.1:{}", server.port)),
        "refusing to request a non-isolated URL: {url}"
    );
    let header_path = server
        .temp
        .path()
        .join(format!("hdr-{}-{}", server.port, unique_suffix()));
    let body_path = server
        .temp
        .path()
        .join(format!("body-{}-{}", server.port, unique_suffix()));
    let mut command = Command::new("curl");
    command
        .arg("--silent")
        .arg("--show-error")
        .arg("--noproxy")
        .arg("*")
        .arg("--proto")
        .arg("=http")
        .arg("--proto-redir")
        .arg("=http")
        .arg("--max-redirs")
        .arg("0")
        .arg("--max-time")
        .arg("10")
        .arg("-D")
        .arg(&header_path)
        .arg("-o")
        .arg(&body_path)
        .arg("-w")
        .arg("%{http_code}")
        .arg("-X")
        .arg(method)
        .arg(&url);
    for (name, value) in headers {
        command.arg("-H").arg(format!("{name}: {value}"));
    }
    if let Some(body) = body {
        command.arg("-d").arg(body);
    }
    command
        .env_remove("http_proxy")
        .env_remove("https_proxy")
        .env_remove("HTTP_PROXY")
        .env_remove("HTTPS_PROXY")
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy");
    let output = command.output().unwrap_or_else(|error| {
        panic!("curl is required because the review-pack skill's commands are curl: {error}")
    });
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "curl {method} {url} failed: {stderr}"
    );
    let status = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse::<u16>()
        .unwrap_or_else(|_| panic!("curl did not print a status code: {stderr}"));
    HttpExchange {
        status,
        body: fs::read(&body_path).unwrap_or_default(),
        headers: fs::read_to_string(&header_path).unwrap_or_default(),
        stderr,
    }
}

fn unique_suffix() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!(
        "{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    )
}

pub fn require_curl() {
    let output = Command::new("curl").arg("--version").output();
    assert!(
        output.as_ref().is_ok_and(|output| output.status.success()),
        "curl is required because the review-pack skill tells the agent to use curl"
    );
}

pub fn stdout_json(output: &Output, secret: &str) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!("stdout was not JSON ({error})\n{}", explain(output, secret))
    })
}

pub fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

/// Parse the review service's `YYYY-MM-DDTHH:MM:SS.mmmZ` timestamps.
pub fn unix_ms_from_rfc3339(value: &str) -> u64 {
    let (date, time) = value
        .split_once('T')
        .unwrap_or_else(|| panic!("bad timestamp {value}"));
    let mut date_parts = date.split('-');
    let year: i32 = date_parts.next().unwrap().parse().unwrap();
    let month: u32 = date_parts.next().unwrap().parse().unwrap();
    let day: u32 = date_parts.next().unwrap().parse().unwrap();
    let time = time.trim_end_matches('Z');
    let (clock, fraction) = time.split_once('.').unwrap_or((time, "0"));
    let mut clock_parts = clock.split(':');
    let hour: u32 = clock_parts.next().unwrap().parse().unwrap();
    let minute: u32 = clock_parts.next().unwrap().parse().unwrap();
    let second: u32 = clock_parts.next().unwrap().parse().unwrap();
    let millis: u32 = format!("{:0<3}", fraction.chars().take(3).collect::<String>())
        .parse()
        .unwrap();
    let days = days_from_civil(year, month, day);
    let seconds =
        days * 86_400 + i64::from(hour) * 3_600 + i64::from(minute) * 60 + i64::from(second);
    u64::try_from(seconds).unwrap() * 1000 + u64::from(millis)
}

fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = (year - era * 400) as u64;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * u64::from(month_prime) + 2) / 5 + u64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    i64::from(era) * 146_097 + i64::try_from(day_of_era).unwrap() - 719_468
}

pub fn file_contains(path: &Path, needle: &[u8]) -> bool {
    let Ok(data) = fs::read(path) else {
        return false;
    };
    !needle.is_empty() && data.windows(needle.len()).any(|window| window == needle)
}

pub fn regular_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let entry = entry.unwrap();
            let file_type = entry.file_type().unwrap();
            if file_type.is_dir() {
                stack.push(entry.path());
            } else if file_type.is_file() {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    files
}
