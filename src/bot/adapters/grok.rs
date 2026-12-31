//! Box-level discovery with fixed system metadata probes and FileService
//! authorization for user directories. No PID is associated with the box.

use crate::{
    bot::{
        AdapterCapabilities, BotAdapter, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    },
    files::FileService,
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions, OpenOptionsExt};
use serde::Serialize;
use std::io::{self, Read};
#[cfg(target_os = "linux")]
use std::os::unix::fs::OpenOptionsExt as StdOpenOptionsExt;

pub const PROCESS_ENTRY_LIMIT: usize = 512;
pub const CMDLINE_BYTE_LIMIT: usize = 1024;
const HOSTNAME_BYTE_LIMIT: usize = 253;
/// `profile.json` and the window-assignments file are small platform files;
/// reading is capped so a hostile or corrupt file cannot exhaust memory.
pub const PROFILE_BYTE_LIMIT: usize = 16 * 1024;
pub const ASSIGNMENTS_BYTE_LIMIT: usize = 64 * 1024;
/// Agent discovery registers at most this many agents per run. With
/// `MAX_BOTS` == 128 the remaining slots stay available for manual Bots.
pub const MAX_DISCOVERED_AGENTS: usize = 64;
/// Shared box desktop. Processes on this display are never matched to a user agent.
const MAIN_DESKTOP_WINDOW: u32 = 1;

/// Read-only grants scoped to /etc and /proc, plus a FileService-relative path
/// to the agents directory. FileService retains its existing access checks.
/// `None` means no grant or an unavailable directory. Do not open a broader
/// directory as a fallback. No grant is inferred from Unix readability.
#[derive(Default)]
pub struct GrokProbes<'a> {
    pub hostname: Option<&'a str>,
    pub hostname_directory: Option<&'a Dir>,
    pub agents_path: Option<&'a str>,
    pub process_directory: Option<&'a Dir>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryStatus {
    Available,
    Unavailable,
}

#[derive(Debug, Serialize)]
pub struct ProbeEvidence {
    pub source: &'static str,
    pub status: DiscoveryStatus,
    pub reason: String,
    pub truncated: bool,
}

