use bot_vm_ops::{
    auth,
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    },
    model::unix_ms,
};
use reqwest::{Client, StatusCode};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BINARY: &str = env!("CARGO_BIN_EXE_bot-vm-ops");
const LOG_PATH: &str = "app & worker.log";

type HttpCase<'a> = (&'a [&'a str], &'a str, &'a [(&'a str, &'a str)]);
type NumericCase<'a> = (HttpCase<'a>, &'a str, &'a str);
type ErrorCase<'a> = (
    &'a [&'a str],
    &'a str,
    &'a [(&'a str, &'a str)],
    u16,
    i32,
    &'a str,
);

struct Server {
    child: Child,
    base: String,
    client: Client,
    _temp: tempfile::TempDir,
}

impl Server {
    async fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        for directory in ["config", "data", "audit", "files/logs"] {
            fs::create_dir_all(temp.path().join(directory)).unwrap();
        }
        fs::write(
            temp.path().join("files/logs").join(LOG_PATH),
            "1700000000 first\nno timestamp\n1700000001 middle\n1700000002 latest\n",
        )
        .unwrap();
        let definition = |id: &str, capabilities| BotDefinition {
            id: BotId::new(id).unwrap(),
            name: format!("CLI fixture {id}"),
            adapter_kind: "generic".into(),
            working_dir: String::new(),
            log_root: Some("logs".into()),
            match_conditions: BotMatchConditions {
                process_name: Some(format!("b08-no-process-{}", std::process::id())),
                ..BotMatchConditions::default()
            },
            capabilities,
        };
        let registry = BotRegistry::new(vec![
            definition(
                "active",
                AdapterCapabilities {
                    process_discovery: CapabilityStatus::Supported,
                    resource_usage: CapabilityStatus::Supported,
                    logs: CapabilityStatus::Supported,
                    diagnostics: CapabilityStatus::Supported,
                },
            ),
            definition(
                "unsupported",
                AdapterCapabilities::unsupported_all("fixture capability unsupported"),
            ),
        ])
        .unwrap();
        fs::write(
            temp.path().join("config/bots.json"),
            registry.to_json().unwrap(),
        )
        .unwrap();
        let child = Command::new(BINARY)
            .args([
                "serve",
                "--bind",
                "127.0.0.1:0",
                "--sample-interval-ms",
                "60000",
                "--process-interval-ms",
                "60000",
                "--disk-interval-ms",
                "60000",
            ])
            .arg("--config-dir")
            .arg(temp.path().join("config"))
            .arg("--data-dir")
            .arg(temp.path().join("data"))
            .arg("--log-dir")
            .arg(temp.path().join("audit"))
            .arg("--file-root")
            .arg(temp.path().join("files"))
            .arg("--token-file")
            .arg(temp.path().join("files/logs/credential.token"))
            .current_dir(temp.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut server = Self {
            child,
            base: String::new(),
            client: Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap(),
            _temp: temp,
        };
        let stderr = server.child.stderr.take().unwrap();
        let (sender, receiver) = mpsc::sync_channel(16);
        thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        let startup_deadline = Instant::now() + Duration::from_secs(10);
        let mut startup = Vec::new();
        loop {
            let line = receiver
                .recv_timeout(startup_deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|error| {
                    panic!("temporary service did not listen: {error}; {startup:?}")
                });
            if let Some(base) = line.strip_prefix("listening on ") {
                server.base = base.to_owned();
                break;
            }
            assert!(startup.len() < 16, "excessive startup output");
            startup.push(line);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let (status, _) = server
                .http("/api/system/current", &[], &server.bearer())
                .await;
            if status == StatusCode::OK {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "collector did not publish a snapshot"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        server
    }

    fn token_path(&self) -> std::path::PathBuf {
        self._temp.path().join("files/logs/credential.token")
    }

    fn bearer(&self) -> String {
        auth::read_token(&self.token_path()).unwrap().bearer()
    }

    fn cli(&self, args: &[&str]) -> Output {
        self.cli_with_token(args, &self.token_path())
    }

    fn cli_with_token(&self, args: &[&str], token: &Path) -> Output {
        let output = Command::new(BINARY)
            .args(args)
            .arg("--json")
            .arg("--server")
            .arg(&self.base)
            .arg("--token-file")
            .arg(token)
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            .env("ALL_PROXY", "http://127.0.0.1:9")
            .current_dir(self._temp.path())
            .output()
            .unwrap();
        for credential in [&self.token_path(), token] {
            let secret = fs::read_to_string(credential).unwrap();
            for bytes in [&output.stdout, &output.stderr] {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains(secret.trim()),
                    "credential appeared in CLI output"
                );
                assert!(
                    !text.contains("Bearer "),
                    "authorization header appeared in CLI output"
                );
            }
        }
        output
    }

    async fn http(&self, path: &str, query: &[(&str, &str)], bearer: &str) -> (StatusCode, Value) {
        let response = self
            .client
            .get(format!("{}{path}", self.base))
            .query(query)
            .header("authorization", bearer)
            .send()
            .await
            .unwrap();
        let status = response.status();
        (status, response.json().await.unwrap())
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn success(output: Output) -> Value {
    assert_eq!(output.status.code(), Some(0));
    assert!(
        output.stderr.is_empty(),
        "successful CLI command wrote stderr"
    );
    let value: Value =
        serde_json::from_slice(&output.stdout).expect("stdout must be one JSON value");
    assert_eq!(value["schema_version"], 1);
    value
}

fn failure(output: Output, exit: i32, code: &str) -> Value {
    assert_eq!(output.status.code(), Some(exit));
    assert!(output.stdout.is_empty(), "failed CLI command wrote stdout");
    let value: Value =
        serde_json::from_slice(&output.stderr).expect("stderr must be one JSON error");
    assert_eq!(value["schema_version"], 1);
    assert_eq!(value["error"]["code"], code);
    assert!(value["error"]["message"].as_str().unwrap().len() > 1);
    value
}

#[tokio::test]
async fn bots_commands_match_http_json_and_preserve_query_limits() {
    let server = Server::start().await;
    let bearer = server.bearer();
    let cases: &[HttpCase<'_>] = &[
        (&["bots", "list"], "/api/bots", &[]),
        (
            &["bots", "list", "--page", "2", "--per-page", "1"],
            "/api/bots",
            &[("page", "2"), ("per_page", "1")],
        ),
        (&["bots", "show", "active"], "/api/bots/active", &[]),
        (
            &["bots", "logs", "active", "--path", LOG_PATH],
            "/api/bots/active/logs",
            &[("path", LOG_PATH)],
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--tail-lines",
                "1",
                "--max-bytes",
                "64",
                "--since-unix-ms",
                "1700000001000",
                "--until-unix-ms",
                "1700000001000",
            ],
            "/api/bots/active/logs",
            &[
                ("path", LOG_PATH),
                ("tail_lines", "1"),
                ("max_bytes", "64"),
                ("since_unix_ms", "1700000001000"),
                ("until_unix_ms", "1700000001000"),
            ],
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--max-bytes",
                "20",
            ],
            "/api/bots/active/logs",
            &[("path", LOG_PATH), ("max_bytes", "20")],
        ),
    ];
    for (args, path, query) in cases {
        let cli = success(server.cli(args));
        let (status, http) = server.http(path, query, &bearer).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cli, http, "CLI and HTTP differ for {args:?}");
    }
    let page = success(server.cli(&["bots", "list", "--page", "2", "--per-page", "1"]));
    assert_eq!(page["data"]["total"], 2);
    assert_eq!(page["data"]["bots"].as_array().unwrap().len(), 1);
    assert_eq!(page["data"]["bots"][0]["id"], "unsupported");
    let filtered = success(server.cli(&[
        "bots",
        "logs",
        "active",
        "--path",
        LOG_PATH,
        "--since-unix-ms",
        "1700000001000",
        "--until-unix-ms",
        "1700000001000",
    ]));
    assert_eq!(filtered["data"]["lines"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["data"]["lines"][0]["text"], "1700000001 middle");
    let bounded = success(server.cli(&[
        "bots",
        "logs",
        "active",
        "--path",
        LOG_PATH,
        "--max-bytes",
        "20",
    ]));
    assert!(bounded["data"]["returned_bytes"].as_u64().unwrap() <= 20);
    assert_eq!(bounded["data"]["truncated"], true);

    let escaped_line = "\u{1}".repeat(64 * 1024) + "\n";
    fs::write(
        server._temp.path().join("files/logs/escaped.log"),
        escaped_line.repeat(16),
    )
    .unwrap();
    let escaped = success(server.cli(&[
        "bots",
        "logs",
        "active",
        "--path",
        "escaped.log",
        "--max-bytes",
        "1048576",
    ]));
    let (status, http) = server
        .http(
            "/api/bots/active/logs",
            &[("path", "escaped.log"), ("max_bytes", "1048576")],
            &bearer,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(escaped, http);
    assert_eq!(escaped["data"]["returned_bytes"], 1048576);
    assert_eq!(escaped["data"]["lines"].as_array().unwrap().len(), 16);

    let before = unix_ms();
    let from = (before - 60_000).to_string();
    let to = (before - 1000).to_string();
    let mut diagnosis = success(server.cli(&[
        "bots", "diagnose", "active", "--from", &from, "--to", &to, "--limit", "1",
    ]));
    let (status, mut http) = server
        .http(
            "/api/bots/active/diagnose",
            &[("from", &from), ("to", &to), ("limit", "1")],
            &bearer,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let after = unix_ms();
    for value in [&mut diagnosis, &mut http] {
        let analyzed_at = value["data"]
            .as_object_mut()
            .unwrap()
            .remove("analyzed_at_unix_ms")
            .unwrap();
        assert!((before..=after).contains(&analyzed_at.as_u64().unwrap()));
    }
    assert_eq!(diagnosis, http);
    assert_eq!(diagnosis["data"]["bot_id"], "active");
    assert_eq!(
        diagnosis["data"]["analysis_window"]["from_unix_ms"],
        from.parse::<u64>().unwrap()
    );
    assert_eq!(
        diagnosis["data"]["analysis_window"]["to_unix_ms"],
        to.parse::<u64>().unwrap()
    );
    assert_eq!(
        diagnosis["data"]["findings"][0]["kind"],
        "insufficient_evidence"
    );
}

#[tokio::test]
async fn bots_errors_match_http_codes_and_existing_cli_exit_statuses() {
    let server = Server::start().await;
    let from = (unix_ms() - 60_000).to_string();
    let to = unix_ms().to_string();
    let wrong_token = server._temp.path().join("wrong-token");
    let wrong_bearer = auth::load_or_create_token(&wrong_token).unwrap().bearer();
    let commands: &[HttpCase<'_>] = &[
        (&["bots", "list"], "/api/bots", &[]),
        (&["bots", "show", "active"], "/api/bots/active", &[]),
        (
            &["bots", "logs", "active", "--path", LOG_PATH],
            "/api/bots/active/logs",
            &[("path", LOG_PATH)],
        ),
        (
            &["bots", "diagnose", "active", "--from", &from, "--to", &to],
            "/api/bots/active/diagnose",
            &[("from", &from), ("to", &to)],
        ),
    ];
    for (args, path, query) in commands {
        let cli = failure(server.cli_with_token(args, &wrong_token), 3, "unauthorized");
        let (status, http) = server.http(path, query, &wrong_bearer).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(cli["error"]["code"], http["error"]["code"]);
    }

    let cases: &[ErrorCase<'_>] = &[
        (
            &["bots", "show", "missing"],
            "/api/bots/missing",
            &[],
            404,
            1,
            "bot_not_found",
        ),
        (
            &["bots", "logs", "missing", "--path", LOG_PATH],
            "/api/bots/missing/logs",
            &[("path", LOG_PATH)],
            404,
            1,
            "bot_not_found",
        ),
        (
            &["bots", "diagnose", "missing", "--from", &from, "--to", &to],
            "/api/bots/missing/diagnose",
            &[("from", &from), ("to", &to)],
            404,
            1,
            "bot_not_found",
        ),
        (
            &["bots", "list", "--page", "0"],
            "/api/bots",
            &[("page", "0")],
            400,
            1,
            "invalid_query",
        ),
        (
            &["bots", "list", "--page", "129"],
            "/api/bots",
            &[("page", "129")],
            400,
            1,
            "invalid_query",
        ),
        (
            &["bots", "list", "--per-page", "0"],
            "/api/bots",
            &[("per_page", "0")],
            400,
            1,
            "invalid_query",
        ),
        (
            &["bots", "list", "--per-page", "51"],
            "/api/bots",
            &[("per_page", "51")],
            400,
            1,
            "invalid_query",
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--tail-lines",
                "0",
            ],
            "/api/bots/active/logs",
            &[("path", LOG_PATH), ("tail_lines", "0")],
            400,
            1,
            "invalid_path",
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--tail-lines",
                "1001",
            ],
            "/api/bots/active/logs",
            &[("path", LOG_PATH), ("tail_lines", "1001")],
            400,
            1,
            "invalid_path",
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--max-bytes",
                "0",
            ],
            "/api/bots/active/logs",
            &[("path", LOG_PATH), ("max_bytes", "0")],
            400,
            1,
            "invalid_path",
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--max-bytes",
                "1048577",
            ],
            "/api/bots/active/logs",
            &[("path", LOG_PATH), ("max_bytes", "1048577")],
            400,
            1,
            "invalid_path",
        ),
        (
            &[
                "bots",
                "logs",
                "active",
                "--path",
                LOG_PATH,
                "--since-unix-ms",
                "2",
                "--until-unix-ms",
                "1",
            ],
            "/api/bots/active/logs",
            &[
                ("path", LOG_PATH),
                ("since_unix_ms", "2"),
                ("until_unix_ms", "1"),
            ],
            400,
            1,
            "invalid_path",
        ),
        (
            &[
                "bots", "diagnose", "active", "--from", &from, "--to", &to, "--limit", "0",
            ],
            "/api/bots/active/diagnose",
            &[("from", &from), ("to", &to), ("limit", "0")],
            400,
            1,
            "invalid_query",
        ),
        (
            &[
                "bots", "diagnose", "active", "--from", &from, "--to", &to, "--limit", "2001",
            ],
            "/api/bots/active/diagnose",
            &[("from", &from), ("to", &to), ("limit", "2001")],
            400,
            1,
            "invalid_query",
        ),
        (
            &["bots", "diagnose", "active", "--from", &to, "--to", &from],
            "/api/bots/active/diagnose",
            &[("from", &to), ("to", &from)],
            400,
            1,
            "invalid_query",
        ),
        (
            &["bots", "logs", "unsupported", "--path", LOG_PATH],
            "/api/bots/unsupported/logs",
            &[("path", LOG_PATH)],
            503,
            4,
            "bot_evidence_unavailable",
        ),
        (
            &[
                "bots",
                "diagnose",
                "unsupported",
                "--from",
                &from,
                "--to",
                &to,
            ],
            "/api/bots/unsupported/diagnose",
            &[("from", &from), ("to", &to)],
            503,
            4,
            "bot_evidence_unavailable",
        ),
    ];
    for (args, path, query, status, exit, code) in cases {
        let cli = failure(server.cli(args), *exit, code);
        let (http_status, http) = server.http(path, query, &server.bearer()).await;
        assert_eq!(http_status.as_u16(), *status);
        assert_eq!(cli["error"]["code"], http["error"]["code"]);
        assert!(
            cli["error"]["message"]
                .as_str()
                .unwrap()
                .ends_with(http["error"]["message"].as_str().unwrap())
        );
    }

    let numeric_cases: &[NumericCase<'_>] = &[
        ((&["bots", "list"], "/api/bots", &[]), "--page", "page"),
        (
            (&["bots", "list"], "/api/bots", &[]),
            "--per-page",
            "per_page",
        ),
        (
            (
                &["bots", "logs", "active", "--path", LOG_PATH],
                "/api/bots/active/logs",
                &[("path", LOG_PATH)],
            ),
            "--tail-lines",
            "tail_lines",
        ),
        (
            (
                &["bots", "logs", "active", "--path", LOG_PATH],
                "/api/bots/active/logs",
                &[("path", LOG_PATH)],
            ),
            "--max-bytes",
            "max_bytes",
        ),
        (
            (
                &["bots", "logs", "active", "--path", LOG_PATH],
                "/api/bots/active/logs",
                &[("path", LOG_PATH)],
            ),
            "--since-unix-ms",
            "since_unix_ms",
        ),
        (
            (
                &["bots", "logs", "active", "--path", LOG_PATH],
                "/api/bots/active/logs",
                &[("path", LOG_PATH)],
            ),
            "--until-unix-ms",
            "until_unix_ms",
        ),
        (
            (
                &["bots", "diagnose", "active", "--to", &to],
                "/api/bots/active/diagnose",
                &[("to", &to)],
            ),
            "--from",
            "from",
        ),
        (
            (
                &["bots", "diagnose", "active", "--from", &from],
                "/api/bots/active/diagnose",
                &[("from", &from)],
            ),
            "--to",
            "to",
        ),
        (
            (
                &["bots", "diagnose", "active", "--from", &from, "--to", &to],
                "/api/bots/active/diagnose",
                &[("from", &from), ("to", &to)],
            ),
            "--limit",
            "limit",
        ),
    ];
    for ((args, path, query), flag, key) in numeric_cases {
        for value in ["18446744073709551616", "-1"] {
            let mut args = args.to_vec();
            args.extend([flag, value]);
            let cli = failure(server.cli(&args), 1, "invalid_query");
            let mut query = query.to_vec();
            query.push((key, value));
            let (status, http) = server.http(path, &query, &server.bearer()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert_eq!(cli["error"]["code"], http["error"]["code"]);
        }
    }
}

#[tokio::test]
async fn bots_stdout_contains_only_results_and_never_service_credentials() {
    let server = Server::start().await;
    let token_denied = failure(
        server.cli(&["bots", "logs", "active", "--path", "credential.token"]),
        1,
        "invalid_path",
    );
    assert!(token_denied["data"].is_null());
    for id in [
        "../session",
        "active?path=credential.token",
        "active/logs",
        "",
    ] {
        failure(server.cli(&["bots", "show", id]), 1, "invalid_query");
    }
    success(server.cli(&["bots", "show", "active"]));
    success(server.cli(&["bots", "logs", "active", "--path", LOG_PATH]));
}
