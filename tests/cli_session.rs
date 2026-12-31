//! Live CLI sessions against an isolated `serve` child.
//! The child uses an ephemeral loopback port and a temporary data directory.

#[path = "cli_support/mod.rs"]
mod support;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use support::{Isolated, Running, json_error, json_stdout, stderr, stdout};

struct Reap(std::process::Child);

impl Drop for Reap {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn marker() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("bvo{:05x}", (n ^ std::process::id()) & 0x000f_ffff)
}

fn sleep_source() -> &'static Path {
    for candidate in ["/bin/sleep", "/usr/bin/sleep"] {
        let path = Path::new(candidate);
        if path.is_file() {
            return path;
        }
    }
    panic!("sleep(1) is required to spawn a disposable process");
}

#[test]
fn live_commands_cover_health_processes_audit_and_file_safety() {
    let isolated = Isolated::new();
    let files = isolated.root().join("files");
    fs::create_dir(&files).unwrap();
    let server = Running::start(isolated, Some(&files));
    let root = server.files.clone().unwrap();

    let health = server.cli(&["health", "--json"]);
    let health = json_stdout(&health);
    assert_eq!(health["data"]["status"], "ready");
    assert_eq!(health["data"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(health["data"]["sampled_at_unix_ms"].as_u64().unwrap() > 0);
    let human = server.cli(&["health"]);
    assert!(human.status.success(), "{}", stderr(&human));
    assert!(stdout(&human).contains(&format!("ready (v{})", env!("CARGO_PKG_VERSION"))));
    assert!(stderr(&human).is_empty());

    let system = server.cli(&["system", "current", "--json"]);
    let system = json_stdout(&system);
    assert!(system["data"]["memory_total_bytes"].as_u64().unwrap() > 0);
    assert!(system["data"]["platform"].as_str().unwrap().len() > 1);
    assert_eq!(system["data"]["scope"], "visible_os");
    assert!(system["data"]["cpu_count"].as_u64().unwrap() > 0);
    let human = server.cli(&["system", "current"]);
    assert!(human.status.success(), "{}", stderr(&human));
    assert!(stdout(&human).contains("CPU:"));
    assert!(stdout(&human).contains("Memory:"));
    assert!(stderr(&human).is_empty());

    processes(&server);
    file_safety(&server, &root);
    audit_and_credentials(&server);
}

fn processes(server: &Running) {
    let name = marker();
    let binary = server.files.as_ref().unwrap().parent().unwrap().join(&name);
    fs::copy(sleep_source(), &binary).unwrap();
    let mut permissions = fs::metadata(&binary).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&binary, permissions).unwrap();
    let mut child = Reap(
        Command::new(&binary)
            .arg("120")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id().to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    let listed = loop {
        let output = server.cli(&[
            "processes",
            "list",
            "--name",
            &name,
            "--limit",
            "5",
            "--json",
        ]);
        assert!(output.status.success(), "{}", stderr(&output));
        let value = json_stdout(&output);
        if value["data"]["matched_count"].as_u64() == Some(1) {
            break value;
        }
        if Instant::now() >= deadline {
            panic!("spawned process {name} did not appear: {value}");
        }
        thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(
        listed["data"]["processes"][0]["pid"].as_u64().unwrap(),
        child.0.id() as u64
    );
    assert_eq!(listed["data"]["processes"][0]["name"], name);
    assert_eq!(listed["data"]["sort"], "memory");
    assert!(
        stderr(&server.cli(&["processes", "list", "--name", &name, "--limit", "5"])).is_empty()
    );
    let human = server.cli(&["processes", "list", "--name", &name, "--limit", "5"]);
    assert!(stdout(&human).contains(&pid));
    assert!(stdout(&human).contains("PID"));

    let shown = server.cli(&["processes", "show", &pid, "--json"]);
    let shown = json_stdout(&shown);
    assert_eq!(
        shown["data"]["process"]["pid"].as_u64().unwrap(),
        child.0.id() as u64
    );
    assert_eq!(shown["data"]["process"]["name"], name);
    assert!(
        shown["data"]["process"]["start_time_unix_seconds"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert!(shown["data"]["threads"]["status"].as_str().unwrap().len() > 1);
    let human = server.cli(&["processes", "show", &pid]);
    assert!(human.status.success(), "{}", stderr(&human));
    assert!(stdout(&human).contains(&pid));

    let absent = server.cli(&[
        "processes",
        "list",
        "--name",
        "bvo-no-such-process",
        "--json",
    ]);
    let absent = json_stdout(&absent);
    assert_eq!(absent["data"]["matched_count"], 0);
    assert!(absent["data"]["processes"].as_array().unwrap().is_empty());

    let long_name = "n".repeat(129);
    let bounded = server.cli(&["--json", "processes", "list", "--name", &long_name]);
    let bounded = json_error(&bounded);
    assert_eq!(bounded["error"]["code"], "operation_failed");
    assert!(
        bounded["error"]["message"]
            .as_str()
            .unwrap()
            .contains("128")
    );

    let _ = child.0.kill();
    let _ = child.0.wait();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let output = server.cli(&["processes", "show", &pid, "--json"]);
        if !output.status.success() {
            let error = json_error(&output);
            assert_eq!(error["error"]["code"], "process_not_found");
            assert_eq!(output.status.code(), Some(1));
            break;
        }
        let value = json_stdout(&output);
        assert_eq!(value["data"]["process"]["name"], name, "pid was reused");
        assert!(
            Instant::now() < deadline,
            "exited process stayed in the cache"
        );
        thread::sleep(Duration::from_millis(200));
    }
    let _ = fs::remove_file(&binary);
}

fn file_safety(server: &Running, root: &Path) {
    let outside = root.parent().unwrap().join("outside-secret.txt");
    let secret = "TOP-SECRET-MARKER-cli";
    fs::write(&outside, secret).unwrap();
    fs::write(root.join("note.txt"), "kept").unwrap();

    for path in [
        "../outside-secret.txt",
        "foo/../../outside-secret.txt",
        "/etc/passwd",
        "a\\b",
    ] {
        let output = server.cli(&["files", "read", path, "--json"]);
        assert_eq!(output.status.code(), Some(1), "{path}\n{}", stderr(&output));
        let error = json_error(&output);
        assert_eq!(error["error"]["code"], "invalid_path");
        assert!(!stdout(&output).contains(secret));
        assert!(!stderr(&output).contains(secret));
    }
    assert_eq!(fs::read_to_string(&outside).unwrap(), secret);

    let link = root.join("linked.txt");
    symlink(&outside, &link).unwrap();
    let output = server.cli(&["files", "read", "linked.txt", "--json"]);
    assert!(!output.status.success(), "{}", stdout(&output));
    assert!(!stdout(&output).contains(secret));
    assert!(!stderr(&output).contains(secret));
    let error = json_error(&output);
    let message = error["error"]["message"].as_str().unwrap();
    assert_eq!(error["error"]["code"], "file_not_found");
    assert!(
        !message.contains("Too many levels")
            && !message.contains("os error")
            && !message.contains(secret),
        "{message}"
    );

    let outside_dir = root.parent().unwrap().join("outside-dir");
    fs::create_dir(&outside_dir).unwrap();
    fs::write(outside_dir.join("secret.txt"), secret).unwrap();
    symlink(&outside_dir, root.join("escape")).unwrap();
    let output = server.cli(&["files", "read", "escape/secret.txt", "--json"]);
    assert!(
        !output.status.success(),
        "symlink directory was readable: {}",
        stdout(&output)
    );
    assert!(!stdout(&output).contains(secret));
    assert!(!stderr(&output).contains(secret));

    fs::write(root.join("hard-a.txt"), "hard").unwrap();
    fs::hard_link(root.join("hard-a.txt"), root.join("hard-b.txt")).unwrap();
    let output = server.cli(&["files", "read", "hard-a.txt", "--json"]);
    let error = json_error(&output);
    assert_eq!(error["error"]["code"], "hard_link_denied");
    assert_eq!(output.status.code(), Some(1));

    // Root ignores mode bits. The read-only root test covers that case.
    if unsafe { libc::geteuid() } != 0 {
        let locked = root.join("locked.txt");
        fs::write(&locked, "private").unwrap();
        let mut permissions = fs::metadata(&locked).unwrap().permissions();
        permissions.set_mode(0o000);
        fs::set_permissions(&locked, permissions).unwrap();
        let output = server.cli(&["files", "read", "locked.txt", "--json"]);
        let error = json_error(&output);
        assert_eq!(error["error"]["code"], "file_permission_denied");
        assert_eq!(output.status.code(), Some(1));
        let mut permissions = fs::metadata(&locked).unwrap().permissions();
        permissions.set_mode(0o600);
        fs::set_permissions(&locked, permissions).unwrap();
    }

    let listed = server.cli(&["files", "list", "--json"]);
    let listed = json_stdout(&listed);
    assert_eq!(listed["data"]["root_id"], "startup");
    let names: Vec<_> = listed["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| entry["name"].as_str())
        .collect();
    assert!(names.contains(&"note.txt"));
    assert!(names.contains(&"linked.txt"));
    let link_entry = listed["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "linked.txt")
        .unwrap();
    assert_eq!(link_entry["kind"], "symlink");
    assert_eq!(link_entry["blocked"], true);

    let preview = server.cli(&["files", "delete", "note.txt", "--json"]);
    assert!(preview.status.success(), "{}", stderr(&preview));
    assert_eq!(json_stdout(&preview)["data"]["preview"], true);
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "kept");

    let moved = server.cli(&[
        "files",
        "move",
        "note.txt",
        "../outside-secret.txt",
        "--confirm",
        "--json",
    ]);
    assert!(!moved.status.success(), "{}", stdout(&moved));
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "kept");
    assert_eq!(fs::read_to_string(&outside).unwrap(), secret);

    let created = server.cli(&["files", "mkdir", "nested", "--json"]);
    assert!(created.status.success(), "{}", stderr(&created));
    assert!(root.join("nested").is_dir());

    let mkdir = server.cli(&["files", "mkdir", "../created-outside", "--json"]);
    assert_eq!(json_error(&mkdir)["error"]["code"], "invalid_path");
    assert!(!root.parent().unwrap().join("created-outside").exists());

    let source = root.parent().unwrap().join("replacement.txt");
    fs::write(&source, "changed").unwrap();
    let write = server.cli(&[
        "files",
        "write",
        "note.txt",
        source.to_str().unwrap(),
        "--revision",
        "deadbeef",
        "--json",
    ]);
    assert_eq!(write.status.code(), Some(1), "{}", stderr(&write));
    assert!(
        json_error(&write)["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--confirm")
    );
    assert_eq!(fs::read_to_string(root.join("note.txt")).unwrap(), "kept");
}

fn audit_and_credentials(server: &Running) {
    let now = bot_vm_ops::model::unix_ms();
    let from = "1";
    let to = (now + 5_000).to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    let audit = loop {
        let output = server.cli(&[
            "audit", "query", "--from", from, "--to", &to, "--limit", "20", "--json",
        ]);
        let audit = json_stdout(&output);
        if !audit["data"]["items"].as_array().unwrap().is_empty() {
            break audit;
        }
        assert!(
            Instant::now() < deadline,
            "file operations produced no audit rows"
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(audit["data"]["limit"], 20);
    assert!(audit["data"]["from_unix_ms"].is_u64());
    assert!(audit["data"]["to_unix_ms"].is_u64());
    let items = audit["data"]["items"].as_array().unwrap();
    for item in items {
        assert!(item["operation"].as_str().unwrap().len() > 1);
        assert!(item["outcome"].as_str().unwrap().len() > 1);
        assert!(item["actor"].as_str().unwrap().len() > 1);
        let serialized = item.to_string();
        assert!(!serialized.contains("kept"));
        assert!(!serialized.contains("TOP-SECRET"));
    }
    let human = server.cli(&[
        "audit", "query", "--from", from, "--to", &to, "--limit", "5",
    ]);
    assert!(human.status.success(), "{}", stderr(&human));
    assert!(stdout(&human).contains("operation") || stdout(&human).contains("mkdir"));

    let wrong = server
        .files
        .as_ref()
        .unwrap()
        .parent()
        .unwrap()
        .join("wrong-token");
    bot_vm_ops::auth::load_or_create_token(&wrong).unwrap();
    let mut command = Command::new(support::BIN);
    command.args([
        "--json",
        "--server",
        &server.base,
        "--token-file",
        wrong.to_str().unwrap(),
        "audit",
        "query",
        "--from",
        from,
        "--to",
        &to,
    ]);
    let denied = command.output().unwrap();
    assert_eq!(denied.status.code(), Some(3), "{}", stderr(&denied));
    let error = json_error(&denied);
    assert_eq!(error["error"]["code"], "unauthorized");
}

#[test]
fn files_without_a_root_are_unavailable() {
    let server = Running::start(Isolated::new(), None);
    let output = server.cli(&["files", "list", "--json"]);
    assert_eq!(output.status.code(), Some(4), "{}", stderr(&output));
    let error = json_error(&output);
    assert_eq!(error["error"]["code"], "files_disabled");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("--file-root")
    );
}

#[test]
fn read_only_root_rejects_mkdir_and_upload() {
    let isolated = Isolated::new();
    bot_vm_ops::auth::load_or_create_token(&isolated.config.join("token")).unwrap();
    let directory = isolated.root().join("ro-files");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("keep.txt"), "keep").unwrap();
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
    ]);
    assert_eq!(added.status.code(), Some(0), "{}", stderr(&added));
    let server = Running::start(isolated, None);
    let listed = server.cli(&["files", "list", "--json"]);
    let listed = json_stdout(&listed);
    assert!(
        listed["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["name"] == "keep.txt")
    );
    let read = server.cli(&["files", "read", "keep.txt", "--json"]);
    assert_eq!(json_stdout(&read)["data"]["content"], "keep");

    let mkdir = server.cli(&["files", "mkdir", "blocked", "--json"]);
    assert_eq!(mkdir.status.code(), Some(1), "{}", stderr(&mkdir));
    let error = json_error(&mkdir);
    assert_eq!(error["error"]["code"], "read_only");
    assert!(error["error"]["message"].as_str().unwrap().contains("只读"));
    assert!(!directory.join("blocked").exists());

    let source = directory.parent().unwrap().join("upload-src.txt");
    fs::write(&source, "nope").unwrap();
    let upload = server.cli(&[
        "files",
        "upload",
        source.to_str().unwrap(),
        "uploaded.txt",
        "--json",
    ]);
    assert_eq!(upload.status.code(), Some(1), "{}", stderr(&upload));
    assert_eq!(json_error(&upload)["error"]["code"], "read_only");
    assert!(!directory.join("uploaded.txt").exists());
    assert_eq!(
        fs::read_to_string(directory.join("keep.txt")).unwrap(),
        "keep"
    );
}
