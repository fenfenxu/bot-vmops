use bot_vm_ops::{
    bot::{
        AdapterCapabilities, BotAdapter, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
        adapters::grok::{
            AgentDiscovery, CMDLINE_BYTE_LIMIT, DiscoveryStatus, GrokAdapter, GrokDiscovery,
            GrokProbes, PROCESS_ENTRY_LIMIT, discover_agents_and_register,
            discover_local_and_register,
        },
        config::{MAX_BOTS, load_registry_file},
    },
    files::FileService,
};
use cap_std::{ambient_authority, fs::Dir};
use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::symlink,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    temp: tempfile::TempDir,
    etc: Dir,
    processes: Dir,
    files: FileService,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        for path in ["etc", "proc", "files/workspace", "files/agents"] {
            fs::create_dir_all(temp.path().join(path)).unwrap();
        }
        fs::write(temp.path().join("etc/hostname"), "grok-bot-vm-test\n").unwrap();
        let etc = Dir::open_ambient_dir(temp.path().join("etc"), ambient_authority()).unwrap();
        let processes =
            Dir::open_ambient_dir(temp.path().join("proc"), ambient_authority()).unwrap();
        let files =
            FileService::open(&temp.path().join("files"), &temp.path().join("audit"), &[]).unwrap();
        Self {
            temp,
            etc,
            processes,
            files,
        }
    }

    fn agent(&self, index: u32) {
        let path = self.temp.path().join(format!(
            "files/agents/{index:08x}-52f7-4ec9-af10-409b34dd4408"
        ));
        fs::create_dir_all(&path).unwrap();
        // Invalid and private profile contents must never be parsed or returned.
        fs::write(path.join("profile.json"), "PRIVATE_PROFILE not-json").unwrap();
    }

    fn process(&self, pid: u32, bytes: impl AsRef<[u8]>) {
        let path = self.temp.path().join(format!("proc/{pid}"));
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("cmdline"), bytes).unwrap();
    }

    fn discover(&self, registry: &mut BotRegistry) -> GrokDiscovery {
        GrokAdapter.discover_and_register(
            registry,
            GrokProbes {
                hostname_directory: Some(&self.etc),
                agents_path: Some("agents"),
                process_directory: Some(&self.processes),
                ..Default::default()
            },
            &self.files,
            "workspace",
        )
    }
}

fn manual(id: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).unwrap(),
        name: "Manual bot".into(),
        adapter_kind: "generic".into(),
        working_dir: "workspace".into(),
        log_root: None,
        match_conditions: BotMatchConditions::default(),
        capabilities: AdapterCapabilities::unsupported_all("fixture manual definition"),
    }
}

#[test]
fn complete_box_registers_once_with_ordered_evidence_and_honest_capabilities() {
    let fixture = Fixture::new();
    for index in 0..35 {
        fixture.agent(index);
    }
    for pid in [233, 777] {
        fixture.process(
            pid,
            b"/exec-daemon/node\0/exec-daemon/index.js\0serve\0--port\x0014033\0PRIVATE_TOKEN\0",
        );
    }
    fixture.process(99, b"node\0unrelated.js\0");
    let mut registry = BotRegistry::default();
    let report = fixture.discover(&mut registry);
    assert_eq!(report.status, DiscoveryStatus::Available);
    assert_eq!(report.agent_count, Some(35));
    assert_eq!(
        report.evidence.iter().map(|e| e.source).collect::<Vec<_>>(),
        ["hostname", "agents_directory", "exec_daemon"]
    );
    assert!(
        report
            .evidence
            .iter()
            .all(|e| e.status == DiscoveryStatus::Available)
    );
    assert_eq!(
        report.process_association.status,
        DiscoveryStatus::Unavailable
    );
    let bot = &registry.bots()[0];
    assert_eq!(registry.bots().len(), 1);
    assert_eq!(bot.id.as_str(), "grok-box-test");
    assert_eq!(bot.adapter_kind, GrokAdapter.kind());
    assert_eq!(bot.match_conditions, BotMatchConditions::default());
    assert_eq!(bot.log_root, None);
    assert_eq!(
        bot.capabilities.process_discovery,
        CapabilityStatus::Supported
    );
    for capability in [
        &bot.capabilities.resource_usage,
        &bot.capabilities.logs,
        &bot.capabilities.diagnostics,
    ] {
        assert!(
            matches!(capability, CapabilityStatus::Unsupported { reason } if !reason.is_empty())
        );
    }
    let encoded = format!(
        "{}{}",
        serde_json::to_string(&report).unwrap(),
        registry.to_json().unwrap()
    );
    assert!(!encoded.contains("PRIVATE_TOKEN"));
    assert!(!encoded.contains("PRIVATE_PROFILE"));
    let again = fixture.discover(&mut registry);
    assert!(again.reason.contains("preserved"));
    assert_eq!(registry.bots().len(), 1);
}

