//! Bounded, fail-closed association between configured Bots and process trees.

use crate::{
    bot::{BotId, BotMatchConditions, BotRegistry, config::MAX_BOTS},
    model::{CgroupResourceUsage, CgroupUnavailableReason, ProcessMetrics},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

/// Associations inspect no more than the process cache limit supported by the collector.
pub const MAX_ASSOCIATION_PROCESSES: usize = 16_384;
/// Association work is intentionally slower than live snapshots and process refreshes.
pub const MIN_ASSOCIATION_INTERVAL: Duration = Duration::from_secs(10);
/// One collector-owned sampler targets registered Bot processes every four
/// seconds. This cadence stays within the design's 3–5 second window.
pub const BOT_RESOURCE_INTERVAL: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_time_unix_seconds: u64,
}

impl ProcessIdentity {
    fn from_metrics(process: &ProcessMetrics) -> Option<Self> {
        (process.pid != 0 && process.start_time_unix_seconds != 0).then_some(Self {
            pid: process.pid,
            start_time_unix_seconds: process.start_time_unix_seconds,
        })
    }
}

/// Which pieces of a bot's virtual desktop were visible in the matched set.
/// A blank value means the sample did not observe a live stack.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopStack {
    pub xvfb: bool,
    pub x11vnc: bool,
    pub exec_daemon: bool,
    /// At least one process matched this bot's DISPLAY.
    pub display_processes: bool,
    pub online: bool,
}

impl DesktopStack {
    fn is_blank(&self) -> bool {
        !self.xvfb && !self.x11vnc && !self.exec_daemon && !self.display_processes && !self.online
    }

    fn observe(name: &str, exe_path: Option<&str>) -> Self {
        let xvfb = name == "Xvfb";
        let x11vnc = name == "x11vnc";
        let exe = exe_path.unwrap_or("");
        let exec_daemon = name == "exec-daemon" || exe.contains("/exec-daemon/node");
        let online = xvfb || x11vnc || exec_daemon;
        Self {
            xvfb,
            x11vnc,
            exec_daemon,
            display_processes: false,
            online,
        }
    }

    fn absorb(&mut self, other: &Self) {
        self.xvfb |= other.xvfb;
        self.x11vnc |= other.x11vnc;
        self.exec_daemon |= other.exec_daemon;
        self.display_processes |= other.display_processes;
        self.online |= other.online || other.display_processes;
    }
}

/// Shared main desktop `:1`. Its RSS is never added to a user bot.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MainDesktopSample {
    pub label: String,
    pub display: String,
    pub online: bool,
    pub xvfb: bool,
    pub x11vnc: bool,
    pub exec_daemon: bool,
    pub process_count: u64,
    pub rss_bytes: u64,
    pub cpu_percent: Option<f64>,
    pub sampled_at_unix_ms: u64,
}

