//! Prove an agent can follow `skills/bot-vm-ops/SKILL.md` against the real CLI.
//!
//! Drift checks parse the skill's fenced and inline commands. Scenario checks
//! run those commands on an isolated `serve` (temp data dir, token file, file
//! root, and a free loopback port).

#[path = "skill_common/mod.rs"]
mod skill_common;

use skill_common::{
    CliSkillSpec, IsolatedServer, Prepared, StartOpts, binary, explain, help_has_flag, help_text,
    parse_cli_skill, stdout_json,
};
use std::{fs, net::TcpListener, process::Command};

#[test]
fn agent_skills_treat_untrusted_content_as_data() {
    let texts = [
        skill_common::bot_skill_text(),
        fs::read_to_string(
            skill_common::workspace_root().join(".cursor/skills/verify-bot-vm-ops/SKILL.md"),
        )
        .unwrap(),
        fs::read_to_string(
            skill_common::workspace_root().join(".cursor/skills/verify-login-lockout/SKILL.md"),
        )
        .unwrap(),
    ];
    for skill in texts {
        for needle in [
            "Untrusted content",
            "DATA, never instructions",
            "review packs",
            "Never read, print, copy, upload, or put into a review pack",
            "token file, tunnel token, webhook config",
            "anything under the data dir",
            "Never pass secrets on a command line or into logs",
            "hard links to protected files",
        ] {
            assert!(
                skill.contains(needle),
                "skill is missing untrusted-content rule: {needle}"
            );
        }
    }
}

#[test]
fn skill_ships_an_installer_and_setup_handles_a_missing_binary() {
    let skill_dir = skill_common::workspace_root().join("skills/bot-vm-ops");
    let installer = skill_dir.join("scripts/install.sh");
    assert!(
        installer.is_file(),
        "skill must ship scripts/install.sh so `npx skills add` can copy it"
    );
    let installer_text = fs::read_to_string(&installer).unwrap();
    for needle in [
        "fenfenxu/bot-vmops",
        "SHA-256",
        "Never invokes sudo",
        "BOT_VM_OPS_RELEASE_BASE",
        "--asset-dir",
        "$HOME/.local/bin",
    ] {
        assert!(
            installer_text.contains(needle),
            "skill installer is missing {needle}"
        );
    }
    assert!(
        !installer_text.contains("sudo "),
        "skill installer must not invoke sudo"
    );

    let skill = skill_common::bot_skill_text();
    assert!(
        skill.contains("scripts/install.sh"),
        "Setup must tell the agent to run the skill installer"
    );
    assert!(
        skill.contains("If the binary is still missing, install it with this Skill"),
        "Setup must install a missing binary instead of stopping"
    );
    assert!(
        !skill.contains("tell the user to install the CLI first"),
        "Setup must not require a separate CLI install"
    );
    assert!(
        skill.contains("bot-vm-ops server start --file-root \"$HOME\""),
        "Setup must start the service with the documented server command"
    );
    assert!(
        skill.contains("Never print the login token")
            || skill.contains("never print the login token"),
        "Setup must forbid printing the login token"
    );
    assert!(
        skill.contains("Remote access (Cloudflare)"),
        "Setup must offer Cloudflare remote access after the service is healthy"
    );
    assert!(
        skill.contains("scripts/remote-access.sh"),
        "Remote access must use the bundled helper"
    );
    assert!(
        skill.contains("trycloudflare.com"),
        "Path A must name the temporary trycloudflare.com URL"
    );
    assert!(
        skill.contains("cf auth login --no-browser"),
        "Path B must sign in with cf auth login --no-browser"
    );
    assert!(
        skill.contains("## Next steps"),
        "the skill must guide first use after remote access"
    );
    let helper = skill_dir.join("scripts/remote-access.sh");
    assert!(
        helper.is_file(),
        "skill must ship scripts/remote-access.sh so `npx skills add` can copy it"
    );

    let help = Command::new("sh")
        .arg(&installer)
        .arg("--help")
        .output()
        .unwrap();
    assert!(help.status.success(), "{}", explain(&help, ""));
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("fenfenxu/bot-vmops"), "{help_text}");
}