#[test]
fn stable_id_ignores_agent_membership_pid_port_and_os_hostname_case() {
    let fixture = Fixture::new();
    fixture.agent(1);
    fixture.process(
        123,
        b"/exec-daemon/node\0/exec-daemon/index.js\0serve\0--port\x0014033\0",
    );
    let mut first = BotRegistry::default();
    fixture.discover(&mut first);
    let id = first.bots()[0].id.clone();
    fs::remove_dir_all(fixture.temp.path().join("proc/123")).unwrap();
    fixture.process(
        456,
        b"/exec-daemon/node\0/exec-daemon/index.js\0serve\0--port\x0014099\0",
    );
    fixture.agent(2);
    let mut restarted = BotRegistry::default();
    let report = fixture.discover(&mut restarted);
    assert_eq!(report.agent_count, Some(2));
    assert_eq!(report.evidence[2].status, DiscoveryStatus::Available);
    assert_eq!(restarted.bots()[0].id, id);
    let mut uppercase = BotRegistry::default();
    let report = GrokAdapter.discover_and_register(
        &mut uppercase,
        GrokProbes {
            hostname: Some("GROK-BOT-VM-test"),
            ..Default::default()
        },
        &fixture.files,
        "workspace",
    );
    assert_eq!(report.status, DiscoveryStatus::Available);
    assert!(report.evidence[0].reason.contains("OS hostname"));
    assert_eq!(uppercase.bots()[0].id, id);
    assert_eq!(first.bots()[0], restarted.bots()[0]);
    assert_eq!(
        BotRegistry::from_json(&first.to_json().unwrap()).unwrap(),
        restarted
    );

    let mut other_box = BotRegistry::default();
    GrokAdapter.discover_and_register(
        &mut other_box,
        GrokProbes {
            hostname: Some("grok-bot-vm-999"),
            ..Default::default()
        },
        &fixture.files,
        "workspace",
    );
    assert_ne!(other_box.bots()[0].id, id);
}

#[test]
fn hostname_only_registers_and_missing_or_weak_identity_degrades_without_mutation() {
    let fixture = Fixture::new();
    let mut registry = BotRegistry::default();
    let report = GrokAdapter.discover_and_register(
        &mut registry,
        GrokProbes {
            hostname: Some("ordinary-host"),
            hostname_directory: Some(&fixture.etc),
            ..Default::default()
        },
        &fixture.files,
        "workspace",
    );
    assert_eq!(report.status, DiscoveryStatus::Available);
    assert!(report.evidence[0].reason.contains("/etc/hostname"));
    assert_eq!(report.agent_count, None);
    assert!(
        report.evidence[1..]
            .iter()
            .all(|e| e.status == DiscoveryStatus::Unavailable)
    );

    fixture.agent(1);
    fixture.process(100, b"/exec-daemon/node\0/exec-daemon/index.js\0serve\0");
    for hostname in [Some("ordinary-host\n"), None] {
        if let Some(hostname) = hostname {
            fs::write(fixture.temp.path().join("etc/hostname"), hostname).unwrap();
        } else {
            fs::remove_file(fixture.temp.path().join("etc/hostname")).unwrap();
        }
        let mut manual_registry = BotRegistry::new(vec![manual("user-bot")]).unwrap();
        let before = manual_registry.clone();
        let report = fixture.discover(&mut manual_registry);
        assert_eq!(report.status, DiscoveryStatus::Unavailable);
        assert_eq!(report.bot_id, None);
        assert_eq!(report.evidence[1].status, DiscoveryStatus::Available);
        assert_eq!(report.evidence[2].status, DiscoveryStatus::Available);
        assert_eq!(manual_registry, before);
    }
    let mut missing = BotRegistry::default();
    let report = GrokAdapter.discover_and_register(
        &mut missing,
        GrokProbes::default(),
        &fixture.files,
        "workspace",
    );
    assert_eq!(report.status, DiscoveryStatus::Unavailable);
    assert!(
        report
            .evidence
            .iter()
            .all(|e| e.status == DiscoveryStatus::Unavailable)
    );
    assert!(missing.bots().is_empty());
}

