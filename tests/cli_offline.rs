//! CLI paths that must fail or succeed without a live service.
//! All filesystem and credential side effects stay in a temporary directory.

#[path = "cli_support/mod.rs"]
mod support;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
};
use support::{Isolated, closed_port, json_error, json_stdout, stderr, stdout};

fn message_contains(output: &std::process::Output, needle: &str) {
    let text = format!("{}{}", stdout(output), stderr(output));
    assert!(
        text.contains(needle),
        "missing {needle} in stdout={} stderr={}",
        stdout(output),
        stderr(output)
    );
}

#[test]
fn update_and_mcp_fail_closed_without_contacting_a_service() {
    let isolated = Isolated::new();
    for args in [
        vec!["update", "--check"],
        vec!["update", "--version", "0.0.0"],
        vec!["mcp"],
    ] {
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}\n{}",
            stderr(&output)
        );
        assert!(stdout(&output).is_empty(), "{}", stdout(&output));
        assert!(stderr(&output).starts_with("error:"), "{args:?}");
    }
    message_contains(&isolated.run(&["update", "--check"]), "npm-installed");
    message_contains(&isolated.run(&["mcp"]), "disabled");

    let updated = isolated.run(&["--json", "update", "--check"]);
    let error = json_error(&updated);
    assert_eq!(error["error"]["code"], "operation_failed");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("npm-installed")
    );

    let mcp = isolated.run(&["--json", "mcp"]);
    let error = json_error(&mcp);
    assert_eq!(error["error"]["code"], "operation_failed");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("disabled")
    );
}

#[test]
fn remote_and_malformed_server_urls_never_leave_the_process() {
    let isolated = Isolated::new();
    for server in [
        "http://example.com",
        "http://localhost:9",
        "https://127.0.0.1:9",
        "http://127.0.0.1:9/api",
        "http://user@127.0.0.1:9",
        "not a url",
    ] {
        let output = isolated.run(&["--json", "--server", server, "health"]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{server}\n{}",
            stderr(&output)
        );
        let error = json_error(&output);
        assert_eq!(error["error"]["code"], "operation_failed");
        let message = error["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("loopback")
                || message.contains("http")
                || message.contains("invalid server URL")
                || message.contains("scheme"),
            "{server}: {message}"
        );
    }
}

#[test]
fn serve_rejects_unsafe_bind_and_invalid_intervals_before_creating_a_token() {
    let isolated = Isolated::new();
    let public = isolated.run(&[
        "--json",
        "serve",
        "--bind",
        "0.0.0.0:9",
        "--data-dir",
        isolated.data.to_str().unwrap(),
        "--token-file",
        isolated.token.to_str().unwrap(),
    ]);
    assert_eq!(public.status.code(), Some(1), "{}", stderr(&public));
    assert!(
        json_error(&public)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("loopback")
    );
    assert!(!isolated.token.exists(), "public bind created a token");

    let interval = isolated.run(&[
        "--json",
        "serve",
        "--bind",
        "127.0.0.1:0",
        "--sample-interval-ms",
        "1",
        "--token-file",
        isolated.token.to_str().unwrap(),
    ]);
    assert_eq!(interval.status.code(), Some(1), "{}", stderr(&interval));
    assert!(
        json_error(&interval)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("sample interval")
    );
    assert!(!isolated.token.exists());

    let origin = isolated.run(&[
        "serve",
        "--bind",
        "127.0.0.1:0",
        "--web-origin",
        "ftp://files.example",
        "--token-file",
        isolated.token.to_str().unwrap(),
    ]);
    assert_eq!(origin.status.code(), Some(1), "{}", stderr(&origin));
    message_contains(&origin, "web origin");
    assert!(!isolated.token.exists());

    let cache = isolated.run(&[
        "--json",
        "serve",
        "--bind",
        "127.0.0.1:0",
        "--max-cached-processes",
        "0",
        "--token-file",
        isolated.token.to_str().unwrap(),
    ]);
    assert_eq!(cache.status.code(), Some(1));
    assert!(
        json_error(&cache)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("process cache")
    );
}