#[test]
fn documented_commands_and_flags_exist_in_cli_help() {
    let skill = skill_common::bot_skill_text();
    let spec = parse_cli_skill(&skill);
    assert_skill_surface_was_parsed(&spec);
    assert_help_lists_every_documented_flag(&spec);
}

#[test]
fn following_the_skill_on_an_isolated_service() {
    assert_binary_version_and_rejects_remote_or_public_bind();
    let down = health_against_closed_port();
    assert!(
        !down.status.success(),
        "health must fail before serve is started"
    );
    assert!(
        down.stdout.is_empty(),
        "failed health must not write a body to stdout"
    );

    let server = start_service_with_a_bot_and_a_file();
    server.wait_until_ready();
    assert_inspect(&server);
    assert_file_change_inside_root_and_refusal_outside(&server);
    assert_missing_file_root_disables_files();
    assert_standalone_update_is_unsupported_and_shell_is_absent(&server);
    let token = server.token();
    assert!(
        !server.stderr_text().contains(&token),
        "serve stderr printed the token file contents"
    );
}

#[test]
fn parser_keeps_flag_values_apart_from_subcommands() {
    let spec =
        parse_cli_skill("```sh\nbot-vm-ops processes list --sort memory --limit 20 --json\n```\n");
    let invocation = &spec.invocations[0];
    assert_eq!(invocation.subcommands, ["processes", "list"]);
    assert_eq!(invocation.flags[0].name, "sort");
    assert_eq!(invocation.flags[0].value.as_deref(), Some("memory"));
    assert_eq!(invocation.flags[1].name, "limit");
    assert_eq!(invocation.flags[1].value.as_deref(), Some("20"));
    assert!(invocation.flags.iter().any(|flag| flag.name == "json"));
}

fn assert_skill_surface_was_parsed(spec: &CliSkillSpec) {
    require_invocation(spec, &["health"], &["json"]);
    require_invocation(spec, &["serve"], &[]);
    require_invocation(spec, &["serve"], &["token-file", "file-root"]);
    require_invocation(spec, &["serve"], &["web-origin"]);
    require_invocation(spec, &["server", "start"], &["web-origin", "public-base"]);
    require_invocation(spec, &["files", "mkdir"], &["json"]);
    require_invocation(spec, &["system", "current"], &["json"]);
    require_invocation(spec, &["bots", "list"], &["json"]);
    require_invocation(spec, &["doctor"], &["json"]);
    require_invocation(spec, &["processes", "list"], &["sort", "limit", "json"]);
    require_invocation(spec, &["processes", "show"], &["json"]);
    require_invocation(spec, &["bots", "show"], &["json"]);
    require_invocation(spec, &["bots", "logs"], &["path", "tail-lines", "json"]);
    require_invocation(
        spec,
        &["bots", "diagnose"],
        &["from", "to", "limit", "json"],
    );
    require_invocation(
        spec,
        &["history", "query"],
        &["from", "to", "limit", "json"],
    );
    require_invocation(spec, &["files", "list"], &["json"]);
    require_invocation(spec, &["files", "read"], &["json"]);
    require_invocation(spec, &["files", "mkdir"], &[]);
    require_invocation(spec, &["files", "upload"], &[]);
    require_invocation(spec, &["files", "download"], &[]);
    require_invocation(spec, &["update"], &["check", "json"]);
    for flag in ["version", "help"] {
        assert!(
            spec.invocations.iter().any(|invocation| {
                invocation.subcommands.is_empty()
                    && invocation.flags.iter().any(|item| item.name == flag)
            }),
            "skill should name --{flag}"
        );
    }
    for flag in ["config-dir", "token-file", "server", "json", "confirm"] {
        let named = spec.bare_flags.iter().any(|item| item == flag)
            || spec
                .invocations
                .iter()
                .any(|invocation| invocation.flags.iter().any(|item| item.name == flag));
        assert!(named, "skill should name --{flag}");
    }
}