#[test]
fn unauthorized_paths_and_symlinks_are_never_probe_fallbacks() {
    let fixture = Fixture::new();
    let outside = fixture.temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(
        outside.join("cmdline"),
        b"/exec-daemon/node\0/exec-daemon/index.js\0serve\0",
    )
    .unwrap();
    fs::create_dir(outside.join("11111111-1111-4111-8111-111111111111")).unwrap();
    symlink(&outside, fixture.temp.path().join("files/escape")).unwrap();
    for path in [
        "../outside",
        "escape",
        "/home/box/agent-data/agents",
        "missing",
    ] {
        let mut registry = BotRegistry::default();
        let report = GrokAdapter.discover_and_register(
            &mut registry,
            GrokProbes {
                hostname_directory: Some(&fixture.etc),
                agents_path: Some(path),
                ..Default::default()
            },
            &fixture.files,
            "workspace",
        );
        assert_eq!(report.status, DiscoveryStatus::Available);
        assert_eq!(report.agent_count, None, "{path}");
        assert_eq!(report.evidence[1].status, DiscoveryStatus::Unavailable);
    }
    symlink(
        &outside,
        fixture
            .temp
            .path()
            .join("files/agents/11111111-1111-4111-8111-111111111111"),
    )
    .unwrap();
    symlink(&outside, fixture.temp.path().join("proc/101")).unwrap();
    fs::create_dir(fixture.temp.path().join("proc/102")).unwrap();
    symlink(
        outside.join("cmdline"),
        fixture.temp.path().join("proc/102/cmdline"),
    )
    .unwrap();
    let mut registry = BotRegistry::default();
    let report = fixture.discover(&mut registry);
    assert_eq!(report.agent_count, Some(0));
    assert_eq!(report.evidence[2].status, DiscoveryStatus::Unavailable);

    let hostname = fixture.temp.path().join("etc/hostname");
    fs::remove_file(&hostname).unwrap();
    fs::write(outside.join("hostname"), "grok-bot-vm-999").unwrap();
    symlink(outside.join("hostname"), &hostname).unwrap();
    let mut registry = BotRegistry::default();
    assert_eq!(
        fixture.discover(&mut registry).status,
        DiscoveryStatus::Unavailable
    );
    assert!(registry.bots().is_empty());
}