#[test]
fn client_commands_report_a_down_server_and_a_missing_token() {
    let isolated = Isolated::new();
    let missing = isolated.run(&[
        "--json",
        "--server",
        "http://127.0.0.1:9",
        "--token-file",
        isolated.token.to_str().unwrap(),
        "system",
        "current",
    ]);
    assert_eq!(missing.status.code(), Some(1), "{}", stderr(&missing));
    assert!(
        json_error(&missing)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cannot read token file")
    );

    bot_vm_ops::auth::load_or_create_token(&isolated.token).unwrap();
    let port = closed_port();
    let server = format!("http://127.0.0.1:{port}");
    let token = isolated.token.to_str().unwrap();
    for args in [
        vec!["health"],
        vec!["system", "current"],
        vec!["processes", "list", "--limit", "1"],
        vec!["audit", "query", "--from", "1", "--to", "2"],
    ] {
        let mut full = vec!["--json", "--server", server.as_str(), "--token-file", token];
        full.extend(args.iter().copied());
        let output = isolated.run(&full);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?}\n{}",
            stderr(&output)
        );
        let error = json_error(&output);
        assert_eq!(error["error"]["code"], "operation_failed");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains("cannot reach service"),
            "{args:?}: {}",
            error["error"]["message"]
        );
    }
}

#[test]
fn history_and_audit_filters_fail_before_a_request() {
    let isolated = Isolated::new();
    bot_vm_ops::auth::load_or_create_token(&isolated.token).unwrap();
    let now = bot_vm_ops::model::unix_ms().to_string();
    let earlier = (bot_vm_ops::model::unix_ms() - 1_000).to_string();
    let server = format!("http://127.0.0.1:{}", closed_port());
    let token = isolated.token.to_str().unwrap();

    let mut cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["history", "query", "--from", &now, "--to", &earlier],
            "earlier",
        ),
        (
            vec![
                "history", "query", "--from", &earlier, "--to", &now, "--object", "process",
                "--pid", "1",
            ],
            "start_time_unix_seconds",
        ),
        (
            vec![
                "history",
                "query",
                "--from",
                &earlier,
                "--to",
                &now,
                "--object",
                "disk",
                "--device-id",
                "zz",
            ],
            "16-character",
        ),
        (
            vec!["audit", "query", "--from", &now, "--to", &earlier],
            "from must not be greater than to",
        ),
        (
            vec![
                "audit",
                "query",
                "--from",
                &earlier,
                "--to",
                &now,
                "--operation",
                "explode",
            ],
            "supported audit operation",
        ),
        (
            vec![
                "audit",
                "query",
                "--from",
                &earlier,
                "--to",
                &now,
                "--outcome",
                "exploded",
            ],
            "supported audit result",
        ),
    ];
    for (args, needle) in &mut cases {
        let mut full = vec!["--json", "--server", server.as_str(), "--token-file", token];
        full.append(args);
        let output = isolated.run(&full);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{full:?}\n{}",
            stderr(&output)
        );
        let error = json_error(&output);
        assert_eq!(error["error"]["code"], "operation_failed");
        assert!(
            error["error"]["message"]
                .as_str()
                .unwrap()
                .contains(*needle),
            "{full:?}: {}",
            error["error"]["message"]
        );
    }
}

fn warnings_only(output: &std::process::Output) {
    for line in stderr(output).lines() {
        if line.is_empty() {
            continue;
        }
        assert!(
            line.starts_with("warning:"),
            "unexpected stderr: {}",
            stderr(output)
        );
    }
}