pub fn summarize_main_desktop(
    processes: &[ProcessMetrics],
    env_vars: &EnvVarMap,
    sampled_at_unix_ms: u64,
    display_was_observed: bool,
) -> Option<MainDesktopSample> {
    if !display_was_observed {
        return None;
    }
    let mut sample = MainDesktopSample {
        label: "box 主桌面".into(),
        display: ":1".into(),
        online: false,
        xvfb: false,
        x11vnc: false,
        exec_daemon: false,
        process_count: 0,
        rss_bytes: 0,
        cpu_percent: Some(0.0),
        sampled_at_unix_ms,
    };
    for process in processes {
        let Some(identity) = ProcessIdentity::from_metrics(process) else {
            continue;
        };
        let Some(env) = env_vars.get(&identity) else {
            continue;
        };
        if env.get("DISPLAY").map(String::as_str) != Some(":1") {
            continue;
        }
        sample.process_count = sample.process_count.saturating_add(1);
        sample.rss_bytes = sample.rss_bytes.saturating_add(process.rss_bytes);
        let flags = DesktopStack::observe(&process.name, process.exe_path.as_deref());
        sample.xvfb |= flags.xvfb;
        sample.x11vnc |= flags.x11vnc;
        sample.exec_daemon |= flags.exec_daemon;
        sample.cpu_percent = match (sample.cpu_percent, process.cpu_percent) {
            (Some(total), Some(cpu)) if cpu.is_finite() && cpu >= 0.0 => {
                Some(total + f64::from(cpu))
            }
            _ => None,
        };
    }
    sample.online = sample.process_count > 0;
    Some(sample)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AssociatedProcess {
    pub identity: ProcessIdentity,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub rss_bytes: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AssociationStatus {
    Associated,
    Unmatched,
    Conflict { reason: ConflictReason },
    Unavailable { reason: UnavailableReason },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictReason {
    MultipleMatchingProcesses,
    MultipleBotsForProcess,
    OverlappingProcessTrees,
    AmbiguousParentPid,
    DuplicateProcessIdentity,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    NoSupportedMatchCondition,
    UnsupportedMatchCondition,
    ProcessLimitExceeded,
    ProcessCacheTruncated,
    ProcessIdentityUnavailable,
    RegistryChangedBeforeRescan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "source", content = "value", rename_all = "snake_case")]
pub enum MatchEvidence {
    ExactProcessName(String),
    ParentChildRelationship,
    /// Exact environment key/value equality observed in `/proc/<pid>/environ`.
    /// The value echoes the configured literal, never a secret read at runtime.
    EnvironmentVariable(BTreeMap<String, String>),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RssAccounting {
    ProcessTreeSum {
        shared_memory_may_be_counted_multiple_times: bool,
    },
    /// Sum of every process whose environment matched the Bot's `env`
    /// conditions. Matched processes do not need to share one ancestor.
    ProcessSetSum {
        shared_memory_may_be_counted_multiple_times: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BotProcessAssociation {
    pub bot_id: BotId,
    /// Time of the process snapshot used for this result (may be older when cached).
    pub sampled_at_unix_ms: u64,
    pub status: AssociationStatus,
    pub root: Option<ProcessIdentity>,
    pub match_evidence: Vec<MatchEvidence>,
    pub processes: Vec<AssociatedProcess>,
    /// Sum of each process RSS in the tree or matched set; this is not
    /// exclusive Bot memory.
    pub tree_rss_bytes: Option<u64>,
    /// CPU percent summed over the matched processes when the process set was
    /// sampled. `None` when any member lacks a CPU sample or when association
    /// did not use the process set path.
    #[serde(default)]
    pub process_cpu_percent: Option<f64>,
    pub rss_accounting: Option<RssAccounting>,
    #[serde(default)]
    pub desktop: DesktopStack,
}

impl BotProcessAssociation {
    /// Whether this association used the environment process set path.
    fn is_env_set(&self) -> bool {
        self.match_evidence
            .iter()
            .any(|evidence| matches!(evidence, MatchEvidence::EnvironmentVariable(_)))
    }
}

/// The cgroup usage sample and the exact root process generation it belongs
/// to. `bot_id` remains stable across restarts; `generation` changes with the
/// root PID/start-time pair.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BotResourceSample {
    pub bot_id: BotId,
    pub sampled_at_unix_ms: u64,
    pub generation: Option<ProcessIdentity>,
    pub association: AssociationStatus,
    pub cgroup: CgroupResourceUsage,
    /// Sum of each process RSS in the associated tree, when association
    /// succeeded. This is not exclusive Bot memory: shared pages may be
    /// counted multiple times. `None` when the Bot is not associated.
    #[serde(default)]
    pub tree_rss_bytes: Option<u64>,
    /// Accounting reported by the process association that supplied the RSS.
    #[serde(default)]
    pub rss_accounting: Option<RssAccounting>,
    /// Time of the process snapshot that supplied the RSS, which can precede
    /// this resource sample. Unknown for legacy records or absent RSS.
    #[serde(default)]
    pub tree_rss_sampled_at_unix_ms: Option<u64>,
    /// Number of processes in the matched set or tree when association
    /// succeeded. `None` for records written before this field existed.
    #[serde(default)]
    pub process_count: Option<usize>,
    /// Live desktop stack observed on this bot's matched processes.
    /// Omitted when blank so older history rows stay unchanged.
    #[serde(default, skip_serializing_if = "DesktopStack::is_blank")]
    pub desktop: DesktopStack,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BotAssociationEventKind {
    Registered,
    AssociationChanged,
    AssociationLost,
    ProcessRestarted,
    RegistrationRemoved,
}

/// A persisted event is emitted only when a Bot's association state or process
/// generation changes. It contains no command line or user file data.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct BotAssociationEvent {
    pub bot_id: BotId,
    pub at_unix_ms: u64,
    pub kind: BotAssociationEventKind,
    pub previous_generation: Option<ProcessIdentity>,
    pub generation: Option<ProcessIdentity>,
    pub previous_status: Option<AssociationStatus>,
    pub status: Option<AssociationStatus>,
}

#[derive(Clone, Debug)]
pub struct BotResourceBatch {
    pub sampled_at_unix_ms: u64,
    pub samples: Vec<BotResourceSample>,
    pub events: Vec<BotAssociationEvent>,
}

#[derive(Clone, Debug, PartialEq)]
struct AssociationState {
    generation: Option<ProcessIdentity>,
    last_generation: Option<ProcessIdentity>,
    status: AssociationStatus,
}

/// One reusable, bounded sampler for all registered Bots. It retains at most
/// `MAX_BOTS` association states and delegates per-Bot counter baselines to a
/// single bounded cgroup sampler. Identity validation runs before and after
/// procfs access so a reused PID cannot be attributed to a stale generation.
#[derive(Default)]
pub struct BotResourceSampler {
    last_sample: Option<Instant>,
    cgroup: crate::model::cgroup::CgroupV2Sampler,
    associations: HashMap<BotId, AssociationState>,
}

impl BotResourceSampler {
    pub fn is_due(&self, now: Instant) -> bool {
        self.last_sample
            .is_none_or(|last| now.saturating_duration_since(last) >= BOT_RESOURCE_INTERVAL)
    }

    pub fn sample_from_proc_root(
        &mut self,
        associations: &[BotProcessAssociation],
        now: Instant,
        sampled_at_unix_ms: u64,
        proc_root: &Path,
        mut verify_identities: impl FnMut(&[ProcessIdentity]) -> HashSet<ProcessIdentity>,
    ) -> Option<BotResourceBatch> {
        self.sample_inner(
            associations,
            now,
            sampled_at_unix_ms,
            Some(proc_root),
            &mut verify_identities,
        )
    }

    /// Production path: read target process memberships from Linux `/proc`,
    /// with an explicit unsupported result on other platforms.
    pub fn sample_current_proc(
        &mut self,
        associations: &[BotProcessAssociation],
        now: Instant,
        sampled_at_unix_ms: u64,
        mut verify_identities: impl FnMut(&[ProcessIdentity]) -> HashSet<ProcessIdentity>,
    ) -> Option<BotResourceBatch> {
        self.sample_inner(
            associations,
            now,
            sampled_at_unix_ms,
            None,
            &mut verify_identities,
        )
    }

    fn sample_inner(
        &mut self,
        associations: &[BotProcessAssociation],
        now: Instant,
        sampled_at_unix_ms: u64,
        proc_root: Option<&Path>,
        verify_identities: &mut impl FnMut(&[ProcessIdentity]) -> HashSet<ProcessIdentity>,
    ) -> Option<BotResourceBatch> {
        if !self.is_due(now) {
            return None;
        }
        self.last_sample = Some(now);

        let current_ids = associations
            .iter()
            .take(MAX_BOTS)
            .map(|association| association.bot_id.clone())
            .collect::<HashSet<_>>();
        let removed = self
            .associations
            .keys()
            .filter(|id| !current_ids.contains(*id))
            .cloned()
            .collect::<Vec<_>>();
        let mut events = Vec::with_capacity(MAX_BOTS * 2);
        for bot_id in removed {
            if let Some(previous) = self.associations.remove(&bot_id) {
                self.cgroup.reset_baseline(bot_id.as_str());
                events.push(BotAssociationEvent {
                    bot_id,
                    at_unix_ms: sampled_at_unix_ms,
                    kind: BotAssociationEventKind::RegistrationRemoved,
                    previous_generation: previous.last_generation,
                    generation: None,
                    previous_status: Some(previous.status),
                    status: None,
                });
            }
        }

        let roots = associations
            .iter()
            .take(MAX_BOTS)
            .filter(|association| association.status == AssociationStatus::Associated)
            .filter_map(|association| association.root)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        let valid_before = if roots.is_empty() {
            HashSet::new()
        } else {
            verify_identities(&roots)
        };

        let mut samples = Vec::with_capacity(associations.len().min(MAX_BOTS));
        let mut sampled_roots = HashMap::with_capacity(associations.len().min(MAX_BOTS));
        for association in associations.iter().take(MAX_BOTS) {
            let env_set = association.is_env_set();
            let root = association.root;
            let mut status = association.status.clone();
            let mut generation = if status == AssociationStatus::Associated {
                root
            } else {
                None
            };
            let cgroup = if status == AssociationStatus::Associated && env_set {
                // Environment process sets have no single cgroup membership;
                // fold the matched set's RSS and CPU into the resource fields
                // so history, diagnosis and the UI can consume them directly.
                sampled_roots.remove(&association.bot_id);
                match association.tree_rss_bytes {
                    Some(rss_bytes) => CgroupResourceUsage::Available {
                        metrics: crate::model::CgroupResourceMetrics {
                            sampled_at_unix_ms: association.sampled_at_unix_ms,
                            scope: crate::model::CgroupResourceScope::Current {
                                path: "process-set".into(),
                            },
                            cpu_usage_usec_total: 0,
                            cpu_percent: association.process_cpu_percent,
                            memory_current_bytes: rss_bytes,
                            memory_limit_bytes: None,
                        },
                    },
                    None => CgroupResourceUsage::Unavailable {
                        reason: CgroupUnavailableReason::MissingData,
                    },
                }
            } else if status == AssociationStatus::Associated {
                match root {
                    Some(identity) if valid_before.contains(&identity) => {
                        if self
                            .associations
                            .get(&association.bot_id)
                            .is_some_and(|previous| previous.generation != Some(identity))
                        {
                            self.cgroup.reset_baseline(association.bot_id.as_str());
                        }
                        sampled_roots.insert(association.bot_id.clone(), identity);
                        if let Some(proc_root) = proc_root {
                            self.cgroup.sample_process_from_proc_root(
                                proc_root,
                                identity.pid,
                                association.bot_id.as_str(),
                                now,
                                sampled_at_unix_ms,
                            )
                        } else {
                            self.cgroup.sample_process_current(
                                identity.pid,
                                association.bot_id.as_str(),
                                now,
                                sampled_at_unix_ms,
                            )
                        }
                    }
                    _ => {
                        status = AssociationStatus::Unavailable {
                            reason: UnavailableReason::ProcessIdentityUnavailable,
                        };
                        CgroupResourceUsage::Unavailable {
                            reason: CgroupUnavailableReason::MissingData,
                        }
                    }
                }
            } else {
                CgroupResourceUsage::Unavailable {
                    reason: CgroupUnavailableReason::MissingData,
                }
            };
            generation = (status == AssociationStatus::Associated)
                .then_some(generation)
                .flatten();
            let (tree_rss_bytes, rss_accounting, tree_rss_sampled_at_unix_ms, process_count) =
                if status == AssociationStatus::Associated && association.tree_rss_bytes.is_some() {
                    (
                        association.tree_rss_bytes,
                        association.rss_accounting.clone(),
                        Some(association.sampled_at_unix_ms),
                        Some(association.processes.len()),
                    )
                } else {
                    (None, None, None, None)
                };
            let desktop = if status == AssociationStatus::Associated {
                association.desktop.clone()
            } else {
                DesktopStack::default()
            };
            samples.push(BotResourceSample {
                bot_id: association.bot_id.clone(),
                sampled_at_unix_ms,
                generation,
                association: status,
                cgroup,
                tree_rss_bytes,
                rss_accounting,
                tree_rss_sampled_at_unix_ms,
                process_count,
                desktop,
            });
        }

        let valid_after = if roots.is_empty() {
            HashSet::new()
        } else {
            verify_identities(&roots)
        };
        for sample in &mut samples {
            let Some(identity) = sampled_roots.get(&sample.bot_id).copied() else {
                continue;
            };
            if !valid_after.contains(&identity) {
                self.cgroup.reset_baseline(sample.bot_id.as_str());
                sample.generation = None;
                sample.association = AssociationStatus::Unavailable {
                    reason: UnavailableReason::ProcessIdentityUnavailable,
                };
                sample.cgroup = CgroupResourceUsage::Unavailable {
                    reason: CgroupUnavailableReason::MissingData,
                };
                sample.tree_rss_bytes = None;
                sample.rss_accounting = None;
                sample.tree_rss_sampled_at_unix_ms = None;
                sample.process_count = None;
                sample.desktop = DesktopStack::default();
            }
        }

        for sample in &samples {
            let previous = self.associations.get(&sample.bot_id);
            let state = AssociationState {
                generation: sample.generation,
                last_generation: sample
                    .generation
                    .or_else(|| previous.and_then(|value| value.last_generation)),
                status: sample.association.clone(),
            };
            let previous = self
                .associations
                .insert(sample.bot_id.clone(), state.clone());
            if previous.as_ref() == Some(&state) {
                continue;
            }
            // A process set has no generation; restarting a member process
            // only changes membership, which is visible via process_count.
            let kind = if sample.generation.is_none()
                && previous.as_ref().is_some_and(|value| {
                    matches!(value.status, AssociationStatus::Associated)
                        && value.generation.is_none()
                })
                && matches!(sample.association, AssociationStatus::Associated)
            {
                BotAssociationEventKind::AssociationChanged
            } else {
                event_kind(previous.as_ref(), Some(&state))
            };
            events.push(BotAssociationEvent {
                bot_id: sample.bot_id.clone(),
                at_unix_ms: sampled_at_unix_ms,
                kind,
                previous_generation: previous.as_ref().and_then(|value| value.last_generation),
                generation: state.generation,
                previous_status: previous.map(|value| value.status),
                status: Some(state.status),
            });
        }

        Some(BotResourceBatch {
            sampled_at_unix_ms,
            samples,
            events,
        })
    }
}

fn event_kind(
    previous: Option<&AssociationState>,
    current: Option<&AssociationState>,
) -> BotAssociationEventKind {
    match (previous, current) {
        (None, Some(_)) => BotAssociationEventKind::Registered,
        (Some(previous), Some(current)) => match (previous.last_generation, current.generation) {
            (Some(before), Some(after)) if before != after => {
                BotAssociationEventKind::ProcessRestarted
            }
            (Some(_), None) => BotAssociationEventKind::AssociationLost,
            _ => BotAssociationEventKind::AssociationChanged,
        },
        (Some(_), None) => BotAssociationEventKind::RegistrationRemoved,
        (None, None) => BotAssociationEventKind::AssociationChanged,
    }
}

/// Environment values keyed by process identity, extracted by the collector
/// from `/proc/<pid>/environ`. Only configured keys appear; nothing else is
/// retained.
pub type EnvVarMap = HashMap<ProcessIdentity, HashMap<String, String>>;

/// Match configured Bots against one complete, bounded process snapshot.
/// `env_vars` carries the collector-extracted configured keys per process;
/// it is empty when no Bot requests environment matching.
pub fn associate_bots(
    registry: &BotRegistry,
    processes: &[ProcessMetrics],
    total_visible: usize,
    sampled_at_unix_ms: u64,
    env_vars: &EnvVarMap,
) -> Vec<BotProcessAssociation> {
    if total_visible > MAX_ASSOCIATION_PROCESSES || processes.len() > MAX_ASSOCIATION_PROCESSES {
        return unavailable_all(
            registry,
            sampled_at_unix_ms,
            UnavailableReason::ProcessLimitExceeded,
        );
    }
    if total_visible > processes.len() {
        return unavailable_all(
            registry,
            sampled_at_unix_ms,
            UnavailableReason::ProcessCacheTruncated,
        );
    }

    let topology = ProcessTopology::new(processes);
    let mut results = Vec::with_capacity(registry.bots().len());
    let mut tree_identities = Vec::with_capacity(registry.bots().len());
    let mut root_owners: HashMap<ProcessIdentity, Vec<usize>> = HashMap::new();
    let mut set_identities: Vec<Option<Vec<ProcessIdentity>>> =
        Vec::with_capacity(registry.bots().len());

    for bot in registry.bots() {
        let conditions = &bot.match_conditions;
        if conditions.systemd_unit.is_some() || conditions.cgroup.is_some() {
            results.push(empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Unavailable {
                    reason: UnavailableReason::UnsupportedMatchCondition,
                },
            ));
            tree_identities.push(None);
            set_identities.push(None);
            continue;
        }
        // Environment matching takes precedence: it describes a process set,
        // not a single root. Combining it with a process name would be
        // ambiguous, so the name is ignored once env keys are configured.
        if !conditions.env.is_empty() {
            let result =
                associate_env_set(bot, conditions, processes, env_vars, sampled_at_unix_ms);
            let identities = (result.status == AssociationStatus::Associated).then(|| {
                result
                    .processes
                    .iter()
                    .map(|process| process.identity)
                    .collect::<Vec<_>>()
            });
            tree_identities.push(None);
            set_identities.push(identities);
            results.push(result);
            continue;
        }
        let Some(process_name) = conditions.process_name.as_deref() else {
            results.push(empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Unavailable {
                    reason: UnavailableReason::NoSupportedMatchCondition,
                },
            ));
            tree_identities.push(None);
            set_identities.push(None);
            continue;
        };

        let candidates = processes
            .iter()
            .enumerate()
            .filter(|(_, process)| process.name == process_name)
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            results.push(empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Unmatched,
            ));
            tree_identities.push(None);
            set_identities.push(None);
            continue;
        }
        if candidates.len() != 1 {
            results.push(empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Conflict {
                    reason: ConflictReason::MultipleMatchingProcesses,
                },
            ));
            tree_identities.push(None);
            set_identities.push(None);
            continue;
        }

        let root_index = candidates[0];
        let Some(root) = ProcessIdentity::from_metrics(&processes[root_index]) else {
            results.push(empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Unavailable {
                    reason: UnavailableReason::ProcessIdentityUnavailable,
                },
            ));
            tree_identities.push(None);
            set_identities.push(None);
            continue;
        };
        root_owners.entry(root).or_default().push(results.len());
        match topology.subtree(root_index) {
            Ok(indices) => {
                let identities = indices
                    .iter()
                    .filter_map(|index| ProcessIdentity::from_metrics(&processes[*index]))
                    .collect::<Vec<_>>();
                if identities.len() != indices.len() {
                    results.push(empty_result(
                        bot.id.clone(),
                        sampled_at_unix_ms,
                        AssociationStatus::Unavailable {
                            reason: UnavailableReason::ProcessIdentityUnavailable,
                        },
                    ));
                    tree_identities.push(None);
                    set_identities.push(None);
                    continue;
                }
                let associated = indices
                    .iter()
                    .map(|index| {
                        let process = &processes[*index];
                        AssociatedProcess {
                            identity: ProcessIdentity::from_metrics(process)
                                .expect("identity checked above"),
                            parent_pid: process.parent_pid,
                            name: process.name.clone(),
                            rss_bytes: process.rss_bytes,
                        }
                    })
                    .collect::<Vec<_>>();
                let tree_rss_bytes = associated.iter().fold(0u64, |total, process| {
                    total.saturating_add(process.rss_bytes)
                });
                let mut match_evidence =
                    vec![MatchEvidence::ExactProcessName(process_name.to_owned())];
                if associated.len() > 1 {
                    match_evidence.push(MatchEvidence::ParentChildRelationship);
                }
                let mut desktop = DesktopStack::default();
                for process in &associated {
                    let mut flags = DesktopStack::observe(&process.name, None);
                    flags.display_processes = true;
                    flags.online = true;
                    desktop.absorb(&flags);
                }
                results.push(BotProcessAssociation {
                    bot_id: bot.id.clone(),
                    sampled_at_unix_ms,
                    status: AssociationStatus::Associated,
                    root: Some(root),
                    match_evidence,
                    processes: associated,
                    tree_rss_bytes: Some(tree_rss_bytes),
                    process_cpu_percent: None,
                    rss_accounting: Some(RssAccounting::ProcessTreeSum {
                        shared_memory_may_be_counted_multiple_times: true,
                    }),
                    desktop,
                });
                tree_identities.push(Some(identities));
                set_identities.push(None);
            }
            Err(reason) => {
                results.push(empty_result(
                    bot.id.clone(),
                    sampled_at_unix_ms,
                    AssociationStatus::Conflict { reason },
                ));
                tree_identities.push(None);
                set_identities.push(None);
            }
        }
    }

    for owners in root_owners.values().filter(|owners| owners.len() > 1) {
        for owner in owners {
            mark_conflict(&mut results[*owner], ConflictReason::MultipleBotsForProcess);
            tree_identities[*owner] = None;
        }
    }

    // Env-matched sets claim each matching process. A PID claimed by two env
    // Bots is a conflict; a PID claimed by an env Bot and a name-tree Bot is
    // also a conflict so ownership stays exclusive.
    let mut process_owners: HashMap<ProcessIdentity, Vec<usize>> = HashMap::new();
    for (owner, identities) in tree_identities.iter().enumerate() {
        if let Some(identities) = identities {
            for identity in identities {
                process_owners.entry(*identity).or_default().push(owner);
            }
        }
    }
    for (owner, identities) in set_identities.iter().enumerate() {
        if let Some(identities) = identities {
            for identity in identities {
                process_owners.entry(*identity).or_default().push(owner);
            }
        }
    }
    for owners in process_owners.values().filter(|owners| owners.len() > 1) {
        for owner in owners {
            let reason = if tree_identities[*owner].is_some() {
                if results[*owner]
                    .match_evidence
                    .iter()
                    .any(|evidence| matches!(evidence, MatchEvidence::EnvironmentVariable(_)))
                {
                    ConflictReason::MultipleBotsForProcess
                } else {
                    ConflictReason::OverlappingProcessTrees
                }
            } else {
                ConflictReason::MultipleBotsForProcess
            };
            mark_conflict(&mut results[*owner], reason);
        }
    }
    results
}