#[test]
fn probe_bounds_and_exact_exec_prefix_reject_untrusted_evidence() {
    let fixture = Fixture::new();
    for (pid, bytes) in [
        (1, b"node\0/exec-daemon/index.js\0serve\0".as_slice()),
        (2, b"echo\0/exec-daemon/node /exec-daemon/index.js serve\0"),
        (
            3,
            b"/exec-daemon/node\0/exec-daemon/index.js\0serve-other\0",
        ),
        (5, b"/exec-daemon/node\0/exec-daemon/index.js\0serve"),
    ] {
        fixture.process(pid, bytes);
    }
    fixture.process(4, vec![b'x'; CMDLINE_BYTE_LIMIT + 1]);
    let mut registry = BotRegistry::default();
    let report = fixture.discover(&mut registry);
    assert_eq!(report.evidence[2].status, DiscoveryStatus::Unavailable);
    assert!(report.evidence[2].truncated);
    for index in 0..2001 {
        fixture.agent(index);
    }
    let report = fixture.discover(&mut BotRegistry::default());
    assert_eq!(report.agent_count, Some(2000));
    assert!(report.evidence[1].truncated);
    for pid in 5..(PROCESS_ENTRY_LIMIT as u32 + 10) {
        fixture.process(pid, b"node\0other.js\0");
    }
    let report = fixture.discover(&mut BotRegistry::default());
    assert_eq!(report.evidence[2].status, DiscoveryStatus::Unavailable);
    assert!(report.evidence[2].truncated);
    for hostname in [
        "grok-bot-vm-".to_string(),
        "grok-bot-vm-../escape".into(),
        format!("grok-bot-vm-{}", "a".repeat(254)),
    ] {
        fs::write(fixture.temp.path().join("etc/hostname"), hostname).unwrap();
        let mut registry = BotRegistry::default();
        assert_eq!(
            fixture.discover(&mut registry).status,
            DiscoveryStatus::Unavailable
        );
        assert!(registry.bots().is_empty());
    }
}

#[test]
fn automatic_merge_preserves_loaded_manual_definitions_and_registry_limits() {
    let fixture = Fixture::new();
    let path = fixture.temp.path().join("bots.json");
    let manual_registry = BotRegistry::new(vec![manual("user-bot")]).unwrap();
    fs::write(&path, manual_registry.to_json().unwrap()).unwrap();
    let mut loaded = load_registry_file(&path).unwrap();
    assert_eq!(
        fixture.discover(&mut loaded).status,
        DiscoveryStatus::Available
    );
    assert_eq!(loaded.bots().len(), 2);
    assert_eq!(loaded.bots()[0], manual_registry.bots()[0]);
    assert_eq!(
        load_registry_file(&path).unwrap(),
        manual_registry,
        "discovery must not rewrite bots.json"
    );

    let mut collision = BotRegistry::new(vec![manual("grok-box-test")]).unwrap();
    let before = collision.clone();
    let report = fixture.discover(&mut collision);
    assert_eq!(report.status, DiscoveryStatus::Unavailable);
    assert!(report.reason.contains("preserved"));
    assert_eq!(collision, before);
    let mut full = BotRegistry::new(
        (0..MAX_BOTS)
            .map(|i| manual(&format!("user-{i}")))
            .collect(),
    )
    .unwrap();
    let before = full.clone();
    let report = fixture.discover(&mut full);
    assert_eq!(report.status, DiscoveryStatus::Unavailable);
    assert!(report.reason.contains("limit"));
    assert_eq!(full, before);
}

#[test]
fn unavailable_workspace_and_disabled_local_discovery_preserve_manual_registry() {
    let fixture = Fixture::new();
    for path in ["missing", "../outside"] {
        let mut registry = BotRegistry::new(vec![manual("user-bot")]).unwrap();
        let before = registry.clone();
        let report = GrokAdapter.discover_and_register(
            &mut registry,
            GrokProbes {
                hostname_directory: Some(&fixture.etc),
                ..Default::default()
            },
            &fixture.files,
            path,
        );
        assert_eq!(report.status, DiscoveryStatus::Unavailable);
        assert!(report.reason.contains("working_dir"));
        assert_eq!(registry, before);
    }
    let mut registry = BotRegistry::new(vec![manual("user-bot")]).unwrap();
    let before = registry.clone();
    assert_eq!(
        discover_local_and_register(&mut registry, None).status,
        DiscoveryStatus::Unavailable
    );
    assert_eq!(
        discover_local_and_register(&mut registry, Some(&fixture.files)).status,
        DiscoveryStatus::Unavailable
    );
    assert_eq!(registry, before);
}

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        if self.0.try_wait().unwrap().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