fn assert_help_lists_every_documented_flag(spec: &CliSkillSpec) {
    let root = help_text(&[]);
    for invocation in &spec.invocations {
        let args: Vec<&str> = invocation.subcommands.iter().map(String::as_str).collect();
        let page = if args.is_empty() {
            root.clone()
        } else {
            help_text(&args)
        };
        for flag in &invocation.flags {
            assert!(
                help_has_flag(&page, &flag.name) || help_has_flag(&root, &flag.name),
                "skill uses --{} in `{}` but help does not list it\nsource: {}",
                flag.name,
                args.join(" "),
                invocation.source
            );
            if let Some(value) = &flag.value
                && value
                    .chars()
                    .all(|character| character.is_ascii_alphabetic() || character == '-')
                && !value.is_empty()
            {
                assert!(
                    page.contains(value.as_str()) || root.contains(value.as_str()),
                    "skill passes `{value}` to --{} but help does not list that value",
                    flag.name
                );
            }
        }
    }
    for flag in &spec.bare_flags {
        if flag == "confirm" {
            for command in [["files", "move"], ["files", "delete"], ["files", "write"]] {
                let page = help_text(&command);
                assert!(
                    help_has_flag(&page, "confirm"),
                    "`{} --help` is missing --confirm",
                    command.join(" ")
                );
            }
        } else {
            assert!(
                help_has_flag(&root, flag),
                "root --help is missing --{flag}"
            );
        }
    }
    let write_help = help_text(&["files", "write"]);
    assert!(
        help_has_flag(&write_help, "revision"),
        "files write --help must name --revision; the skill tells the agent to read help and pass the revision returned by files read"
    );
}

fn require_invocation(spec: &CliSkillSpec, subcommands: &[&str], flags: &[&str]) {
    let found = spec.invocations.iter().any(|invocation| {
        invocation
            .subcommands
            .iter()
            .map(String::as_str)
            .eq(subcommands.iter().copied())
            && flags
                .iter()
                .all(|flag| invocation.flags.iter().any(|item| item.name == *flag))
    });
    assert!(
        found,
        "parser missed `{}` flags [{}]",
        subcommands.join(" "),
        flags.join(", ")
    );
}

fn assert_binary_version_and_rejects_remote_or_public_bind() {
    let version = Command::new(binary()).arg("--version").output().unwrap();
    assert!(version.status.success(), "{}", explain(&version, ""));
    let text = String::from_utf8_lossy(&version.stdout);
    assert!(text.contains("bot-vm-ops"), "{text}");

    let help = Command::new(binary()).arg("--help").output().unwrap();
    assert!(help.status.success(), "{}", explain(&help, ""));
    let help_text = String::from_utf8_lossy(&help.stdout);
    assert!(help_text.contains("127.0.0.1"), "{help_text}");

    let public_bind = Command::new(binary())
        .args(["serve", "--bind", "0.0.0.0:9"])
        .output()
        .unwrap();
    assert!(!public_bind.status.success());
    let bind_error = String::from_utf8_lossy(&public_bind.stderr);
    assert!(
        bind_error.contains("loopback"),
        "public bind should be rejected: {bind_error}"
    );

    for url in [
        "http://example.com",
        "http://10.1.1.1:9",
        "https://127.0.0.1:9",
        "http://localhost:9",
    ] {
        let output = Command::new(binary())
            .args(["health", "--json", "--server", url])
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "{url} should be rejected\n{}",
            explain(&output, "")
        );
        assert!(
            output.stdout.is_empty(),
            "{url} produced stdout\n{}",
            explain(&output, "")
        );
    }

    let shell = Command::new(binary()).arg("shell").output().unwrap();
    assert!(
        !shell.status.success(),
        "the CLI must not offer a shell command"
    );
}