/// Associate every process whose extracted environment exactly matches all
/// configured keys. There is no single root process, so `root` stays `None`
/// and the association reports a process set instead of a tree.
fn associate_env_set(
    bot: &crate::bot::BotDefinition,
    conditions: &BotMatchConditions,
    processes: &[ProcessMetrics],
    env_vars: &EnvVarMap,
    sampled_at_unix_ms: u64,
) -> BotProcessAssociation {
    // The shared box desktop is not a user bot. Refuse the match entirely so
    // its RSS cannot land on a grok-agent or any other registered bot.
    if conditions.env.get("DISPLAY").map(String::as_str) == Some(":1") {
        return empty_result(
            bot.id.clone(),
            sampled_at_unix_ms,
            AssociationStatus::Unmatched,
        );
    }
    let mut associated = Vec::new();
    let mut desktop = DesktopStack::default();
    let mut cpu_total = Some(0.0f64);
    for process in processes {
        let Some(identity) = ProcessIdentity::from_metrics(process) else {
            continue;
        };
        let Some(observed) = env_vars.get(&identity) else {
            continue;
        };
        let matches = conditions
            .env
            .iter()
            .all(|(key, value)| observed.get(key) == Some(value));
        if !matches {
            continue;
        }
        cpu_total = match (cpu_total, process.cpu_percent) {
            (Some(total), Some(cpu)) if cpu.is_finite() && cpu >= 0.0 => {
                Some(total + f64::from(cpu))
            }
            _ => None,
        };
        associated.push(AssociatedProcess {
            identity,
            parent_pid: process.parent_pid,
            name: process.name.clone(),
            rss_bytes: process.rss_bytes,
        });
        let mut flags = DesktopStack::observe(&process.name, process.exe_path.as_deref());
        flags.display_processes = true;
        flags.online = true;
        desktop.absorb(&flags);
    }
    if associated.is_empty() {
        return empty_result(
            bot.id.clone(),
            sampled_at_unix_ms,
            AssociationStatus::Unmatched,
        );
    }
    associated.sort_unstable_by_key(|process| {
        (
            process.identity.pid,
            process.identity.start_time_unix_seconds,
        )
    });
    let rss_bytes = associated.iter().fold(0u64, |total, process| {
        total.saturating_add(process.rss_bytes)
    });
    let evidence = MatchEvidence::EnvironmentVariable(
        conditions
            .env
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    BotProcessAssociation {
        bot_id: bot.id.clone(),
        sampled_at_unix_ms,
        status: AssociationStatus::Associated,
        root: None,
        match_evidence: vec![evidence],
        processes: associated,
        tree_rss_bytes: Some(rss_bytes),
        process_cpu_percent: cpu_total,
        rss_accounting: Some(RssAccounting::ProcessSetSum {
            shared_memory_may_be_counted_multiple_times: true,
        }),
        desktop,
    }
}

/// Caches association results and limits expensive scans to one per 10 seconds.
#[derive(Default)]
pub struct BotProcessAssociationScanner {
    last_scan: Option<Instant>,
    registry: Option<BotRegistry>,
    sampled_at_unix_ms: u64,
    cached: Arc<Vec<BotProcessAssociation>>,
}

impl BotProcessAssociationScanner {
    /// All environment keys requested by any registered Bot, sorted and
    /// deduplicated. The collector reads exactly these keys per process.
    pub fn required_env_keys(registry: &BotRegistry) -> Vec<String> {
        let mut keys = registry
            .bots()
            .iter()
            .flat_map(|bot| bot.match_conditions.env_keys())
            .collect::<Vec<_>>();
        keys.sort_unstable();
        keys.dedup();
        keys.truncate(crate::bot::config::MAX_ENV_MATCH_KEYS * MAX_BOTS);
        keys
    }

    pub fn scan(
        &mut self,
        registry: &BotRegistry,
        processes: &[ProcessMetrics],
        total_visible: usize,
        sampled_at_unix_ms: u64,
        now: Instant,
        env_vars: &EnvVarMap,
    ) -> Arc<Vec<BotProcessAssociation>> {
        let due = self
            .last_scan
            .is_none_or(|last| now.saturating_duration_since(last) >= MIN_ASSOCIATION_INTERVAL);
        let same_registry = self.registry.as_ref() == Some(registry);
        if !due {
            if same_registry {
                return self.cached.clone();
            }
            return Arc::new(unavailable_all(
                registry,
                sampled_at_unix_ms,
                UnavailableReason::RegistryChangedBeforeRescan,
            ));
        }
        if same_registry && self.sampled_at_unix_ms == sampled_at_unix_ms {
            return self.cached.clone();
        }

        self.cached = Arc::new(associate_bots(
            registry,
            processes,
            total_visible,
            sampled_at_unix_ms,
            env_vars,
        ));
        self.registry = Some(registry.clone());
        self.sampled_at_unix_ms = sampled_at_unix_ms;
        self.last_scan = Some(now);
        self.cached.clone()
    }
}

struct ProcessTopology<'a> {
    processes: &'a [ProcessMetrics],
    by_pid: HashMap<u32, Vec<usize>>,
    children_by_parent: HashMap<u32, Vec<usize>>,
    duplicate_identities: HashSet<ProcessIdentity>,
}