async fn serve_and_query(config: &Path, data: &Path, logs: &Path) -> serde_json::Value {
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_bot-vm-ops"))
            .args(["serve", "--bind", "127.0.0.1:0", "--config-dir"])
            .arg(config)
            .arg("--data-dir")
            .arg(data)
            .arg("--log-dir")
            .arg(logs)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stderr = server.0.stderr.take().unwrap();
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });
    let mut discovery_observed = false;
    let mut startup_lines = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    let base = loop {
        let line = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_else(|error| panic!("temporary serve startup {error}: {startup_lines:?}"));
        startup_lines.push(line.clone());
        discovery_observed |= line.starts_with("Grok box discovery Unavailable:");
        if let Some(base) = line.strip_prefix("listening on ") {
            break base.to_owned();
        }
    };
    assert!(
        discovery_observed,
        "serve must run discovery and degrade before announcing readiness"
    );
    let token = fs::read_to_string(config.join("token")).unwrap();
    let response = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap()
        .get(format!("{base}/api/bots"))
        .bearer_auth(token.trim())
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
    let body = response.json().await.unwrap();
    unsafe {
        libc::kill(server.0.id() as i32, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(Instant::now() < deadline, "temporary serve did not stop");
        thread::sleep(Duration::from_millis(20));
    }
    reader.join().unwrap();
    body
}

// ---------------------------------------------------------------------------
// Per-agent discovery
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
const AGENT_UUID_A: &str = "11111111-1111-4111-8111-111111111111";
#[cfg(target_os = "linux")]
const AGENT_UUID_B: &str = "22222222-2222-4222-8222-222222222222";

struct AgentFixture {
    temp: tempfile::TempDir,
}

