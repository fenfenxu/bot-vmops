//! Help, version, and clap rejection for every CLI command.
//! These tests do not start a service and do not read credentials.

#[path = "cli_support/mod.rs"]
mod support;

use support::{Isolated, stderr, stdout};

struct HelpCase {
    args: &'static [&'static str],
    needles: &'static [&'static str],
}

fn cases() -> Vec<HelpCase> {
    vec![
        HelpCase {
            args: &[],
            needles: &[
                "serve",
                "server",
                "doctor",
                "mcp",
                "health",
                "update",
                "system",
                "processes",
                "bots",
                "files",
                "history",
                "audit",
                "roots",
                "--json",
                "--server",
            ],
        },
        HelpCase {
            args: &["serve"],
            needles: &[
                "--bind",
                "--file-root",
                "--data-dir",
                "--history-db",
                "--no-grok-discovery",
                "--worker-threads",
            ],
        },
        HelpCase {
            args: &["server"],
            needles: &["start", "stop", "restart", "status", "log"],
        },
        HelpCase {
            args: &["server", "start"],
            needles: &["--bind", "--file-root"],
        },
        HelpCase {
            args: &["server", "stop"],
            needles: &["stop"],
        },
        HelpCase {
            args: &["server", "restart"],
            needles: &["restart"],
        },
        HelpCase {
            args: &["server", "status"],
            needles: &["status"],
        },
        HelpCase {
            args: &["server", "log"],
            needles: &["--lines", "--follow"],
        },
        HelpCase {
            args: &["server", "logs"],
            needles: &["server log", "--lines", "--follow"],
        },
        HelpCase {
            args: &["doctor"],
            needles: &["doctor"],
        },
        HelpCase {
            args: &["mcp"],
            needles: &["mcp"],
        },
        HelpCase {
            args: &["health"],
            needles: &["health"],
        },
        HelpCase {
            args: &["update"],
            needles: &["--check", "--version"],
        },
        HelpCase {
            args: &["system"],
            needles: &["current"],
        },
        HelpCase {
            args: &["system", "current"],
            needles: &["current"],
        },
        HelpCase {
            args: &["processes"],
            needles: &["list", "show"],
        },
        HelpCase {
            args: &["processes", "list"],
            needles: &["--sort", "--limit", "--offset", "--name"],
        },
        HelpCase {
            args: &["processes", "show"],
            needles: &["<PID>"],
        },
        HelpCase {
            args: &["bots"],
            needles: &["list", "show", "logs", "diagnose"],
        },
        HelpCase {
            args: &["bots", "list"],
            needles: &["--page", "--per-page"],
        },
        HelpCase {
            args: &["bots", "show"],
            needles: &["<BOT_ID>"],
        },
        HelpCase {
            args: &["bots", "logs"],
            needles: &["--path", "--tail-lines", "--max-bytes"],
        },
        HelpCase {
            args: &["bots", "diagnose"],
            needles: &["--from", "--to", "--limit"],
        },
        HelpCase {
            args: &["files"],
            needles: &[
                "list", "read", "mkdir", "move", "delete", "upload", "download", "write",
            ],
        },
        HelpCase {
            args: &["files", "list"],
            needles: &["[PATH]"],
        },
        HelpCase {
            args: &["files", "read"],
            needles: &["<PATH>"],
        },
        HelpCase {
            args: &["files", "mkdir"],
            needles: &["<PATH>"],
        },
        HelpCase {
            args: &["files", "move"],
            needles: &["--confirm", "<DESTINATION>"],
        },
        HelpCase {
            args: &["files", "delete"],
            needles: &["--confirm"],
        },
        HelpCase {
            args: &["files", "upload"],
            needles: &["<SOURCE>", "<PATH>"],
        },
        HelpCase {
            args: &["files", "download"],
            needles: &["<OUTPUT>"],
        },
        HelpCase {
            args: &["files", "write"],
            needles: &["--revision", "--confirm"],
        },
        HelpCase {
            args: &["history"],
            needles: &["query"],
        },
        HelpCase {
            args: &["history", "query"],
            needles: &[
                "--from",
                "--to",
                "--limit",
                "--object",
                "--resolution",
                "--device-id",
                "--pid",
            ],
        },
        HelpCase {
            args: &["audit"],
            needles: &["query"],
        },
        HelpCase {
            args: &["audit", "query"],
            needles: &["--from", "--to", "--cursor", "--operation", "--outcome"],
        },
        HelpCase {
            args: &["roots"],
            needles: &["list", "add", "remove"],
        },
        HelpCase {
            args: &["roots", "list"],
            needles: &["list"],
        },
        HelpCase {
            args: &["roots", "add"],
            needles: &["--mode", "--purpose", "--label"],
        },
        HelpCase {
            args: &["roots", "remove"],
            needles: &["<ID>"],
        },
    ]
}

#[test]
fn every_command_help_renders_and_exits_zero() {
    let isolated = Isolated::new();
    for case in cases() {
        let mut args = case.args.to_vec();
        args.push("--help");
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "help {:?}\n{}",
            case.args,
            stderr(&output)
        );
        assert!(
            stderr(&output).is_empty(),
            "help {:?} wrote stderr {}",
            case.args,
            stderr(&output)
        );
        let text = stdout(&output);
        assert!(
            text.contains("Usage:"),
            "help {:?} missing usage:\n{text}",
            case.args
        );
        for needle in case.needles {
            assert!(
                text.contains(needle),
                "help {:?} missing {needle}:\n{text}",
                case.args
            );
        }
    }
}