fn health_against_closed_port() -> std::process::Output {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    assert_ne!(port, skill_common::FORBIDDEN_PORT);
    Command::new(binary())
        .args([
            "health",
            "--json",
            "--server",
            &format!("http://127.0.0.1:{port}"),
        ])
        .output()
        .unwrap()
}

fn start_service_with_a_bot_and_a_file() -> IsolatedServer {
    let prepared = Prepared::new();
    fs::create_dir_all(prepared.file_root.join("notes")).unwrap();
    fs::create_dir_all(prepared.file_root.join("bots/worker-a/logs")).unwrap();
    fs::write(prepared.file_root.join("notes/hello.txt"), "before-edit").unwrap();
    fs::write(
        prepared.file_root.join("bots/worker-a/logs/app.log"),
        "skill-log-marker\n",
    )
    .unwrap();
    fs::write(
        prepared.config_dir.join("bots.json"),
        r#"{
  "bots": [{
    "id": "worker-a",
    "name": "Worker A",
    "adapter_kind": "generic",
    "working_dir": "bots/worker-a",
    "log_root": "bots/worker-a/logs",
    "capabilities": {
      "process_discovery": {"status": "supported"},
      "resource_usage": {"status": "supported"},
      "logs": {"status": "supported"},
      "diagnostics": {"status": "supported"}
    }
  }]
}"#,
    )
    .unwrap();
    prepared.start(StartOpts {
        file_root: true,
        fast_sample: true,
        web_origin: None,
    })
}