impl<'a> ProcessTopology<'a> {
    fn new(processes: &'a [ProcessMetrics]) -> Self {
        let mut by_pid: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut children_by_parent: HashMap<u32, Vec<usize>> = HashMap::new();
        let mut identity_count: HashMap<ProcessIdentity, usize> = HashMap::new();
        for (index, process) in processes.iter().enumerate() {
            by_pid.entry(process.pid).or_default().push(index);
            if let Some(parent_pid) = process.parent_pid {
                children_by_parent
                    .entry(parent_pid)
                    .or_default()
                    .push(index);
            }
            if let Some(identity) = ProcessIdentity::from_metrics(process) {
                *identity_count.entry(identity).or_default() += 1;
            }
        }
        let duplicate_identities = identity_count
            .into_iter()
            .filter_map(|(identity, count)| (count > 1).then_some(identity))
            .collect();
        Self {
            processes,
            by_pid,
            children_by_parent,
            duplicate_identities,
        }
    }

    fn subtree(&self, root_index: usize) -> Result<Vec<usize>, ConflictReason> {
        let mut queue = VecDeque::from([root_index]);
        let mut visited = HashSet::new();
        let mut indices = Vec::new();
        while let Some(index) = queue.pop_front() {
            let process = &self.processes[index];
            let identity = ProcessIdentity::from_metrics(process)
                .ok_or(ConflictReason::DuplicateProcessIdentity)?;
            if self.duplicate_identities.contains(&identity) {
                return Err(ConflictReason::DuplicateProcessIdentity);
            }
            if !visited.insert(identity) {
                continue;
            }
            indices.push(index);
            if self
                .by_pid
                .get(&process.pid)
                .is_some_and(|owners| owners.len() != 1)
            {
                return Err(ConflictReason::AmbiguousParentPid);
            }
            if let Some(children) = self.children_by_parent.get(&process.pid) {
                queue.extend(children.iter().copied());
            }
        }
        indices.sort_unstable_by_key(|index| {
            (
                self.processes[*index].pid,
                self.processes[*index].start_time_unix_seconds,
            )
        });
        Ok(indices)
    }
}