/// `roots` never calls the service and must work before `serve` has created a
/// token file.
#[test]
fn roots_list_does_not_require_a_token_file() {
    let isolated = Isolated::new();
    assert!(!isolated.token.exists());
    let output = isolated.run(&["roots", "list"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("No authorized roots"));
    let listed = isolated.run(&["--json", "roots", "list"]);
    assert_eq!(listed.status.code(), Some(0), "{}", stderr(&listed));
    let listed = json_stdout(&listed);
    assert_eq!(listed["data"]["roots"].as_array().unwrap().len(), 0);
}

#[test]
fn roots_round_trip_rejects_escape_symlink_and_system_paths() {
    let isolated = Isolated::new();
    bot_vm_ops::auth::load_or_create_token(&isolated.config.join("token")).unwrap();
    let empty = isolated.run(&["roots", "list"]);
    assert_eq!(empty.status.code(), Some(0), "{}", stderr(&empty));
    assert!(stdout(&empty).contains("No authorized roots"));
    let listed = isolated.run(&["--json", "roots", "list"]);
    let listed = json_stdout(&listed);
    assert_eq!(listed["data"]["roots"].as_array().unwrap().len(), 0);

    let directory = isolated.root().join("authorized");
    fs::create_dir(&directory).unwrap();
    let directory = directory.canonicalize().unwrap();
    let added = isolated.run(&[
        "--json",
        "roots",
        "add",
        directory.to_str().unwrap(),
        "--mode",
        "ro",
        "--purpose",
        "files",
        "--label",
        "cli-test",
    ]);
    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));
    warnings_only(&added);
    let added = json_stdout(&added);
    assert_eq!(added["data"]["roots"][0]["mode"], "ro");
    assert_eq!(added["data"]["roots"][0]["label"], "cli-test");
    assert_eq!(added["data"]["roots"][0]["added_by"], "cli");
    assert!(
        added["data"]["roots"][0]["purposes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == "files")
    );
    let id = added["data"]["roots"][0]["id"].as_str().unwrap().to_owned();
    let roots_file = isolated.config.join("roots.json");
    let mode = fs::metadata(&roots_file).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "roots.json mode {mode:o}");

    let human = isolated.run(&["roots", "list"]);
    assert!(stdout(&human).contains(directory.to_str().unwrap()));
    assert!(stdout(&human).contains("ro"));

    let again = isolated.run(&["--json", "roots", "add", directory.to_str().unwrap()]);
    assert_eq!(again.status.code(), Some(1), "{}", stderr(&again));
    assert!(
        json_error(&again)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("duplicate")
    );

    let link = isolated.root().join("linked");
    symlink(&directory, &link).unwrap();
    for (path, needle) in [
        (link.to_str().unwrap(), "symlink"),
        ("relative-dir", "absolute"),
        ("/etc", "system directory"),
        (
            isolated.root().join("missing").to_str().unwrap(),
            "does not exist",
        ),
    ] {
        let output = isolated.run(&["--json", "roots", "add", path]);
        assert_eq!(output.status.code(), Some(1), "{path}\n{}", stderr(&output));
        assert!(
            json_error(&output)["error"]["message"]
                .as_str()
                .unwrap()
                .contains(needle),
            "{path}: {}",
            stderr(&output)
        );
    }
    let file = isolated.root().join("not-a-dir");
    fs::write(&file, b"x").unwrap();
    let output = isolated.run(&["--json", "roots", "add", file.to_str().unwrap()]);
    assert!(
        json_error(&output)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("directory")
    );

    let dotted = format!("{}/./authorized", directory.parent().unwrap().display());
    let output = isolated.run(&["--json", "roots", "add", &dotted]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        json_error(&output)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("canonical"),
        "{}",
        stderr(&output)
    );

    let removed = isolated.run(&["--json", "roots", "remove", &id]);
    assert_eq!(removed.status.code(), Some(0), "{}", stderr(&removed));
    warnings_only(&removed);
    assert_eq!(
        json_stdout(&removed)["data"]["roots"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let missing = isolated.run(&["--json", "roots", "remove", &id]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        json_error(&missing)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("root not found")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn server_restart_without_a_saved_configuration_fails() {
    let isolated = Isolated::new();
    let output = isolated.run(&["--json", "server", "restart"]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        json_error(&output)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no saved service configuration")
    );
}

#[cfg(not(target_os = "linux"))]
#[test]
fn server_restart_without_a_saved_configuration_fails() {
    let isolated = Isolated::new();
    let output = isolated.run(&["server", "restart"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("Linux"));
}

#[test]
fn server_log_alias_on_a_stopped_instance_is_empty() {
    let isolated = Isolated::new();
    let output = isolated.run(&[
        "--json",
        "--token-file",
        isolated.token.to_str().unwrap(),
        "server",
        "logs",
        "--lines",
        "5",
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(json_stdout(&output)["data"]["text"], "");
    assert!(!isolated.data.join("server.log").exists());
}