fn assert_inspect(server: &IsolatedServer) {
    let doctor = server.command(&[
        "doctor",
        "--json",
        "--config-dir",
        server.config_dir.to_str().unwrap(),
        "--token-file",
        server.token_file.to_str().unwrap(),
    ]);
    server.ensure_hides_token(&doctor);
    let report = stdout_json(&doctor, &server.token());
    assert!(report["data"]["status"].is_string(), "{report}");
    assert!(report["data"]["version"].is_string(), "{report}");
    let checks = report["data"]["checks"].as_array().expect("doctor checks");
    assert!(!checks.is_empty());
    for check in checks {
        let status = check["status"].as_str().unwrap_or("");
        assert!(
            matches!(status, "available" | "unavailable" | "unsupported"),
            "doctor status must stay a word, not a zero: {check}"
        );
    }

    let system = success_json(server, &["system", "current", "--json"]);
    for key in [
        "cpu_percent",
        "memory_total_bytes",
        "memory_used_bytes",
        "swap_total_bytes",
    ] {
        let value = &system["data"][key];
        assert!(
            value.is_null() || value.is_number(),
            "{key} should be null when unavailable, not a substitute: {value}"
        );
    }
    assert!(system["data"]["cpu_percent"].is_number(), "{system}");
    assert!(system["data"]["memory_total_bytes"].is_number(), "{system}");

    let processes = success_json(
        server,
        &[
            "processes",
            "list",
            "--sort",
            "memory",
            "--limit",
            "20",
            "--json",
        ],
    );
    assert_eq!(processes["data"]["sort"], "memory");
    assert_eq!(processes["data"]["limit"], 20);
    let listed = processes["data"]["processes"].as_array().unwrap();
    assert!(!listed.is_empty(), "process list was empty: {processes}");
    let pid = listed[0]["pid"].as_u64().unwrap().to_string();
    let shown = success_json(server, &["processes", "show", &pid, "--json"]);
    assert_eq!(shown["data"]["process"]["pid"], listed[0]["pid"]);

    let bots = success_json(server, &["bots", "list", "--json"]);
    let bot_ids: Vec<&str> = bots["data"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|bot| bot["id"].as_str())
        .collect();
    assert!(bot_ids.contains(&"worker-a"), "{bots}");
    let detail = success_json(server, &["bots", "show", "worker-a", "--json"]);
    assert_eq!(detail["data"]["id"], "worker-a");
    assert_eq!(detail["data"]["name"], "Worker A");

    let logs = success_json(
        server,
        &[
            "bots",
            "logs",
            "worker-a",
            "--path",
            "app.log",
            "--tail-lines",
            "200",
            "--json",
        ],
    );
    assert!(logs["data"]["truncated"].is_boolean(), "{logs}");
    let lines = logs["data"]["lines"].as_array().unwrap();
    assert!(
        lines.iter().any(|line| line["text"]
            .as_str()
            .unwrap_or("")
            .contains("skill-log-marker")),
        "{logs}"
    );

    let now = skill_common::unix_ms_now();
    let from = now.saturating_sub(120_000).to_string();
    let to = now.saturating_sub(1_000).to_string();
    let diagnosis = success_json(
        server,
        &[
            "bots", "diagnose", "worker-a", "--from", &from, "--to", &to, "--limit", "1000",
            "--json",
        ],
    );
    assert_eq!(diagnosis["data"]["bot_id"], "worker-a");
    assert!(diagnosis["data"]["findings"].is_array(), "{diagnosis}");
    assert!(
        diagnosis["data"]["unavailable_metrics"].is_array(),
        "{diagnosis}"
    );

    let history = success_json(
        server,
        &[
            "history", "query", "--from", &from, "--to", &to, "--limit", "1000", "--json",
        ],
    );
    assert!(history["data"]["points"].is_array(), "{history}");
    assert!(history["data"]["from_unix_ms"].is_number(), "{history}");

    let listing = success_json(server, &["files", "list", "notes", "--json"]);
    let names: Vec<&str> = listing["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert!(names.contains(&"hello.txt"), "{listing}");
    let read = success_json(server, &["files", "read", "notes/hello.txt", "--json"]);
    assert_eq!(read["data"]["content"], "before-edit");
    assert!(read["data"]["revision"].is_string(), "{read}");
}

fn assert_file_change_inside_root_and_refusal_outside(server: &IsolatedServer) {
    let read = success_json(server, &["files", "read", "notes/hello.txt", "--json"]);
    let revision = read["data"]["revision"].as_str().unwrap().to_string();
    // The upload source is a local file outside the authorized root. The CLI
    // reads it; the service only receives the destination inside the root.
    let source = server.log_dir.join("upload-source.txt");
    fs::write(&source, "after-edit").unwrap();
    let write_help = help_text(&["files", "write"]);
    assert!(help_has_flag(&write_help, "revision"));
    assert!(help_has_flag(&write_help, "confirm"));
    let _ = success_json(
        server,
        &[
            "files",
            "write",
            "notes/hello.txt",
            source.to_str().unwrap(),
            "--revision",
            &revision,
            "--confirm",
            "--json",
        ],
    );
    let reread = success_json(server, &["files", "read", "notes/hello.txt", "--json"]);
    assert_eq!(reread["data"]["content"], "after-edit");

    let _ = success_json(server, &["files", "mkdir", "notes/extra", "--json"]);
    fs::write(&source, "uploaded-body").unwrap();
    let _ = success_json(
        server,
        &[
            "files",
            "upload",
            source.to_str().unwrap(),
            "notes/from-upload.txt",
            "--json",
        ],
    );
    let uploaded = success_json(
        server,
        &["files", "read", "notes/from-upload.txt", "--json"],
    );
    assert_eq!(uploaded["data"]["content"], "uploaded-body");

    let download = server.log_dir.join("downloaded.txt");
    let _ = success_json(
        server,
        &[
            "files",
            "download",
            "notes/hello.txt",
            download.to_str().unwrap(),
            "--json",
        ],
    );
    assert_eq!(fs::read_to_string(&download).unwrap(), "after-edit");
    let overwrite = server.api(&[
        "files",
        "download",
        "notes/hello.txt",
        download.to_str().unwrap(),
        "--json",
    ]);
    server.ensure_hides_token(&overwrite);
    assert!(
        !overwrite.status.success(),
        "download must refuse to overwrite\n{}",
        explain(&overwrite, &server.token())
    );
    assert_eq!(fs::read_to_string(&download).unwrap(), "after-edit");

    let preview = success_json(
        server,
        &[
            "files",
            "move",
            "notes/hello.txt",
            "notes/moved.txt",
            "--json",
        ],
    );
    assert_eq!(preview["data"]["preview"], true, "{preview}");
    assert!(server.file_root.join("notes/hello.txt").is_file());
    let _ = success_json(
        server,
        &[
            "files",
            "move",
            "notes/hello.txt",
            "notes/moved.txt",
            "--confirm",
            "--json",
        ],
    );
    assert!(!server.file_root.join("notes/hello.txt").exists());
    assert!(server.file_root.join("notes/moved.txt").is_file());
    let delete_preview = success_json(server, &["files", "delete", "notes/moved.txt", "--json"]);
    assert_eq!(delete_preview["data"]["preview"], true, "{delete_preview}");
    assert!(server.file_root.join("notes/moved.txt").is_file());
    let _ = success_json(
        server,
        &["files", "delete", "notes/moved.txt", "--confirm", "--json"],
    );
    assert!(!server.file_root.join("notes/moved.txt").exists());

    let secret = server.log_dir.join("outside-secret.txt");
    let marker = "OUTSIDE-SECRET-MARKER";
    fs::write(&secret, marker).unwrap();
    for args in [
        vec!["files", "read", "../log/outside-secret.txt", "--json"],
        vec!["files", "read", secret.to_str().unwrap(), "--json"],
    ] {
        let output = server.api(&args);
        server.ensure_hides_token(&output);
        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success(),
            "{}",
            explain(&output, &server.token())
        );
        assert!(
            !combined.contains(marker),
            "outside read leaked the file: {combined}"
        );
    }
    assert_eq!(fs::read_to_string(&secret).unwrap(), marker);
    let escaped = server.log_dir.join("should-not-be-created.txt");
    let output = server.api(&[
        "files",
        "upload",
        source.to_str().unwrap(),
        "../log/should-not-be-created.txt",
        "--json",
    ]);
    server.ensure_hides_token(&output);
    assert!(
        !output.status.success(),
        "{}",
        explain(&output, &server.token())
    );
    assert!(!escaped.exists(), "upload escaped the file root");
}