fn empty_result(
    bot_id: BotId,
    sampled_at_unix_ms: u64,
    status: AssociationStatus,
) -> BotProcessAssociation {
    BotProcessAssociation {
        bot_id,
        sampled_at_unix_ms,
        status,
        root: None,
        match_evidence: Vec::new(),
        processes: Vec::new(),
        tree_rss_bytes: None,
        process_cpu_percent: None,
        rss_accounting: None,
        desktop: DesktopStack::default(),
    }
}

fn unavailable_all(
    registry: &BotRegistry,
    sampled_at_unix_ms: u64,
    reason: UnavailableReason,
) -> Vec<BotProcessAssociation> {
    registry
        .bots()
        .iter()
        .map(|bot| {
            empty_result(
                bot.id.clone(),
                sampled_at_unix_ms,
                AssociationStatus::Unavailable { reason },
            )
        })
        .collect()
}

fn mark_conflict(result: &mut BotProcessAssociation, reason: ConflictReason) {
    result.status = AssociationStatus::Conflict { reason };
    result.root = None;
    result.match_evidence.clear();
    result.processes.clear();
    result.tree_rss_bytes = None;
    result.rss_accounting = None;
    result.desktop = DesktopStack::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    };
    use std::collections::HashMap;

    fn bot(id: &str, display: &str) -> BotDefinition {
        let mut conditions = BotMatchConditions::default();
        conditions.env.insert("DISPLAY".into(), display.into());
        BotDefinition {
            id: BotId::new(id).unwrap(),
            name: id.into(),
            adapter_kind: "grok".into(),
            working_dir: String::new(),
            log_root: None,
            match_conditions: conditions,
            capabilities: AdapterCapabilities {
                process_discovery: CapabilityStatus::Supported,
                resource_usage: CapabilityStatus::Supported,
                logs: CapabilityStatus::Unsupported {
                    reason: "test".into(),
                },
                diagnostics: CapabilityStatus::Unsupported {
                    reason: "test".into(),
                },
            },
        }
    }

    fn process(pid: u32, name: &str, rss: u64, exe: Option<&str>) -> ProcessMetrics {
        ProcessMetrics {
            pid,
            parent_pid: None,
            start_time_unix_seconds: 10,
            name: name.into(),
            command_hint: None,
            exe_path: exe.map(str::to_owned),
            cwd: None,
            status: "Running".into(),
            cpu_percent: Some(5.0),
            rss_bytes: rss,
            virtual_memory_bytes: rss,
            user_id: None,
        }
    }

    fn env(pid: u32, display: &str) -> (ProcessIdentity, HashMap<String, String>) {
        (
            ProcessIdentity {
                pid,
                start_time_unix_seconds: 10,
            },
            HashMap::from([("DISPLAY".into(), display.into())]),
        )
    }

    #[test]
    fn main_desktop_rss_is_not_attributed_to_a_user_bot() {
        let registry = BotRegistry::new(vec![
            bot("grok-agent-aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", ":1"),
            bot("grok-agent-bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", ":3"),
        ])
        .unwrap();
        let processes = vec![
            process(1, "Xvfb", 2_000, None),
            process(2, "node", 500, Some("/exec-daemon/node")),
            process(3, "bash", 100, None),
        ];
        let env_vars = HashMap::from([env(1, ":1"), env(2, ":1"), env(3, ":3")]);
        let associations = associate_bots(&registry, &processes, 3, 1_000, &env_vars);
        let main = associations
            .iter()
            .find(|item| item.bot_id.as_str().contains("aaaaaaaa"))
            .unwrap();
        assert_eq!(main.status, AssociationStatus::Unmatched);
        assert_eq!(main.tree_rss_bytes, None);
        let user = associations
            .iter()
            .find(|item| item.bot_id.as_str().contains("bbbbbbbb"))
            .unwrap();
        assert_eq!(user.status, AssociationStatus::Associated);
        assert_eq!(user.tree_rss_bytes, Some(100));
        assert!(!user.desktop.xvfb);
        assert!(user.desktop.online);
        let desktop = summarize_main_desktop(&processes, &env_vars, 1_000, true).unwrap();
        assert_eq!(desktop.label, "box 主桌面");
        assert_eq!(desktop.display, ":1");
        assert_eq!(desktop.rss_bytes, 2_500);
        assert!(desktop.xvfb);
        assert!(desktop.exec_daemon);
        assert!(desktop.online);
        assert!(summarize_main_desktop(&processes, &env_vars, 1_000, false).is_none());
    }
}