impl AgentFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        fs::create_dir_all(temp.path().join("agents")).unwrap();
        Self { temp }
    }

    fn agent_root(&self) -> std::path::PathBuf {
        self.temp.path().join("agents")
    }

    fn assignments(&self) -> std::path::PathBuf {
        self.temp.path().join("sand-window-assignments.json")
    }

    #[cfg(target_os = "linux")]
    fn agent(&self, uuid: &str, profile: Option<&str>) {
        let dir = self.agent_root().join(uuid);
        fs::create_dir_all(&dir).unwrap();
        if let Some(profile) = profile {
            fs::write(dir.join("profile.json"), profile).unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    fn write_assignments(&self, json: &str) {
        fs::write(self.assignments(), json).unwrap();
    }

    fn discover(&self, registry: &mut BotRegistry) -> AgentDiscovery {
        discover_agents_and_register(
            registry,
            Some(&self.agent_root()),
            Some(&self.assignments()),
            "",
        )
    }
}

#[cfg(target_os = "linux")]
mod agent_discovery {
    use super::*;

    #[test]
    fn agents_register_with_display_matcher_and_profile_name() {
        let fixture = AgentFixture::new();
        fixture.agent(AGENT_UUID_A, Some(r#"{"name":"Writer"}"#));
        fixture.agent(AGENT_UUID_B, Some(r#"{"name":"Coder"}"#));
        // The tokens section must never influence the registry or output.
        fixture.write_assignments(&format!(
            r#"{{"assignments":{{"{AGENT_UUID_A}":{{"window":12}},"{AGENT_UUID_B}":{{"window":7}}}},"tokens":{{"SECRET_TOKEN":"do-not-log"}}}}"#
        ));
        let mut registry = BotRegistry::default();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.status, DiscoveryStatus::Available);
        assert_eq!(report.registered, 2);
        assert_eq!(registry.bots().len(), 2);

        let first = registry
            .get(&BotId::new(format!("grok-agent-{AGENT_UUID_A}")).unwrap())
            .unwrap();
        assert_eq!(first.name, "Writer (win 12)");
        assert_eq!(
            first
                .match_conditions
                .env
                .get("DISPLAY")
                .map(String::as_str),
            Some(":12")
        );
        assert_eq!(first.adapter_kind, "grok");
        assert!(matches!(
            first.capabilities.resource_usage,
            CapabilityStatus::Supported
        ));

        let second = registry
            .get(&BotId::new(format!("grok-agent-{AGENT_UUID_B}")).unwrap())
            .unwrap();
        assert_eq!(second.name, "Coder (win 7)");

        // Nothing from the tokens section may appear in serialized output.
        let encoded = format!(
            "{}{}",
            serde_json::to_string(&report).unwrap(),
            registry.to_json().unwrap()
        );
        assert!(!encoded.contains("SECRET_TOKEN"));
        assert!(!encoded.contains("do-not-log"));
        assert!(!encoded.contains("tokens"));
    }

    #[test]
    fn shared_main_desktop_is_not_claimed_by_a_user_agent() {
        let fixture = AgentFixture::new();
        fixture.agent(
            "cccccccc-cccc-4ccc-8ccc-cccccccccccc",
            Some(r#"{"name":"Should Not Own Desktop"}"#),
        );
        fixture.write_assignments(
            r#"{"assignments":{"cccccccc-cccc-4ccc-8ccc-cccccccccccc":1},"tokens":{"SECRET_TOKEN":"do-not-log"}}"#,
        );
        let mut registry = BotRegistry::default();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 1);
        let bot = registry
            .get(&BotId::new("grok-agent-cccccccc-cccc-4ccc-8ccc-cccccccccccc").unwrap())
            .unwrap();
        assert_eq!(bot.name, "Should Not Own Desktop");
        assert!(!bot.match_conditions.env.contains_key("DISPLAY"));
        let encoded = registry.to_json().unwrap();
        assert!(!encoded.contains("SECRET_TOKEN"));
        assert!(!encoded.contains(":1"));
    }

    #[test]
    fn bare_integer_window_values_are_accepted() {
        // Regression: the real ~/.sand-window-assignments.json stores
        // `{"assignments": {"<uuid>": 3}}` with a bare integer window, which
        // the object-only parser dropped, leaving every agent without a
        // DISPLAY matcher and the association "no_supported_match_condition".
        let fixture = AgentFixture::new();
        fixture.agent(AGENT_UUID_A, Some(r#"{"name":"Writer"}"#));
        fixture.write_assignments(&format!(
            r#"{{"assignments":{{"{AGENT_UUID_A}":12}},"tokens":{{"SECRET_TOKEN":"do-not-log"}}}}"#
        ));
        let mut registry = BotRegistry::default();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 1);
        let bot = registry
            .get(&BotId::new(format!("grok-agent-{AGENT_UUID_A}")).unwrap())
            .unwrap();
        assert_eq!(bot.name, "Writer (win 12)");
        assert_eq!(
            bot.match_conditions.env.get("DISPLAY").map(String::as_str),
            Some(":12")
        );
    }

    #[test]
    fn missing_window_and_profile_degrade_to_uuid_names() {
        let fixture = AgentFixture::new();
        fixture.agent(AGENT_UUID_A, None);
        fixture.agent(AGENT_UUID_B, Some("not json at all"));
        // No assignments file at all: agents still register, without matchers.
        let mut registry = BotRegistry::default();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 2);
        let first = registry
            .get(&BotId::new(format!("grok-agent-{AGENT_UUID_A}")).unwrap())
            .unwrap();
        assert_eq!(first.name, format!("agent {AGENT_UUID_A}"));
        assert!(first.match_conditions.env.is_empty());
    }

    #[test]
    fn manual_definitions_win_and_tokens_stay_private() {
        let fixture = AgentFixture::new();
        fixture.agent(AGENT_UUID_A, Some(r#"{"name":"Auto"}"#));
        fixture.write_assignments(&format!(
            r#"{{"assignments":{{"{AGENT_UUID_A}":{{"window":12}}}},"tokens":{{"t":"x"}}}}"#
        ));
        let manual_id = format!("grok-agent-{AGENT_UUID_A}");
        let mut registry = BotRegistry::new(vec![manual(&manual_id)]).unwrap();
        let before = registry.clone();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 0);
        assert!(
            report
                .skipped
                .iter()
                .any(|entry| entry.contains("preserved manual"))
        );
        assert_eq!(registry, before, "manual definition must not be replaced");
    }

    #[test]
    fn non_uuid_entries_and_symlinked_agents_are_ignored() {
        use std::os::unix::fs::symlink;
        let fixture = AgentFixture::new();
        fixture.agent(AGENT_UUID_A, Some(r#"{"name":"Real"}"#));
        fs::create_dir_all(fixture.agent_root().join("not-a-uuid")).unwrap();
        let outside = fixture.temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        symlink(&outside, fixture.agent_root().join(AGENT_UUID_B)).unwrap();
        let mut registry = BotRegistry::default();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 1);
        assert_eq!(registry.bots().len(), 1);
    }

    #[test]
    fn registry_limit_skips_extra_agents_without_dropping_existing_bots() {
        let fixture = AgentFixture::new();
        for index in 0..4 {
            let uuid = format!("{index:08x}-52f7-4ec9-af10-409b34dd4408");
            fixture.agent(&uuid, None);
        }
        // Fill the registry to just below the limit with manual Bots.
        let bots = (0..MAX_BOTS - 1)
            .map(|index| manual(&format!("manual-{index}")))
            .collect::<Vec<_>>();
        let mut registry = BotRegistry::new(bots).unwrap();
        let before = registry.bots().len();
        let report = fixture.discover(&mut registry);
        assert_eq!(report.registered, 1, "only one slot remains");
        assert_eq!(registry.bots().len(), before + 1);
        assert!(!report.skipped.is_empty());
    }
}

#[cfg(not(target_os = "linux"))]
#[test]
fn agent_discovery_reports_unsupported_off_linux() {
    let fixture = AgentFixture::new();
    let mut registry = BotRegistry::default();
    let report = fixture.discover(&mut registry);
    assert_eq!(report.status, DiscoveryStatus::Unavailable);
    assert!(report.reason.contains("Linux"));
    assert!(registry.bots().is_empty());
}

#[test]
fn agent_discovery_requires_both_opt_in_paths() {
    let fixture = AgentFixture::new();
    let mut registry = BotRegistry::default();
    for (root, assignments) in [
        (None, None),
        (Some(fixture.agent_root()), None),
        (None, Some(fixture.assignments())),
    ] {
        let report = discover_agents_and_register(
            &mut registry,
            root.as_deref(),
            assignments.as_deref(),
            "",
        );
        assert_eq!(report.status, DiscoveryStatus::Unavailable);
        assert!(report.reason.contains("opt in"));
    }
    assert!(registry.bots().is_empty());
}

#[tokio::test]
async fn serve_degrades_without_file_authority_and_retains_manual_config_on_restart() {
    let temp = tempfile::tempdir().unwrap();
    for path in ["config", "data", "logs"] {
        fs::create_dir(temp.path().join(path)).unwrap();
    }
    let config = temp.path().join("config");
    let data = temp.path().join("data");
    let logs = temp.path().join("logs");
    let empty = serve_and_query(&config, &data, &logs).await;
    assert_eq!(empty["data"]["total"], 0);
    let original = BotRegistry::new(vec![manual("user-bot")]).unwrap();
    let encoded = original.to_json().unwrap();
    fs::write(config.join("bots.json"), &encoded).unwrap();
    for _ in 0..2 {
        let body = serve_and_query(&config, &data, &logs).await;
        assert_eq!(body["data"]["total"], 1);
        // The list item flattens the definition and adds a runtime field that
        // is null before the collector produces a sample for this Bot.
        let mut expected = serde_json::to_value(&original.bots()[0]).unwrap();
        expected["runtime"] = serde_json::Value::Null;
        assert_eq!(body["data"]["bots"][0], expected);
        assert_eq!(
            fs::read_to_string(config.join("bots.json")).unwrap(),
            encoded
        );
    }
}