#[test]
fn root_version_prints_the_package_version() {
    let isolated = Isolated::new();
    let output = isolated.run(&["--version"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output).trim(),
        format!("bot-vm-ops {}", env!("CARGO_PKG_VERSION"))
    );
    assert!(stderr(&output).is_empty());
}

#[test]
fn subcommand_version_is_rejected_and_still_prints_usage() {
    let isolated = Isolated::new();
    for case in cases() {
        if case.args.is_empty() || case.args == ["update"] {
            continue;
        }
        let mut args = case.args.to_vec();
        args.push("--version");
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "version {:?}\n{}",
            case.args,
            stderr(&output)
        );
        let text = stderr(&output);
        assert!(
            text.contains("unexpected argument '--version'"),
            "version {:?}: {text}",
            case.args
        );
        assert!(text.contains("Usage:"), "version {:?}: {text}", case.args);
        assert!(stdout(&output).is_empty(), "{}", stdout(&output));
    }
    let update = isolated.run(&["update", "--version"]);
    assert_eq!(update.status.code(), Some(2), "{}", stderr(&update));
    assert!(
        stderr(&update).contains("value is required") && stderr(&update).contains("--version"),
        "{}",
        stderr(&update)
    );
}

#[test]
fn unknown_commands_exit_2_with_the_rejected_name() {
    let isolated = Isolated::new();
    for args in [
        vec!["nosuch"],
        vec!["files", "nosuch"],
        vec!["server", "nosuch"],
        vec!["bots", "nosuch"],
        vec!["processes", "nosuch"],
        vec!["roots", "nosuch"],
    ] {
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}\n{}",
            stderr(&output)
        );
        let text = stderr(&output);
        assert!(
            text.contains("unrecognized subcommand") && text.contains(args.last().unwrap()),
            "{args:?}: {text}"
        );
        assert!(text.contains("Usage:"), "{args:?}: {text}");
        assert!(stdout(&output).is_empty(), "{}", stdout(&output));
    }
}

#[test]
fn missing_required_arguments_exit_2() {
    let isolated = Isolated::new();
    for args in [
        vec!["files"],
        vec!["server"],
        vec!["processes"],
        vec!["bots"],
        vec!["history"],
        vec!["audit"],
        vec!["roots"],
        vec!["system"],
        vec!["files", "read"],
        vec!["files", "mkdir"],
        vec!["files", "move", "only-one"],
        vec!["files", "delete"],
        vec!["files", "upload", "only-source"],
        vec!["files", "download", "only-path"],
        vec!["files", "write", "path"],
        vec!["history", "query"],
        vec!["history", "query", "--from", "1"],
        vec!["audit", "query"],
        vec!["audit", "query", "--from", "1"],
        vec!["bots", "show"],
        vec!["bots", "logs", "bot"],
        vec!["bots", "diagnose", "bot"],
        vec!["processes", "show"],
        vec!["roots", "add"],
        vec!["roots", "remove"],
    ] {
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}\n{}",
            stderr(&output)
        );
        let text = stderr(&output);
        assert!(
            text.contains("Usage:")
                && (text.contains("required")
                    || text.contains("unexpected")
                    || text.contains("Commands:")),
            "{args:?}: {text}"
        );
        assert!(
            stdout(&output).is_empty(),
            "{args:?} stdout {}",
            stdout(&output)
        );
    }
}

#[test]
fn invalid_flag_values_exit_2() {
    let isolated = Isolated::new();
    for args in [
        vec!["processes", "list", "--limit", "0"],
        vec!["processes", "list", "--limit", "501"],
        vec!["processes", "list", "--offset", "100001"],
        vec!["processes", "list", "--sort", "disk"],
        vec!["processes", "show", "0"],
        vec!["processes", "show", "abc"],
        vec![
            "history", "query", "--from", "1", "--to", "2", "--limit", "0",
        ],
        vec![
            "history", "query", "--from", "1", "--to", "2", "--limit", "2001",
        ],
        vec!["audit", "query", "--from", "1", "--to", "2", "--limit", "0"],
        vec![
            "audit", "query", "--from", "1", "--to", "2", "--limit", "201",
        ],
        vec![
            "audit", "query", "--from", "1", "--to", "2", "--cursor", "0",
        ],
        vec!["server", "log", "--lines", "0"],
        vec!["server", "logs", "--lines", "1001"],
        vec!["serve", "--history-retention-days", "0"],
        vec!["serve", "--history-retention-days", "366"],
        vec!["serve", "--worker-threads", "0"],
        vec!["serve", "--worker-threads", "9"],
        vec!["serve", "--max-stream-connections", "0"],
        vec!["serve", "--max-stream-connections", "257"],
        vec!["serve", "--bind", "not-a-socket"],
        vec!["roots", "add", "/tmp", "--mode", "maybe"],
        vec!["roots", "add", "/tmp", "--purpose", "secrets"],
        vec!["update", "--nope"],
    ] {
        let output = isolated.run(&args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}\n{}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("error:"),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(stdout(&output).is_empty(), "{}", stdout(&output));
    }
}