impl ProbeEvidence {
    fn unavailable(source: &'static str, reason: &str) -> Self {
        Self {
            source,
            status: DiscoveryStatus::Unavailable,
            reason: reason.into(),
            truncated: false,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct GrokDiscovery {
    pub status: DiscoveryStatus,
    pub bot_id: Option<BotId>,
    /// A lower bound when the agents evidence is marked truncated.
    pub agent_count: Option<usize>,
    /// Ordered by reliability: hostname, agents directory, exec-daemon.
    pub evidence: Vec<ProbeEvidence>,
    pub process_association: ProbeEvidence,
    pub reason: String,
}

pub struct GrokAdapter;

impl BotAdapter for GrokAdapter {
    fn kind(&self) -> &'static str {
        "grok"
    }

    fn capabilities(&self) -> AdapterCapabilities {
        AdapterCapabilities {
            process_discovery: CapabilityStatus::Supported,
            resource_usage: CapabilityStatus::Unsupported {
                reason: "Box process association and resource attribution are not implemented"
                    .into(),
            },
            logs: CapabilityStatus::Unsupported {
                reason: "Platform logs under /tmp require separate explicit authorization".into(),
            },
            diagnostics: CapabilityStatus::Unsupported {
                reason: "Grok diagnostics are not implemented".into(),
            },
        }
    }
}

impl GrokAdapter {
    /// Run on a startup/blocking worker, not a Tokio executor thread. The
    /// working directory is relative to FileService's existing authorized root.
    /// Register at most one box, without reading profiles, logs or credentials.
    pub fn discover_and_register(
        &self,
        registry: &mut BotRegistry,
        probes: GrokProbes<'_>,
        files: &FileService,
        working_dir: &str,
    ) -> GrokDiscovery {
        let (id, hostname) = probe_hostname(probes.hostname, probes.hostname_directory);
        let (agent_count, agents) = probe_agents(files, probes.agents_path);
        let daemon = probe_exec_daemon(probes.process_directory);
        let mut discovery = GrokDiscovery {
            status: DiscoveryStatus::Unavailable,
            bot_id: id.clone(),
            agent_count,
            evidence: vec![hostname, agents, daemon],
            process_association: ProbeEvidence::unavailable(
                "process_association",
                "exec-daemon is corroboration only; PID attribution requires B12",
            ),
            reason: "No matching hostname; directory/process evidence cannot supply a stable box identity"
                .into(),
        };
        let Some(id) = id else {
            return discovery;
        };
        let definition = BotDefinition {
            name: format!("Grok box {}", id.as_str().trim_start_matches("grok-box-")),
            id,
            adapter_kind: self.kind().into(),
            working_dir: working_dir.into(),
            log_root: None,
            match_conditions: BotMatchConditions::default(),
            capabilities: self.capabilities(),
        };
        if registry.get(&definition.id).is_some() {
            discovery.reason = "Existing definition with this ID was preserved; automatic discovery did not overwrite it".into();
            return discovery;
        }
        if definition.validate_file_authority(files).is_err() {
            discovery.reason = "Box identified but working_dir is invalid, unavailable or outside the authorized file root".into();
            return discovery;
        }
        if let Err(error) = registry.insert(definition) {
            discovery.reason = format!("Automatic registration unavailable: {error}");
            return discovery;
        }
        discovery.status = DiscoveryStatus::Available;
        discovery.reason =
            "Registered one box from hostname; other probes are optional corroboration".into();
        discovery
    }
}

/// Startup entry point. System monitoring grants the two fixed metadata probes.
/// User directories are checked only through the configured FileService root.
pub fn discover_local_and_register(
    registry: &mut BotRegistry,
    files: Option<&FileService>,
) -> GrokDiscovery {
    #[cfg(target_os = "linux")]
    {
        use cap_std::ambient_authority;
        use std::path::Path;

        let Some(files) = files else {
            return unavailable_discovery(
                "File service is disabled; no working directory is authorized",
            );
        };
        let root = Path::new(files.root_label());
        let Ok(workspace) = Path::new("/workspace").strip_prefix(root) else {
            return unavailable_discovery("/workspace is outside the authorized file root");
        };
        let agents = Path::new("/home/box/agent-data/agents")
            .strip_prefix(root)
            .ok();
        let hostname = Dir::open_ambient_dir("/etc", ambient_authority()).ok();
        let os_hostname = sysinfo::System::host_name();
        let processes = Dir::open_ambient_dir("/proc", ambient_authority()).ok();
        GrokAdapter.discover_and_register(
            registry,
            GrokProbes {
                hostname: os_hostname.as_deref(),
                hostname_directory: hostname.as_ref(),
                agents_path: agents.and_then(|path| path.to_str()),
                process_directory: processes.as_ref(),
            },
            files,
            &workspace.to_string_lossy(),
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (registry, files);
        unavailable_discovery("Automatic Grok host probes are implemented only for Linux")
    }
}

fn unavailable_discovery(reason: &str) -> GrokDiscovery {
    GrokDiscovery {
        status: DiscoveryStatus::Unavailable,
        bot_id: None,
        agent_count: None,
        evidence: ["hostname", "agents_directory", "exec_daemon"]
            .map(|source| ProbeEvidence::unavailable(source, "Probe not run"))
            .into(),
        process_association: ProbeEvidence::unavailable(
            "process_association",
            "Box process association requires B12",
        ),
        reason: reason.into(),
    }
}

fn read_bounded(dir: &Dir, name: &str, limit: usize) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .follow(FollowSymlinks::No)
        .custom_flags(libc::O_NONBLOCK);
    let file = dir.open_with(name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("probe requires a regular file"));
    }
    let mut bytes = Vec::with_capacity(limit + 1);
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    Ok(bytes)
}

fn probe_hostname(hostname: Option<&str>, dir: Option<&Dir>) -> (Option<BotId>, ProbeEvidence) {
    let unavailable = || {
        (
            None,
            ProbeEvidence::unavailable(
                "hostname",
                "No authorized readable hostname matching grok-bot-vm-*",
            ),
        )
    };
    if let Some((id, hostname)) = hostname.and_then(hostname_identity) {
        return (Some(id), hostname_evidence("OS hostname", &hostname));
    }
    let Some(bytes) = dir.and_then(|dir| read_bounded(dir, "hostname", HOSTNAME_BYTE_LIMIT).ok())
    else {
        return unavailable();
    };
    let Ok(hostname) = std::str::from_utf8(&bytes) else {
        return unavailable();
    };
    let hostname = hostname.strip_suffix('\n').unwrap_or(hostname);
    let hostname = hostname.strip_suffix('\r').unwrap_or(hostname);
    let Some((id, hostname)) = hostname_identity(hostname) else {
        return unavailable();
    };
    (Some(id), hostname_evidence("/etc/hostname", &hostname))
}

fn hostname_identity(hostname: &str) -> Option<(BotId, String)> {
    if hostname.len() > 63 {
        return None;
    }
    let hostname = hostname.to_ascii_lowercase();
    let suffix = hostname.strip_prefix("grok-bot-vm-")?;
    if suffix.is_empty()
        || !suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || suffix.starts_with('-')
        || suffix.ends_with('-')
    {
        return None;
    }
    let id = BotId::new(format!("grok-box-{suffix}")).ok()?;
    Some((id, hostname))
}

fn hostname_evidence(source: &str, hostname: &str) -> ProbeEvidence {
    ProbeEvidence {
        source: "hostname",
        status: DiscoveryStatus::Available,
        reason: format!(
            "Matched {source} {hostname}; identity excludes boot IDs, agents, PIDs and ports"
        ),
        truncated: false,
    }
}

fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn probe_agents(files: &FileService, path: Option<&str>) -> (Option<usize>, ProbeEvidence) {
    let mut evidence = ProbeEvidence::unavailable(
        "agents_directory",
        "No authorized readable agents directory containing UUID child directories",
    );
    let Some(directory) = path.and_then(|path| files.list(path).ok()) else {
        return (None, evidence);
    };
    evidence.truncated = directory.truncated;
    let count = directory
        .entries
        .iter()
        .filter(|entry| is_uuid(&entry.name) && entry.kind == "directory" && !entry.blocked)
        .count();
    if count > 0 {
        evidence.status = DiscoveryStatus::Available;
        evidence.reason =
            "UUID child directories corroborate one shared box; profiles were not read".into();
    }
    let count = if count > 0 || !evidence.truncated {
        Some(count)
    } else {
        None
    };
    (count, evidence)
}

fn probe_exec_daemon(dir: Option<&Dir>) -> ProbeEvidence {
    let mut evidence = ProbeEvidence::unavailable(
        "exec_daemon",
        "No exec-daemon prefix observed within authorized process probe limits",
    );
    let Some(entries) = dir.and_then(|dir| dir.entries().ok()) else {
        return evidence;
    };
    for (index, entry) in entries.enumerate() {
        if index >= PROCESS_ENTRY_LIMIT {
            evidence.truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            evidence.truncated = true;
            continue;
        };
        let name = entry.file_name();
        let Some(pid) = name.to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let Some(bytes) = dir
            .and_then(|dir| dir.open_dir_nofollow(&name).ok())
            .and_then(|dir| read_bounded(&dir, "cmdline", CMDLINE_BYTE_LIMIT).ok())
        else {
            evidence.truncated = true;
            continue;
        };
        let mut args = bytes.split(|byte| *byte == 0);
        if bytes.last() == Some(&0)
            && args.next() == Some(b"/exec-daemon/node".as_slice())
            && args.next() == Some(b"/exec-daemon/index.js".as_slice())
            && args.next() == Some(b"serve".as_slice())
        {
            evidence.status = DiscoveryStatus::Available;
            evidence.reason = "Observed exec-daemon executable/script/serve prefix; no PID attribution or command arguments retained".into();
            return evidence;
        }
    }
    evidence
}

// ---------------------------------------------------------------------------
// Per-agent discovery (B12). Everything below is strictly opt-in: it only
// runs when the operator passes --grok-agent-root and --grok-window-assignments
// and those paths pass the same capability checks used elsewhere.
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
use std::collections::BTreeMap;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::path::PathBuf;
#[derive(Debug, Serialize)]
pub struct AgentDiscovery {
    pub status: DiscoveryStatus,
    /// Number of `grok-agent-*` definitions inserted in this run.
    pub registered: usize,
    /// Bounded, one-per-agent reasons for skipped registrations.
    pub skipped: Vec<String>,
    pub reason: String,
    pub truncated: bool,
}

/// The parsed shape of one assignment entry: agent UUID -> desktop number.
/// Everything else in the file (notably `tokens`) is dropped at parse time.
#[cfg(target_os = "linux")]
struct WindowAssignments {
    /// agent UUID -> window number
    by_agent: BTreeMap<String, u32>,
}

#[cfg(target_os = "linux")]
struct GrokAgentProbes {
    agent_root: PathBuf,
    window_assignments: PathBuf,
}

/// Parse only the `assignments` object. The deserializer never materializes
/// `tokens` beyond skipping it, and this function returns no borrowed data.
#[cfg(target_os = "linux")]
fn parse_window_assignments(input: &serde_json::Value) -> WindowAssignments {
    let mut by_agent = BTreeMap::new();
    let Some(assignments) = input.get("assignments").and_then(|value| value.as_object()) else {
        return WindowAssignments { by_agent };
    };
    for (agent, value) in assignments.iter().take(MAX_DISCOVERED_AGENTS * 2) {
        // Real ~/.sand-window-assignments.json stores the window as a bare
        // integer (`{"<uuid>": 3}`); the object forms are accepted for
        // compatibility with earlier drafts of the writer.
        let window = value
            .as_u64()
            .or_else(|| {
                value
                    .get("window")
                    .or_else(|| value.get("desktop"))
                    .and_then(|value| value.as_u64())
            })
            .and_then(|value| u32::try_from(value).ok());
        if let (Some(window), true) = (window, is_uuid(agent)) {
            by_agent.insert(agent.clone(), window);
        }
    }
    WindowAssignments { by_agent }
}

#[cfg(target_os = "linux")]
fn parse_profile_name(input: &serde_json::Value) -> Option<String> {
    let name = input.get("name")?.as_str()?;
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.to_owned())
}