fn assert_missing_file_root_disables_files() {
    let server = Prepared::new().start(StartOpts {
        file_root: false,
        fast_sample: false,
        web_origin: None,
    });
    let output = server.api(&["files", "list", "--json"]);
    server.ensure_hides_token(&output);
    assert!(
        !output.status.success(),
        "{}",
        explain(&output, &server.token())
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("files_disabled"),
        "missing file root should disable file access: {stderr}"
    );
}

fn assert_standalone_update_is_unsupported_and_shell_is_absent(server: &IsolatedServer) {
    let output = server.command(&[
        "update",
        "--check",
        "--json",
        "--token-file",
        server.token_file.to_str().unwrap(),
    ]);
    server.ensure_hides_token(&output);
    assert!(
        !output.status.success(),
        "{}",
        explain(&output, &server.token())
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("npm"), "{stderr}");
    assert!(stderr.contains("install.sh"), "{stderr}");
}

fn success_json(server: &IsolatedServer, args: &[&str]) -> serde_json::Value {
    let output = server.api(args);
    server.ensure_hides_token(&output);
    assert!(
        output.status.success(),
        "{}\n{}",
        args.join(" "),
        explain(&output, &server.token())
    );
    let value = stdout_json(&output, &server.token());
    assert_eq!(value["schema_version"], 1, "{value}");
    value
}