#[cfg(target_os = "linux")]
fn read_json_file(path: &Path, limit: usize) -> io::Result<serde_json::Value> {
    let mut options = std::fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC);
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("probe requires a regular file"));
    }
    let mut bytes = Vec::with_capacity(limit + 1);
    file.take((limit + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

/// List UUID subdirectories of `agent_root` without following symlinks.
#[cfg(target_os = "linux")]
fn list_agent_dirs(root: &Path) -> io::Result<Vec<String>> {
    let mut agents = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        // file_type() does not follow symlinks; symlinked agent directories
        // are skipped instead of traversed.
        if !entry.file_type()?.is_dir() || !is_uuid(name) {
            continue;
        }
        agents.push(name.to_owned());
        if agents.len() >= MAX_DISCOVERED_AGENTS {
            break;
        }
    }
    agents.sort_unstable();
    Ok(agents)
}

#[cfg(target_os = "linux")]
impl GrokAdapter {
    /// Discover one Bot per agent directory. Manual `bots.json` entries with
    /// the same ID always win; automatic entries are never written back.
    /// Runs on the startup blocking worker; performs bounded synchronous I/O.
    fn discover_agents_and_register(
        &self,
        registry: &mut BotRegistry,
        probes: &GrokAgentProbes,
        working_dir: &str,
    ) -> AgentDiscovery {
        let mut result = AgentDiscovery {
            status: DiscoveryStatus::Unavailable,
            registered: 0,
            skipped: Vec::new(),
            reason: "agent discovery did not run".into(),
            truncated: false,
        };

        let agents = match list_agent_dirs(&probes.agent_root) {
            Ok(agents) => agents,
            Err(error) => {
                result.reason = format!(
                    "agent root {} is not readable: {error}",
                    probes.agent_root.display()
                );
                return result;
            }
        };
        if agents.len() >= MAX_DISCOVERED_AGENTS {
            result.truncated = true;
        }
        if agents.is_empty() {
            result.reason = format!(
                "no UUID agent directories under {}",
                probes.agent_root.display()
            );
            return result;
        }

        // The assignments file is optional: agents without a window simply
        // get no env matcher. Parsing failure degrades to "no windows"
        // instead of failing the whole run.
        let assignments = read_json_file(&probes.window_assignments, ASSIGNMENTS_BYTE_LIMIT)
            .map(|value| parse_window_assignments(&value))
            .unwrap_or(WindowAssignments {
                by_agent: BTreeMap::new(),
            });

        for uuid in agents {
            let id = match BotId::new(format!("grok-agent-{uuid}")) {
                Ok(id) => id,
                Err(_) => {
                    result.skipped.push(format!("{uuid}: invalid Bot ID"));
                    continue;
                }
            };
            if registry.get(&id).is_some() {
                result
                    .skipped
                    .push(format!("{uuid}: preserved manual definition"));
                continue;
            }
            let window = assignments.by_agent.get(&uuid).copied();
            // DISPLAY :1 is the shared box desktop. A user agent must not claim
            // it, or the main desktop's RSS would be reported as that bot's.
            let claimed = window.filter(|window| *window != MAIN_DESKTOP_WINDOW);
            let profile_path = probes.agent_root.join(&uuid).join("profile.json");
            let profile_name = read_json_file(&profile_path, PROFILE_BYTE_LIMIT)
                .ok()
                .and_then(|value| parse_profile_name(&value));
            let name = match (profile_name, claimed) {
                (Some(profile), Some(window)) => format!("{profile} (win {window})"),
                (Some(profile), None) => profile,
                (None, Some(window)) => format!("agent {uuid} (win {window})"),
                (None, None) => format!("agent {uuid}"),
            };
            let mut match_conditions = BotMatchConditions::default();
            if let Some(window) = claimed {
                match_conditions
                    .env
                    .insert("DISPLAY".into(), format!(":{window}"));
            }
            let definition = BotDefinition {
                id,
                name,
                adapter_kind: self.kind().into(),
                working_dir: working_dir.into(),
                log_root: None,
                match_conditions,
                capabilities: AdapterCapabilities {
                    process_discovery: CapabilityStatus::Supported,
                    resource_usage: CapabilityStatus::Supported,
                    logs: CapabilityStatus::Unsupported {
                        reason: "Agent logs under /tmp require separate explicit authorization"
                            .into(),
                    },
                    diagnostics: CapabilityStatus::Unsupported {
                        reason: "Grok agent diagnostics are not implemented".into(),
                    },
                },
            };
            match registry.insert(definition) {
                Ok(()) => result.registered += 1,
                Err(error) => result.skipped.push(format!("{uuid}: {error}")),
            }
        }
        result.status = DiscoveryStatus::Available;
        result.reason = format!(
            "registered {} agent(s) from {}",
            result.registered,
            probes.agent_root.display()
        );
        result
    }
}

/// Startup entry point for per-agent discovery. Validates that the operator
/// explicitly opted in and that the two paths are plausible before any read.
pub fn discover_agents_and_register(
    registry: &mut BotRegistry,
    agent_root: Option<&Path>,
    window_assignments: Option<&Path>,
    working_dir: &str,
) -> AgentDiscovery {
    let unavailable = |reason: &str| AgentDiscovery {
        status: DiscoveryStatus::Unavailable,
        registered: 0,
        skipped: Vec::new(),
        reason: reason.into(),
        truncated: false,
    };
    let (Some(agent_root), Some(window_assignments)) = (agent_root, window_assignments) else {
        return unavailable(
            "per-agent discovery is disabled; pass --grok-agent-root and --grok-window-assignments to opt in",
        );
    };
    if !agent_root.is_absolute() || !window_assignments.is_absolute() {
        return unavailable("grok agent discovery paths must be absolute");
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (registry, working_dir);
        unavailable("Grok agent discovery is implemented only for Linux")
    }
    #[cfg(target_os = "linux")]
    {
        GrokAdapter.discover_agents_and_register(
            registry,
            &GrokAgentProbes {
                agent_root: agent_root.to_path_buf(),
                window_assignments: window_assignments.to_path_buf(),
            },
            working_dir,
        )
    }
}
