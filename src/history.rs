//! Bounded system history. A single worker owns SQLite and all synchronous I/O.
use crate::audit::{AuditItem, AuditQuery, AuditResult};
use crate::bot::process::{BotAssociationEvent, BotResourceBatch, BotResourceSample};
use crate::model::{ProcessIdentity, ProcessMetrics, Snapshot, SystemMetrics};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    sync::mpsc as std_mpsc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::{Semaphore, oneshot};

pub const DAY_MS: u64 = 86_400_000;
pub const INTERVAL_MS: u64 = 10_000;
pub const PROCESS_HISTORY_INTERVAL_MS: u64 = 30_000;
pub const PROCESS_HISTORY_TOP_N: usize = 10;
pub const PROCESS_HISTORY_RETENTION_DAYS: u16 = 30;
/// Bot cgroups are sampled by the collector every four seconds and persisted
/// once per 30-second bucket.
pub const BOT_HISTORY_INTERVAL_MS: u64 = 30_000;
/// Retain at most 4096 resource points and 128 association events per Bot.
pub const BOT_HISTORY_MAX_SAMPLES_PER_BOT: usize = 4_096;
pub const BOT_HISTORY_MAX_EVENTS_PER_BOT: usize = 128;
pub const BOT_HISTORY_QUERY_LIMIT: usize = 2_000;
const BOT_HISTORY_EVENT_QUERY_LIMIT: usize = 512;
const MAX_BOT_HISTORY_JSON_BYTES: usize = 16_384;
const MAX_BOT_HISTORY_BATCH_BYTES: usize = 512 * 1024;
const METRIC_FRESHNESS_MS: u64 = INTERVAL_MS * 2;
const MAX_HISTORY_NETWORKS: usize = 16;
const MAX_HISTORY_DISKS: usize = 16;
const MAX_HISTORY_LABEL_BYTES: usize = 64;
const TIERS: [u64; 4] = [INTERVAL_MS, 60_000, 300_000, 3_600_000];
const QUEUE_LIMIT: usize = 64;
const SOURCE_LIMIT: usize = 11_000;
const SQL_OPERATION_BUDGET: Duration = Duration::from_millis(750);
const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_millis(250);
const SHUTDOWN_DRAIN_BUDGET: Duration = Duration::from_millis(1_500);
const SHUTDOWN_WAIT_LIMIT: Duration = Duration::from_secs(3);
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(100);
const RETENTION_ROWS_PER_TIER: usize = 64;
const RETENTION_BATCH_ROWS: usize = RETENTION_ROWS_PER_TIER * TIERS.len();
const PROCESS_RETENTION_BUCKETS_PER_BATCH: usize = 64;
const BOT_SAMPLE_RETENTION_ROWS_PER_BATCH: usize = 128;
const BOT_EVENT_RETENTION_ROWS_PER_BATCH: usize = 128;
const RETENTION_VACUUM_PAGES: usize = 64;
const RETENTION_OPERATION_BUDGET: Duration = Duration::from_millis(200);
const RETENTION_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const RETENTION_STATUS_HISTORY_LIMIT: usize = 32;
const QUERY_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
const PROCESS_HISTORY_QUERY_LIMIT: usize = 2_000;
const SUBMISSION_GATE_CLOSED: usize = 1_usize << (usize::BITS - 1);
const SUBMISSION_GATE_COUNT_MASK: usize = SUBMISSION_GATE_CLOSED - 1;
const APPLICATION_ID: i64 = 0x42564f50;
// V4 adds the actor column to operation_audit.
const SCHEMA_VERSION: i64 = 4;
const PRE_AUDIT_SCHEMA_VERSION: i64 = 2;
const FINAL_PAGE_LIMIT: i64 = 65_536;
// The rebuild can hold both bounded 256 MiB copies plus 256 pages of B-tree slack.
const MIGRATION_PAGE_LIMIT: i64 = FINAL_PAGE_LIMIT * 2 + 256;
#[cfg(test)]
const MIGRATION_TEST_PAUSE_ENV: &str = "BOT_VM_OPS_TEST_MIGRATION_PAUSE_PATH";
#[cfg(test)]
static TEST_DROP_LOG_REACHED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug)]
pub struct HistoryConfig {
    pub path: PathBuf,
    pub retention_days: u16,
}

impl HistoryConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=365).contains(&self.retention_days),
            "history retention must be between 1 and 365 days"
        );
        ensure!(
            self.path.file_name().is_some(),
            "history database must name a file"
        );
        Ok(())
    }
}

/// Protect SQLite's auxiliary files from the application's file manager, too.
pub fn protected_paths(path: &Path) -> Vec<PathBuf> {
    // Auxiliary files may not exist yet. Resolve their parent before deriving
    // names so aliases such as macOS /var -> /private/var remain protected.
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = parent
        .canonicalize()
        .ok()
        .zip(path.file_name())
        .map(|(parent, name)| parent.join(name))
        .unwrap_or_else(|| path.to_path_buf());
    ["", "-wal", "-shm", "-journal", ".lock"]
        .map(|suffix| {
            let mut value = path.as_os_str().to_owned();
            value.push(suffix);
            PathBuf::from(value)
        })
        .into()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct MetricSummary {
    pub average: Option<f64>,
    pub peak: Option<f64>,
    pub samples: u32,
}

impl MetricSummary {
    fn sample(value: Option<f64>) -> Self {
        match value.filter(|v| v.is_finite() && *v >= 0.0) {
            Some(value) => Self {
                average: Some(value),
                peak: Some(value),
                samples: 1,
            },
            None => Self::default(),
        }
    }

    fn merge(&mut self, other: &Self) {
        if other.samples == 0 {
            return;
        }
        let count = self.samples + other.samples;
        self.average = Some(
            (self.average.unwrap_or(0.0) * f64::from(self.samples)
                + other.average.unwrap_or(0.0) * f64::from(other.samples))
                / f64::from(count),
        );
        self.peak = self.peak.into_iter().chain(other.peak).reduce(f64::max);
        self.samples = count;
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct NetworkHistory {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub sampled_at_unix_ms: u64,
    #[serde(default)]
    pub observations: u32,
    pub received_bytes_per_second: MetricSummary,
    pub transmitted_bytes_per_second: MetricSummary,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct DiskHistory {
    pub id: String,
    pub name: String,
    pub mount_point: String,
    #[serde(default)]
    pub sampled_at_unix_ms: u64,
    #[serde(default)]
    pub observations: u32,
    pub read_bytes_per_second: MetricSummary,
    pub written_bytes_per_second: MetricSummary,
    #[serde(default)]
    pub capacity_sampled_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub total_bytes: MetricSummary,
    #[serde(default)]
    pub available_bytes: MetricSummary,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryPoint {
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
    pub samples: u32,
    pub cpu_percent: MetricSummary,
    pub memory_percent: MetricSummary,
    pub memory_used_bytes: MetricSummary,
    pub memory_total_bytes: MetricSummary,
    pub swap_percent: MetricSummary,
    pub swap_used_bytes: MetricSummary,
    pub swap_total_bytes: MetricSummary,
    pub load_average: [MetricSummary; 3],
    // Additive fields default cleanly when older v2 JSON rows are read.
    #[serde(default)]
    pub process_count: MetricSummary,
    #[serde(default)]
    pub networks: Vec<NetworkHistory>,
    #[serde(default)]
    pub disks: Vec<DiskHistory>,
    #[serde(default)]
    pub networks_truncated: bool,
    #[serde(default)]
    pub disks_truncated: bool,
}

impl HistoryPoint {
    fn sample(system: &SystemMetrics) -> Self {
        Self::sample_with_disk_capacity(system, 0, false)
    }

    fn sample_with_disk_capacity(
        system: &SystemMetrics,
        capacity_sampled_at_unix_ms: u64,
        include_capacity: bool,
    ) -> Self {
        let from = system.sampled_at_unix_ms / INTERVAL_MS * INTERVAL_MS;
        let percentage = |used: Option<u64>, total: Option<u64>| {
            used.zip(total)
                .filter(|(_, total)| *total > 0)
                .map(|(used, total)| (used as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
        };
        Self {
            from_unix_ms: from,
            to_unix_ms: from + INTERVAL_MS,
            samples: 1,
            cpu_percent: MetricSummary::sample(system.cpu_percent.map(f64::from)),
            memory_percent: MetricSummary::sample(percentage(
                system.memory_used_bytes,
                system.memory_total_bytes,
            )),
            memory_used_bytes: MetricSummary::sample(system.memory_used_bytes.map(|v| v as f64)),
            memory_total_bytes: MetricSummary::sample(system.memory_total_bytes.map(|v| v as f64)),
            swap_percent: MetricSummary::sample(percentage(
                system.swap_used_bytes,
                system.swap_total_bytes,
            )),
            swap_used_bytes: MetricSummary::sample(system.swap_used_bytes.map(|v| v as f64)),
            swap_total_bytes: MetricSummary::sample(system.swap_total_bytes.map(|v| v as f64)),
            load_average: system.load_average.map(|v| MetricSummary::sample(Some(v))),
            process_count: MetricSummary::default(),
            networks: history_networks(system),
            disks: history_disks(system, capacity_sampled_at_unix_ms, include_capacity),
            networks_truncated: system.networks.len() > MAX_HISTORY_NETWORKS,
            disks_truncated: system.disks.len() > MAX_HISTORY_DISKS,
        }
    }

    #[cfg(test)]
    fn sample_snapshot(snapshot: &Snapshot) -> Self {
        Self::sample_snapshot_with_disk_capacity(
            snapshot,
            snapshot.system.disks_sampled_at_unix_ms,
            true,
        )
    }

    fn sample_snapshot_with_disk_capacity(
        snapshot: &Snapshot,
        capacity_sampled_at_unix_ms: u64,
        include_capacity: bool,
    ) -> Self {
        let mut point = Self::sample_with_disk_capacity(
            &snapshot.system,
            capacity_sampled_at_unix_ms,
            include_capacity,
        );
        let sampled_at = snapshot.processes_sampled_at_unix_ms;
        let now = snapshot.system.sampled_at_unix_ms;
        let fresh = sampled_at > 0
            && sampled_at <= now
            && now.saturating_sub(sampled_at) <= METRIC_FRESHNESS_MS;
        point.process_count =
            MetricSummary::sample(fresh.then_some(snapshot.processes_total as f64));
        point
    }

    fn merge(&mut self, other: &Self) {
        self.samples += other.samples;
        self.cpu_percent.merge(&other.cpu_percent);
        self.memory_percent.merge(&other.memory_percent);
        self.memory_used_bytes.merge(&other.memory_used_bytes);
        self.memory_total_bytes.merge(&other.memory_total_bytes);
        self.swap_percent.merge(&other.swap_percent);
        self.swap_used_bytes.merge(&other.swap_used_bytes);
        self.swap_total_bytes.merge(&other.swap_total_bytes);
        for (left, right) in self.load_average.iter_mut().zip(&other.load_average) {
            left.merge(right);
        }
        self.process_count.merge(&other.process_count);
        merge_networks(
            &mut self.networks,
            &other.networks,
            &mut self.networks_truncated,
        );
        merge_disks(&mut self.disks, &other.disks, &mut self.disks_truncated);
        self.networks_truncated |= other.networks_truncated;
        self.disks_truncated |= other.disks_truncated;
    }
}

fn history_networks(system: &SystemMetrics) -> Vec<NetworkHistory> {
    let mut networks = system
        .networks
        .iter()
        .take(MAX_HISTORY_NETWORKS)
        .map(|network| NetworkHistory {
            id: stable_id(&network.name),
            name: history_label(&network.name),
            sampled_at_unix_ms: system.sampled_at_unix_ms,
            observations: 1,
            received_bytes_per_second: MetricSummary::sample(network.received_bytes_per_second),
            transmitted_bytes_per_second: MetricSummary::sample(
                network.transmitted_bytes_per_second,
            ),
        })
        .collect::<Vec<_>>();
    networks.sort_by(|left, right| left.id.cmp(&right.id));
    networks.dedup_by(|left, right| left.id == right.id);
    networks.truncate(MAX_HISTORY_NETWORKS);
    networks
}

fn history_disks(
    system: &SystemMetrics,
    capacity_sampled_at_unix_ms: u64,
    include_capacity: bool,
) -> Vec<DiskHistory> {
    let disks_fresh = system.disks_sampled_at_unix_ms > 0
        && system.disks_sampled_at_unix_ms <= system.sampled_at_unix_ms
        && system
            .sampled_at_unix_ms
            .saturating_sub(system.disks_sampled_at_unix_ms)
            <= METRIC_FRESHNESS_MS;
    let mut disks = system
        .disks
        .iter()
        .take(MAX_HISTORY_DISKS)
        .map(|disk| DiskHistory {
            id: stable_id(&format!("{}\0{}", disk.name, disk.mount_point)),
            name: history_label(&disk.name),
            mount_point: history_label(&disk.mount_point),
            sampled_at_unix_ms: system.disks_sampled_at_unix_ms,
            observations: u32::from(disks_fresh),
            read_bytes_per_second: MetricSummary::sample(
                disks_fresh.then_some(disk.read_bytes_per_second).flatten(),
            ),
            written_bytes_per_second: MetricSummary::sample(
                disks_fresh
                    .then_some(disk.written_bytes_per_second)
                    .flatten(),
            ),
            capacity_sampled_at_unix_ms: (include_capacity
                && capacity_sampled_at_unix_ms > 0
                && capacity_sampled_at_unix_ms <= system.sampled_at_unix_ms)
                .then_some(capacity_sampled_at_unix_ms),
            total_bytes: MetricSummary::sample(
                (include_capacity
                    && capacity_sampled_at_unix_ms > 0
                    && capacity_sampled_at_unix_ms <= system.sampled_at_unix_ms)
                    .then_some(disk.total_bytes)
                    .flatten()
                    .map(|bytes| bytes as f64),
            ),
            available_bytes: MetricSummary::sample(
                (include_capacity
                    && capacity_sampled_at_unix_ms > 0
                    && capacity_sampled_at_unix_ms <= system.sampled_at_unix_ms)
                    .then_some(disk.available_bytes)
                    .flatten()
                    .map(|bytes| bytes as f64),
            ),
        })
        .collect::<Vec<_>>();
    disks.sort_by(|left, right| left.id.cmp(&right.id));
    disks.dedup_by(|left, right| left.id == right.id);
    disks.truncate(MAX_HISTORY_DISKS);
    disks
}

fn merge_networks(
    current: &mut Vec<NetworkHistory>,
    incoming: &[NetworkHistory],
    truncated: &mut bool,
) {
    let mut merged = current
        .drain(..)
        .map(|network| (network.id.clone(), network))
        .collect::<BTreeMap<_, _>>();
    for network in incoming {
        if let Some(existing) = merged.get_mut(&network.id) {
            existing.sampled_at_unix_ms =
                existing.sampled_at_unix_ms.max(network.sampled_at_unix_ms);
            existing.observations = existing.observations.saturating_add(network.observations);
            existing
                .received_bytes_per_second
                .merge(&network.received_bytes_per_second);
            existing
                .transmitted_bytes_per_second
                .merge(&network.transmitted_bytes_per_second);
        } else {
            merged.insert(network.id.clone(), network.clone());
        }
    }
    *truncated |= merged.len() > MAX_HISTORY_NETWORKS;
    *current = merged.into_values().take(MAX_HISTORY_NETWORKS).collect();
}

fn merge_disks(current: &mut Vec<DiskHistory>, incoming: &[DiskHistory], truncated: &mut bool) {
    let mut merged = current
        .drain(..)
        .map(|disk| (disk.id.clone(), disk))
        .collect::<BTreeMap<_, _>>();
    for disk in incoming {
        if let Some(existing) = merged.get_mut(&disk.id) {
            existing.sampled_at_unix_ms = existing.sampled_at_unix_ms.max(disk.sampled_at_unix_ms);
            existing.observations = existing.observations.saturating_add(disk.observations);
            existing
                .read_bytes_per_second
                .merge(&disk.read_bytes_per_second);
            existing
                .written_bytes_per_second
                .merge(&disk.written_bytes_per_second);
            if disk.capacity_sampled_at_unix_ms > existing.capacity_sampled_at_unix_ms {
                existing.total_bytes.merge(&disk.total_bytes);
                existing.available_bytes.merge(&disk.available_bytes);
                existing.capacity_sampled_at_unix_ms = disk.capacity_sampled_at_unix_ms;
            }
        } else {
            merged.insert(disk.id.clone(), disk.clone());
        }
    }
    *truncated |= merged.len() > MAX_HISTORY_DISKS;
    *current = merged.into_values().take(MAX_HISTORY_DISKS).collect();
}

fn history_label(value: &str) -> String {
    let mut label = String::new();
    let mut characters = value.chars();
    let mut truncated = false;
    for character in characters.by_ref().take(MAX_HISTORY_LABEL_BYTES + 1) {
        if character.is_control() {
            continue;
        }
        if label.len() + character.len_utf8() > MAX_HISTORY_LABEL_BYTES {
            truncated = true;
            break;
        }
        label.push(character);
    }
    truncated |= characters.next().is_some();
    if truncated {
        label.push('…');
    }
    label
}

fn stable_id(value: &str) -> String {
    // FNV-1a is deliberately defined here instead of using DefaultHasher so
    // entity identities remain stable across restarts and Rust upgrades.
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryQuery {
    pub from: u64,
    pub to: u64,
    #[serde(default = "default_limit")]
    pub limit: usize,
}

fn default_limit() -> usize {
    1000
}

impl HistoryQuery {
    pub fn validate(&self, now: u64) -> Result<(), &'static str> {
        if self.to > i64::MAX as u64 {
            return Err("history timestamp is too large");
        }
        if self.from >= self.to {
            return Err("from must be earlier than to (Unix milliseconds)");
        }
        if self.to > now.saturating_add(60_000) {
            return Err("to cannot be more than 1 minute in the future");
        }
        if self.to - self.from > 365 * DAY_MS {
            return Err("history range must be <= 365 days");
        }
        if !(1..=2000).contains(&self.limit) {
            return Err("limit must be between 1 and 2000");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryObject {
    #[default]
    System,
    Network,
    Disk,
    Process,
}

impl HistoryObject {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Network => "network",
            Self::Disk => "disk",
            Self::Process => "process",
        }
    }
}

impl std::str::FromStr for HistoryObject {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "system" => Ok(Self::System),
            "network" => Ok(Self::Network),
            "disk" => Ok(Self::Disk),
            "process" => Ok(Self::Process),
            _ => Err("object must be system, network, disk, or process"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub enum HistoryResolution {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "10s")]
    TenSeconds,
    #[serde(rename = "30s")]
    ThirtySeconds,
    #[serde(rename = "1m")]
    OneMinute,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl HistoryResolution {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::TenSeconds => "10s",
            Self::ThirtySeconds => "30s",
            Self::OneMinute => "1m",
            Self::FiveMinutes => "5m",
            Self::OneHour => "1h",
        }
    }

    pub fn milliseconds(self) -> Option<u64> {
        match self {
            Self::Auto => None,
            Self::TenSeconds => Some(INTERVAL_MS),
            Self::ThirtySeconds => Some(PROCESS_HISTORY_INTERVAL_MS),
            Self::OneMinute => Some(60_000),
            Self::FiveMinutes => Some(300_000),
            Self::OneHour => Some(3_600_000),
        }
    }
}

fn automatic_resolution(age: u64) -> u64 {
    if age <= DAY_MS {
        TIERS[0]
    } else if age <= 7 * DAY_MS {
        TIERS[1]
    } else if age <= 30 * DAY_MS {
        TIERS[2]
    } else {
        TIERS[3]
    }
}

impl std::str::FromStr for HistoryResolution {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "auto" => Ok(Self::Auto),
            "10s" => Ok(Self::TenSeconds),
            "30s" => Ok(Self::ThirtySeconds),
            "1m" => Ok(Self::OneMinute),
            "5m" => Ok(Self::FiveMinutes),
            "1h" => Ok(Self::OneHour),
            _ => Err("resolution must be auto, 10s, 30s, 1m, 5m, or 1h"),
        }
    }
}

/// Shared API and CLI query contract. The legacy HistoryQuery remains small so
/// storage callers do not have to provide API-only object selectors.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryRequest {
    pub from: u64,
    pub to: u64,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub object: HistoryObject,
    #[serde(default)]
    pub resolution: HistoryResolution,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub start_time_unix_seconds: Option<u64>,
}

impl HistoryRequest {
    pub fn validate(&self, now: u64, retention_days: Option<u16>) -> Result<(), &'static str> {
        self.system_query().validate(now)?;
        match self.object {
            HistoryObject::System => {
                if self.device_id.is_some()
                    || self.pid.is_some()
                    || self.start_time_unix_seconds.is_some()
                {
                    return Err("system history does not accept object filters");
                }
                if self.resolution == HistoryResolution::ThirtySeconds {
                    return Err("30s resolution is only available for process history");
                }
            }
            HistoryObject::Network | HistoryObject::Disk => {
                if self.pid.is_some() || self.start_time_unix_seconds.is_some() {
                    return Err("device history does not accept process filters");
                }
                if self.resolution == HistoryResolution::ThirtySeconds {
                    return Err("30s resolution is only available for process history");
                }
                if self.device_id.as_ref().is_some_and(|id| {
                    id.len() != 16 || !id.bytes().all(|byte| byte.is_ascii_hexdigit())
                }) {
                    return Err("device_id must be a 16-character hexadecimal device id");
                }
            }
            HistoryObject::Process => {
                if self.device_id.is_some() {
                    return Err("process history does not accept a device_id filter");
                }
                if self.pid == Some(0) {
                    return Err("pid must be greater than zero");
                }
                if self.pid.is_some() != self.start_time_unix_seconds.is_some() {
                    return Err("pid and start_time_unix_seconds must be provided together");
                }
                let process_query = self.process_query();
                process_query.validate(now)?;
                if !matches!(
                    self.resolution,
                    HistoryResolution::Auto | HistoryResolution::ThirtySeconds
                ) {
                    return Err("process history resolution must be auto or 30s");
                }
            }
        }

        if let Some(retention_days) = retention_days {
            let retention = u64::from(retention_days).min(365) * DAY_MS;
            let effective_from = self.from.max(now.saturating_sub(retention));
            let age = now.saturating_sub(effective_from);
            if effective_from < self.to
                && self.object != HistoryObject::Process
                && let Some(resolution) = self.resolution.milliseconds()
            {
                let available_age = match self.resolution {
                    HistoryResolution::TenSeconds => DAY_MS,
                    HistoryResolution::OneMinute => 7 * DAY_MS,
                    HistoryResolution::FiveMinutes => 30 * DAY_MS,
                    HistoryResolution::OneHour => retention,
                    HistoryResolution::Auto | HistoryResolution::ThirtySeconds => 0,
                };
                if age > available_age {
                    return Err("requested resolution is outside its retention window");
                }
                let start = effective_from / resolution * resolution;
                if self.to.saturating_sub(start).div_ceil(resolution) > SOURCE_LIMIT as u64 {
                    return Err("query exceeds the 11000 source bucket limit at this resolution");
                }
            } else if effective_from < self.to && self.object != HistoryObject::Process {
                let resolution = self
                    .resolution
                    .milliseconds()
                    .unwrap_or_else(|| automatic_resolution(age));
                let start = effective_from / resolution * resolution;
                if self.to.saturating_sub(start).div_ceil(resolution) > SOURCE_LIMIT as u64 {
                    return Err(if self.resolution == HistoryResolution::Auto {
                        "query exceeds the 11000 source bucket limit"
                    } else {
                        "query exceeds the 11000 source bucket limit at this resolution"
                    });
                }
            }
        }
        Ok(())
    }

    pub fn system_query(&self) -> HistoryQuery {
        HistoryQuery {
            from: self.from,
            to: self.to,
            limit: self.limit,
        }
    }

    pub fn process_query(&self) -> ProcessHistoryQuery {
        ProcessHistoryQuery {
            from: self.from,
            to: self.to,
            limit: self.limit,
            identity: self.pid.zip(self.start_time_unix_seconds).map(
                |(pid, start_time_unix_seconds)| ProcessIdentity {
                    pid,
                    start_time_unix_seconds,
                },
            ),
        }
    }

    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let mut query = vec![
            ("from".into(), self.from.to_string()),
            ("to".into(), self.to.to_string()),
            ("limit".into(), self.limit.to_string()),
            ("object".into(), self.object.as_str().into()),
            ("resolution".into(), self.resolution.as_str().into()),
        ];
        if let Some(device_id) = &self.device_id {
            query.push(("device_id".into(), device_id.clone()));
        }
        if let Some(pid) = self.pid {
            query.push(("pid".into(), pid.to_string()));
        }
        if let Some(start_time) = self.start_time_unix_seconds {
            query.push(("start_time_unix_seconds".into(), start_time.to_string()));
        }
        query
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HistoryResult {
    #[serde(default)]
    pub object: HistoryObject,
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
    pub resolution_ms: u64,
    pub bucket_width_ms: u64,
    pub retention_days: u16,
    pub sample_interval_ms: u64,
    pub dropped_samples: u64,
    pub points: Vec<HistoryPoint>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessHistoryQuery {
    pub from: u64,
    pub to: u64,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default)]
    pub identity: Option<ProcessIdentity>,
}

impl ProcessHistoryQuery {
    pub fn validate(&self, now: u64) -> Result<(), &'static str> {
        if self.from > i64::MAX as u64 || self.to > i64::MAX as u64 {
            return Err("process history timestamp is too large");
        }
        if self.from >= self.to {
            return Err("from must be earlier than to (Unix milliseconds)");
        }
        if self.to > now.saturating_add(60_000) {
            return Err("to cannot be more than 1 minute in the future");
        }
        if self.to - self.from > 365 * DAY_MS {
            return Err("process history range must be <= 365 days");
        }
        if !(1..=PROCESS_HISTORY_QUERY_LIMIT).contains(&self.limit) {
            return Err("limit must be between 1 and 2000");
        }
        if self
            .identity
            .is_some_and(|identity| identity.start_time_unix_seconds == 0)
        {
            return Err("process identity requires a nonzero start time");
        }
        if self
            .identity
            .is_some_and(|identity| identity.start_time_unix_seconds > i64::MAX as u64)
        {
            return Err("process identity start time is too large");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ProcessHistoryRecord {
    pub bucket_unix_ms: u64,
    pub sampled_at_unix_ms: u64,
    pub process: ProcessMetrics,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ProcessHistoryResult {
    pub resolution_ms: u64,
    pub bucket_width_ms: u64,
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
    pub sample_interval_ms: u64,
    pub top_n: usize,
    pub retention_days: u16,
    pub dropped_samples: u64,
    pub records: Vec<ProcessHistoryRecord>,
}

struct ProcessHistoryBatch {
    bucket_unix_ms: u64,
    sampled_at_unix_ms: u64,
    processes: Vec<ProcessMetrics>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotHistoryQuery {
    pub bot_id: crate::bot::BotId,
    pub from: u64,
    pub to: u64,
    #[serde(default = "default_bot_history_limit")]
    pub limit: usize,
}

fn default_bot_history_limit() -> usize {
    1000
}

impl BotHistoryQuery {
    pub fn validate(&self, now: u64) -> Result<(), &'static str> {
        if self.to > i64::MAX as u64 {
            return Err("history timestamp is too large");
        }
        if self.from >= self.to {
            return Err("from must be earlier than to (Unix milliseconds)");
        }
        if self.to > now.saturating_add(60_000) {
            return Err("to cannot be more than 1 minute in the future");
        }
        if self.to - self.from > 365 * DAY_MS {
            return Err("history range must be <= 365 days");
        }
        if !(1..=BOT_HISTORY_QUERY_LIMIT).contains(&self.limit) {
            return Err("limit must be between 1 and 2000");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BotHistoryRecord {
    pub bucket_unix_ms: u64,
    pub sampled_at_unix_ms: u64,
    pub sample: BotResourceSample,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct BotAssociationHistoryRecord {
    pub at_unix_ms: u64,
    pub event: BotAssociationEvent,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct BotHistoryResult {
    pub bot_id: crate::bot::BotId,
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
    pub retention_days: u16,
    pub sample_interval_ms: u64,
    pub max_samples_per_bot: usize,
    pub max_events_per_bot: usize,
    pub dropped_samples: u64,
    pub truncated: bool,
    pub records: Vec<BotHistoryRecord>,
    pub events: Vec<BotAssociationHistoryRecord>,
}

struct BotHistoryBatch {
    samples: Vec<BotResourceSample>,
    events: Vec<BotAssociationEvent>,
}

#[derive(Debug)]
pub enum HistoryError {
    Busy,
    Unavailable,
}

enum Command {
    Record(Box<HistoryPoint>),
    Audit(
        crate::audit::AuditEvent,
        std_mpsc::SyncSender<Result<(), String>>,
    ),
    RecordProcesses(Box<ProcessHistoryBatch>),
    RecordBots(Box<BotHistoryBatch>),
    Query(
        HistoryQuery,
        Option<u64>,
        u64,
        oneshot::Sender<Result<HistoryResult>>,
    ),
    QueryProcesses(
        ProcessHistoryQuery,
        u64,
        oneshot::Sender<Result<ProcessHistoryResult>>,
    ),
    QueryAudit(AuditQuery, u64, oneshot::Sender<Result<AuditResult>>),
    QueryBots(
        BotHistoryQuery,
        u64,
        oneshot::Sender<Result<BotHistoryResult>>,
    ),
    #[cfg(test)]
    Crash,
    #[cfg(test)]
    Pause {
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    },
}

struct SubmissionPermit(Arc<AtomicUsize>);

impl SubmissionPermit {
    fn acquire(gate: Arc<AtomicUsize>) -> Option<Self> {
        let mut state = gate.load(Ordering::Acquire);
        loop {
            if state & SUBMISSION_GATE_CLOSED != 0
                || state & SUBMISSION_GATE_COUNT_MASK == SUBMISSION_GATE_COUNT_MASK
            {
                return None;
            }
            match gate.compare_exchange_weak(state, state + 1, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return Some(Self(gate)),
                Err(actual) => state = actual,
            }
        }
    }
}

impl Drop for SubmissionPermit {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub struct HistoryService {
    sender: mpsc::SyncSender<Command>,
    next_bucket: Arc<AtomicU64>,
    next_process_bucket: Arc<AtomicU64>,
    next_bot_bucket: Arc<AtomicU64>,
    last_disk_capacity_sampled_at: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    rejected_queries: Arc<AtomicU64>,
    failure: Arc<AtomicBool>,
    gate: Arc<AtomicUsize>,
    slots: Arc<Semaphore>,
    retention_days: u16,
}

impl HistoryService {
    /// Persist one bounded audit event on the same SQLite worker used by history.
    /// Callers fail closed when the queue, worker, or database cannot accept it.
    pub fn record_audit(&self, event: crate::audit::AuditEvent) -> Result<(), AuditWriteError> {
        event.validate().map_err(AuditWriteError::Invalid)?;
        let Some(_permit) = self.begin_submission() else {
            return Err(AuditWriteError::Unavailable);
        };
        let (reply, result) = std_mpsc::sync_channel(1);
        self.sender
            .try_send(Command::Audit(event, reply))
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => AuditWriteError::Busy,
                mpsc::TrySendError::Disconnected(_) => AuditWriteError::Unavailable,
            })?;
        match result.recv_timeout(QUERY_WAIT_TIMEOUT) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(AuditWriteError::Storage(error)),
            Err(std_mpsc::RecvTimeoutError::Timeout) => Err(AuditWriteError::Timeout),
            Err(std_mpsc::RecvTimeoutError::Disconnected) => Err(AuditWriteError::Unavailable),
        }
    }

    /// Called by the collector without waiting for SQLite or a full queue.
    pub fn record(&self, system: &SystemMetrics) {
        self.record_point(HistoryPoint::sample(system));
    }

    /// Persist one collector snapshot without waiting for SQLite or a full
    /// queue. Disk capacity is written only when the snapshot reports a new
    /// capacity refresh; the comparison happens here so callers only hand over
    /// the snapshot itself.
    pub fn record_snapshot(&self, snapshot: &Snapshot) {
        self.record_snapshot_at(snapshot, snapshot.system.disks_sampled_at_unix_ms);
    }

    /// Internal helper that records a snapshot against an explicit capacity sample
    /// timestamp. Production callers use `record_snapshot`, which takes the
    /// timestamp from the snapshot itself.
    fn record_snapshot_at(&self, snapshot: &Snapshot, capacity_sampled_at_unix_ms: u64) {
        let include_capacity = capacity_sampled_at_unix_ms > 0
            && capacity_sampled_at_unix_ms
                > self.last_disk_capacity_sampled_at.load(Ordering::Acquire);
        self.record_point_with_capacity(
            HistoryPoint::sample_snapshot_with_disk_capacity(
                snapshot,
                capacity_sampled_at_unix_ms,
                include_capacity,
            ),
            if include_capacity {
                capacity_sampled_at_unix_ms
            } else {
                0
            },
        );
        self.record_process_snapshot(snapshot);
    }

    /// Test seam for integration tests that replay a snapshot against an
    /// explicit capacity sample timestamp. Production callers use
    /// `record_snapshot`, which takes the timestamp from the snapshot itself.
    #[doc(hidden)]
    pub fn record_snapshot_with_disk_capacity_for_test(
        &self,
        snapshot: &Snapshot,
        capacity_sampled_at_unix_ms: u64,
    ) {
        self.record_snapshot_at(snapshot, capacity_sampled_at_unix_ms);
    }

    /// Enqueue Bot resource samples and association changes without waiting for
    /// SQLite. Resource rows are persisted at most once per 30-second bucket;
    /// association events are retained separately when state changes.
    pub fn record_bot_batch(&self, batch: &BotResourceBatch) {
        if batch.samples.len() > crate::bot::config::MAX_BOTS
            || batch.events.len() > crate::bot::config::MAX_BOTS * 2
            || batch.sampled_at_unix_ms > i64::MAX as u64
        {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let bucket = batch.sampled_at_unix_ms / BOT_HISTORY_INTERVAL_MS;
        let sample_bucket_available =
            !batch.samples.is_empty() && self.next_bot_bucket.load(Ordering::Relaxed) <= bucket;
        if !sample_bucket_available && batch.events.is_empty() {
            return;
        }
        let mut batch_bytes = 0usize;
        let samples_fit = !sample_bucket_available
            || batch
                .samples
                .iter()
                .all(|sample| add_bot_history_row_size(&mut batch_bytes, sample));
        let events_fit = batch
            .events
            .iter()
            .all(|event| add_bot_history_row_size(&mut batch_bytes, event));
        if !samples_fit || !events_fit || batch_bytes > MAX_BOT_HISTORY_BATCH_BYTES {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let samples = if sample_bucket_available
            && self
                .next_bot_bucket
                .fetch_max(bucket.saturating_add(1), Ordering::Relaxed)
                <= bucket
        {
            batch.samples.clone()
        } else {
            Vec::new()
        };
        if samples.is_empty() && batch.events.is_empty() {
            return;
        }
        let Some(permit) = self.begin_submission() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let sent = self
            .sender
            .try_send(Command::RecordBots(Box::new(BotHistoryBatch {
                samples,
                events: batch.events.clone(),
            })))
            .is_ok();
        if !sent {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        drop(permit);
    }

    fn record_process_snapshot(&self, snapshot: &Snapshot) {
        let sampled_at_unix_ms = snapshot.processes_sampled_at_unix_ms;
        if sampled_at_unix_ms == 0 || sampled_at_unix_ms > snapshot.system.sampled_at_unix_ms {
            return;
        }
        let bucket_unix_ms =
            sampled_at_unix_ms / PROCESS_HISTORY_INTERVAL_MS * PROCESS_HISTORY_INTERVAL_MS;
        if self.next_process_bucket.fetch_max(
            bucket_unix_ms.saturating_add(PROCESS_HISTORY_INTERVAL_MS),
            Ordering::Relaxed,
        ) > bucket_unix_ms
        {
            return;
        }

        // Collector snapshots are already RSS-ranked and capped by
        // max_cached_processes, so selecting this prefix has fixed cost.
        let processes = snapshot
            .processes
            .iter()
            .filter(|process| process.start_time_unix_seconds > 0)
            .take(PROCESS_HISTORY_TOP_N)
            .cloned()
            .collect::<Vec<_>>();
        if processes.is_empty() {
            return;
        }
        let Some(permit) = self.begin_submission() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let sent = self
            .sender
            .try_send(Command::RecordProcesses(Box::new(ProcessHistoryBatch {
                bucket_unix_ms,
                sampled_at_unix_ms,
                processes,
            })))
            .is_ok();
        let log_first_drop = !sent && self.dropped.fetch_add(1, Ordering::Relaxed) == 0;
        drop(permit);
        if log_first_drop {
            #[cfg(test)]
            TEST_DROP_LOG_REACHED.store(true, Ordering::Release);
            eprintln!(
                "process history samples are being dropped: storage queue is full or worker stopped"
            );
        }
    }

    fn record_point(&self, point: HistoryPoint) {
        self.record_point_with_capacity(point, 0);
    }

    fn record_point_with_capacity(&self, point: HistoryPoint, capacity_sampled_at_unix_ms: u64) {
        let Some(permit) = self.begin_submission() else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        };
        self.record_point_admitted_with_capacity(point, permit, capacity_sampled_at_unix_ms);
    }

    #[cfg(test)]
    fn record_point_admitted(&self, point: HistoryPoint, permit: SubmissionPermit) {
        self.record_point_admitted_with_capacity(point, permit, 0);
    }

    fn record_point_admitted_with_capacity(
        &self,
        point: HistoryPoint,
        permit: SubmissionPermit,
        capacity_sampled_at_unix_ms: u64,
    ) {
        let bucket = point.from_unix_ms / INTERVAL_MS;
        if self.next_bucket.fetch_max(bucket + 1, Ordering::Relaxed) > bucket {
            return;
        }
        let sent = self
            .sender
            .try_send(Command::Record(Box::new(point)))
            .is_ok();
        if sent && capacity_sampled_at_unix_ms > 0 {
            self.last_disk_capacity_sampled_at
                .fetch_max(capacity_sampled_at_unix_ms, Ordering::Release);
        }
        let log_first_drop = !sent && self.dropped.fetch_add(1, Ordering::Relaxed) == 0;
        drop(permit);
        if log_first_drop {
            #[cfg(test)]
            TEST_DROP_LOG_REACHED.store(true, Ordering::Release);
            eprintln!("history samples are being dropped: storage queue is full or worker stopped");
        }
    }

    pub async fn query(&self, query: HistoryQuery) -> Result<HistoryResult, HistoryError> {
        self.query_with_timeout(query, QUERY_WAIT_TIMEOUT).await
    }

    pub fn retention_days(&self) -> u16 {
        self.retention_days
    }

    pub async fn query_with_resolution(
        &self,
        query: HistoryQuery,
        resolution_ms: Option<u64>,
    ) -> Result<HistoryResult, HistoryError> {
        self.query_with_resolution_timeout(query, resolution_ms, QUERY_WAIT_TIMEOUT)
            .await
    }

    pub async fn query_processes(
        &self,
        query: ProcessHistoryQuery,
    ) -> Result<ProcessHistoryResult, HistoryError> {
        let _slot = self.slots.clone().try_acquire_owned().map_err(|_| {
            self.rejected_queries.fetch_add(1, Ordering::Relaxed);
            HistoryError::Busy
        })?;
        let (sender, receiver) = oneshot::channel();
        {
            let Some(_permit) = self.begin_submission() else {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            };
            if self.failure.load(Ordering::Relaxed) {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            }
            self.sender
                .try_send(Command::QueryProcesses(
                    query,
                    crate::model::unix_ms(),
                    sender,
                ))
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Busy
                    }
                    _ => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Unavailable
                    }
                })?;
        }
        let mut result = tokio::time::timeout(QUERY_WAIT_TIMEOUT, receiver)
            .await
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Busy
            })?
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Unavailable
            })?
            .map_err(|error| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                eprintln!("process history query failed: {error:#}");
                HistoryError::Unavailable
            })?;
        result.dropped_samples = self.dropped.load(Ordering::Relaxed);
        Ok(result)
    }

    pub async fn query_bots(
        &self,
        query: BotHistoryQuery,
    ) -> Result<BotHistoryResult, HistoryError> {
        let _slot = self.slots.clone().try_acquire_owned().map_err(|_| {
            self.rejected_queries.fetch_add(1, Ordering::Relaxed);
            HistoryError::Busy
        })?;
        let (sender, receiver) = oneshot::channel();
        {
            let Some(_permit) = self.begin_submission() else {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            };
            if self.failure.load(Ordering::Relaxed) {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            }
            self.sender
                .try_send(Command::QueryBots(query, crate::model::unix_ms(), sender))
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Busy
                    }
                    _ => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Unavailable
                    }
                })?;
        }
        let mut result = tokio::time::timeout(QUERY_WAIT_TIMEOUT, receiver)
            .await
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Busy
            })?
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Unavailable
            })?
            .map_err(|error| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                eprintln!("Bot history query failed: {error:#}");
                HistoryError::Unavailable
            })?;
        result.dropped_samples = self.dropped.load(Ordering::Relaxed);
        Ok(result)
    }

    /// Query content-free audit metadata on the dedicated SQLite worker.
    pub async fn query_audit(&self, query: AuditQuery) -> Result<AuditResult, HistoryError> {
        query
            .validate(crate::model::unix_ms())
            .map_err(|_| HistoryError::Unavailable)?;
        let _slot = self.slots.clone().try_acquire_owned().map_err(|_| {
            self.rejected_queries.fetch_add(1, Ordering::Relaxed);
            HistoryError::Busy
        })?;
        let (sender, receiver) = oneshot::channel();
        {
            let Some(_permit) = self.begin_submission() else {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            };
            if self.failure.load(Ordering::Relaxed) {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            }
            self.sender
                .try_send(Command::QueryAudit(query, crate::model::unix_ms(), sender))
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Busy
                    }
                    _ => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Unavailable
                    }
                })?;
        }
        let result = tokio::time::timeout(QUERY_WAIT_TIMEOUT, receiver)
            .await
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Busy
            })?
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Unavailable
            })?
            .map_err(|error| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                eprintln!("audit query failed: {error:#}");
                HistoryError::Unavailable
            })?;
        Ok(result)
    }

    async fn query_with_timeout(
        &self,
        query: HistoryQuery,
        wait_timeout: Duration,
    ) -> Result<HistoryResult, HistoryError> {
        self.query_with_resolution_timeout(query, None, wait_timeout)
            .await
    }

    async fn query_with_resolution_timeout(
        &self,
        query: HistoryQuery,
        resolution_ms: Option<u64>,
        wait_timeout: Duration,
    ) -> Result<HistoryResult, HistoryError> {
        let _slot = self.slots.clone().try_acquire_owned().map_err(|_| {
            self.rejected_queries.fetch_add(1, Ordering::Relaxed);
            HistoryError::Busy
        })?;
        let (sender, receiver) = oneshot::channel();
        {
            let Some(_permit) = self.begin_submission() else {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            };
            if self.failure.load(Ordering::Relaxed) {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                return Err(HistoryError::Unavailable);
            }
            self.sender
                .try_send(Command::Query(
                    query,
                    resolution_ms,
                    crate::model::unix_ms(),
                    sender,
                ))
                .map_err(|error| match error {
                    mpsc::TrySendError::Full(_) => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Busy
                    }
                    _ => {
                        self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                        HistoryError::Unavailable
                    }
                })?;
        }
        let mut result = tokio::time::timeout(wait_timeout, receiver)
            .await
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Busy
            })?
            .map_err(|_| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                HistoryError::Unavailable
            })?
            .map_err(|error| {
                self.rejected_queries.fetch_add(1, Ordering::Relaxed);
                eprintln!("history query failed: {error:#}");
                HistoryError::Unavailable
            })?;
        result.dropped_samples = self.dropped.load(Ordering::Relaxed);
        Ok(result)
    }

    fn begin_submission(&self) -> Option<SubmissionPermit> {
        SubmissionPermit::acquire(self.gate.clone())
    }

    /// Number of samples that were rejected or failed to persist.
    pub fn dropped_samples(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Number of history queries rejected before completion by backpressure,
    /// storage failure, or shutdown.
    pub fn rejected_queries(&self) -> u64 {
        self.rejected_queries.load(Ordering::Relaxed)
    }
}

fn add_bot_history_row_size(total: &mut usize, value: &impl Serialize) -> bool {
    let Ok(encoded) = serde_json::to_vec(value) else {
        return false;
    };
    if encoded.len() > MAX_BOT_HISTORY_JSON_BYTES {
        return false;
    }
    *total = total.saturating_add(encoded.len());
    *total <= MAX_BOT_HISTORY_BATCH_BYTES
}

#[derive(Debug)]
pub enum AuditWriteError {
    Busy,
    Unavailable,
    Timeout,
    Invalid(&'static str),
    Storage(String),
}

impl std::fmt::Display for AuditWriteError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Busy => formatter.write_str("audit queue is full"),
            Self::Unavailable => formatter.write_str("audit storage is unavailable"),
            Self::Timeout => formatter.write_str("audit write timed out"),
            Self::Invalid(reason) => write!(formatter, "audit event is invalid: {reason}"),
            Self::Storage(reason) => write!(formatter, "audit database write failed: {reason}"),
        }
    }
}
impl std::error::Error for AuditWriteError {}

#[derive(Clone, Debug, Default)]
pub(crate) struct RetentionStatus {
    pub(crate) pending: bool,
    pub(crate) batches: u64,
    pub(crate) rows_deleted: u64,
    pub(crate) last_batch_rows_deleted: usize,
    pub(crate) last_batch_duration_us: u64,
    pub(crate) last_attempt_unix_ms: Option<u64>,
    pub(crate) last_success_unix_ms: Option<u64>,
    pub(crate) consecutive_failures: u64,
    pub(crate) last_error: Option<String>,
    pub(crate) next_retry_unix_ms: Option<u64>,
    pub(crate) recent_batches: Vec<RetentionBatchSummary>,
}

#[derive(Clone, Debug)]
#[allow(dead_code)] // The bounded in-worker batch history is diagnostic-only; H05 adds no external status API.
pub(crate) struct RetentionBatchSummary {
    pub(crate) attempted_at_unix_ms: u64,
    pub(crate) duration_us: u64,
    pub(crate) rows_deleted: Option<usize>,
    pub(crate) pending: bool,
    pub(crate) error: Option<String>,
}

struct RetentionBatch {
    rows_deleted: usize,
    pending: bool,
    duration: Duration,
}

#[derive(Debug)]
struct RetentionBatchFailure {
    error: anyhow::Error,
    committed_rows_deleted: usize,
    duration: Duration,
}

fn publish_retention_attempt(
    status: &Mutex<RetentionStatus>,
    attempted_at: u64,
    result: Result<RetentionBatch, RetentionBatchFailure>,
) {
    let mut status = status
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    status.last_attempt_unix_ms = Some(attempted_at);
    match result {
        Ok(batch) => {
            status.batches = status.batches.saturating_add(1);
            status.rows_deleted = status
                .rows_deleted
                .saturating_add(batch.rows_deleted as u64);
            status.last_batch_rows_deleted = batch.rows_deleted;
            status.last_batch_duration_us = batch.duration.as_micros().min(u64::MAX as u128) as u64;
            status.last_success_unix_ms = Some(attempted_at);
            status.pending = batch.pending;
            status.consecutive_failures = 0;
            status.last_error = None;
            status.next_retry_unix_ms = None;
            let duration_us = status.last_batch_duration_us;
            status.recent_batches.push(RetentionBatchSummary {
                attempted_at_unix_ms: attempted_at,
                duration_us,
                rows_deleted: Some(batch.rows_deleted),
                pending: batch.pending,
                error: None,
            });
        }
        Err(error) => {
            status.rows_deleted = status
                .rows_deleted
                .saturating_add(error.committed_rows_deleted as u64);
            status.last_batch_rows_deleted = error.committed_rows_deleted;
            status.last_batch_duration_us = error.duration.as_micros().min(u64::MAX as u128) as u64;
            status.consecutive_failures = status.consecutive_failures.saturating_add(1);
            status.last_error = Some(format!("{:#}", error.error));
            status.pending = true;
            status.next_retry_unix_ms =
                Some(attempted_at.saturating_add(RETENTION_RETRY_INTERVAL.as_millis() as u64));
            let last_error = status.last_error.clone();
            status.recent_batches.push(RetentionBatchSummary {
                attempted_at_unix_ms: attempted_at,
                duration_us: error.duration.as_micros().min(u64::MAX as u128) as u64,
                rows_deleted: Some(error.committed_rows_deleted),
                pending: true,
                error: last_error,
            });
        }
    }
    if status.recent_batches.len() > RETENTION_STATUS_HISTORY_LIMIT {
        status.recent_batches.remove(0);
    }
}

pub struct HistoryHandle {
    pub service: HistoryService,
    gate: Arc<AtomicUsize>,
    thread: Option<thread::JoinHandle<Result<()>>>,
}

impl HistoryHandle {
    pub async fn start(config: HistoryConfig) -> Result<Self> {
        config.validate()?;
        let retention_days = config.retention_days;
        let (sender, receiver) = mpsc::sync_channel(QUEUE_LIMIT);
        let (ready, started) = oneshot::channel();
        let failure = Arc::new(AtomicBool::new(false));
        let worker_failure = failure.clone();
        let dropped = Arc::new(AtomicU64::new(0));
        let worker_dropped = dropped.clone();
        let rejected_queries = Arc::new(AtomicU64::new(0));
        let retention = Arc::new(Mutex::new(RetentionStatus {
            pending: true,
            ..RetentionStatus::default()
        }));
        let worker_retention = retention.clone();
        let gate = Arc::new(AtomicUsize::new(0));
        let worker_gate = gate.clone();
        let thread = thread::Builder::new()
            .name("history-storage".into())
            .spawn(move || {
                let mut database = match Database::open(config) {
                    Ok(database) => {
                        let _ = ready.send(Ok(()));
                        database
                    }
                    Err(error) => {
                        let message = format!("history storage worker failed to start: {error:#}");
                        let _ = ready.send(Err(anyhow::anyhow!(message.clone())));
                        return Err(anyhow::anyhow!(message));
                    }
                };
                let mut shutdown_failures = 0_u64;
                while worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_CLOSED == 0 {
                    match receiver.recv_timeout(WORKER_POLL_INTERVAL) {
                        Ok(Command::Record(point)) => {
                            let result = database.record(*point, crate::model::unix_ms());
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if result.is_err() {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                if worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_CLOSED != 0 {
                                    shutdown_failures += 1;
                                }
                            }
                        }
                        Ok(Command::Audit(event, reply)) => {
                            let result = database.record_audit(event).map_err(|error| format!("{error:#}"));
                            let _ = reply.send(result);
                        }
                        Ok(Command::RecordProcesses(batch)) => {
                            let result = database.record_processes(*batch);
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if result.is_err() {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                if worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_CLOSED != 0 {
                                    shutdown_failures += 1;
                                }
                            }
                        }
                        Ok(Command::RecordBots(batch)) => {
                            let result = database.record_bots(*batch);
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if result.is_err() {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                if worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_CLOSED != 0 {
                                    shutdown_failures += 1;
                                }
                            }
                        }
                        Ok(Command::Query(query, resolution_ms, now, reply)) => {
                            if !reply.is_closed() {
                                let result = if worker_failure.load(Ordering::Relaxed) {
                                    Err(anyhow::anyhow!("history storage has a failed write"))
                                } else if let Some(resolution_ms) = resolution_ms {
                                    database.query_with_resolution(&query, now, Some(resolution_ms))
                                } else {
                                    database.query(&query, now)
                                };
                                let _ = reply.send(result);
                            }
                        }
                        Ok(Command::QueryProcesses(query, now, reply)) => {
                            if !reply.is_closed() {
                                let result = if worker_failure.load(Ordering::Relaxed) {
                                    Err(anyhow::anyhow!("history storage has a failed write"))
                                } else {
                                    database.query_processes(&query, now)
                                };
                                let _ = reply.send(result);
                            }
                        }
                        Ok(Command::QueryBots(query, now, reply)) => {
                            if !reply.is_closed() {
                                let result = if worker_failure.load(Ordering::Relaxed) {
                                    Err(anyhow::anyhow!("history storage has a failed write"))
                                } else {
                                    database.query_bots(&query, now)
                                };
                                let _ = reply.send(result);
                            }
                        }
                        Ok(Command::QueryAudit(query, now, reply)) => {
                            if !reply.is_closed() {
                                let result = if worker_failure.load(Ordering::Relaxed) {
                                    Err(anyhow::anyhow!("history storage has a failed write"))
                                } else {
                                    database.query_audit(&query, now)
                                };
                                let _ = reply.send(result);
                            }
                        }
                        #[cfg(test)]
                        Ok(Command::Crash) => panic!("test-injected history worker failure"),
                        #[cfg(test)]
                        Ok(Command::Pause { entered, release }) => {
                            let _ = entered.send(());
                            let _ = release.recv();
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(_) => break,
                    }
                    if worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_CLOSED == 0 {
                        let attempt_now = crate::model::unix_ms();
                        if let Some(result) =
                            database.cleanup_batch_if_due(attempt_now, &worker_retention)
                        {
                            publish_retention_attempt(
                                &worker_retention,
                                attempt_now,
                                result,
                            );
                        }
                    }
                }
                // The close bit and active submission count share one atomic. Drain
                // the finite set of admitted commands against one wall-clock budget;
                // report any samples that cannot be persisted instead of losing them.
                // Admitted submitters perform only the nonblocking channel send and
                // release their permit before any stderr write. Wait for those sends
                // to settle before deciding which queued messages were accepted.
                while worker_gate.load(Ordering::Acquire) & SUBMISSION_GATE_COUNT_MASK != 0 {
                    thread::sleep(Duration::from_millis(1));
                }
                let shutdown_deadline = Instant::now() + SHUTDOWN_DRAIN_BUDGET;
                let mut first_shutdown_failure = None;
                while let Ok(command) = receiver.try_recv() {
                    match command {
                        Command::Record(point) => {
                            let result = if Instant::now() < shutdown_deadline {
                                database.record_during_shutdown(
                                    *point,
                                    crate::model::unix_ms(),
                                    shutdown_deadline,
                                )
                            } else {
                                Err(anyhow::anyhow!("history shutdown drain budget expired"))
                            };
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if let Err(error) = result {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                shutdown_failures += 1;
                                first_shutdown_failure
                                    .get_or_insert_with(|| format!("{error:#}"));
                            }
                        }
                        Command::Audit(event, reply) => {
                            let result = database.record_audit_during_shutdown(event, shutdown_deadline)
                                .map_err(|error| format!("{error:#}"));
                            if let Err(error) = &result {
                                shutdown_failures += 1;
                                first_shutdown_failure
                                    .get_or_insert_with(|| error.clone());
                            }
                            let _ = reply.send(result);
                        }
                        Command::RecordProcesses(batch) => {
                            let result = if Instant::now() < shutdown_deadline {
                                database.record_processes_during_shutdown(*batch, shutdown_deadline)
                            } else {
                                Err(anyhow::anyhow!("history shutdown drain budget expired"))
                            };
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if let Err(error) = result {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                shutdown_failures += 1;
                                first_shutdown_failure
                                    .get_or_insert_with(|| format!("{error:#}"));
                            }
                        }
                        Command::RecordBots(batch) => {
                            let result = if Instant::now() < shutdown_deadline {
                                database.record_bots_during_shutdown(*batch, shutdown_deadline)
                            } else {
                                Err(anyhow::anyhow!("history shutdown drain budget expired"))
                            };
                            worker_failure.store(result.is_err(), Ordering::Relaxed);
                            if let Err(error) = result {
                                worker_dropped.fetch_add(1, Ordering::Relaxed);
                                shutdown_failures += 1;
                                first_shutdown_failure
                                    .get_or_insert_with(|| format!("{error:#}"));
                            }
                        }
                        Command::Query(_, _, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!(
                                "history worker stopped before the query completed"
                            )));
                        }
                        Command::QueryProcesses(_, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!(
                                "history worker stopped before the query completed"
                            )));
                        }
                        Command::QueryBots(_, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!(
                                "history worker stopped before the query completed"
                            )));
                        }
                        Command::QueryAudit(_, _, reply) => {
                            let _ = reply.send(Err(anyhow::anyhow!(
                                "history worker stopped before the audit query completed"
                            )));
                        }
                        #[cfg(test)]
                        Command::Crash => panic!("test-injected history worker failure"),
                        #[cfg(test)]
                        Command::Pause { entered, .. } => {
                            let _ = entered.send(());
                            shutdown_failures += 1;
                        }
                    }
                }
                if Instant::now() < shutdown_deadline {
                    let remaining = shutdown_deadline.saturating_duration_since(Instant::now());
                    let checkpoint = (|| -> Result<()> {
                        database
                            .connection
                            .busy_timeout(SQLITE_BUSY_TIMEOUT.min(remaining))?;
                        database.deadline_at(shutdown_deadline)?;
                        database
                            .connection
                            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")?;
                        Ok(())
                    })();
                    if let Err(error) = checkpoint {
                        shutdown_failures += 1;
                        first_shutdown_failure
                            .get_or_insert_with(|| format!("checkpoint failed: {error:#}"));
                    }
                }
                if shutdown_failures > 0 {
                    Err(anyhow::anyhow!(
                        "history shutdown completed with {shutdown_failures} failed accepted operation(s): {}",
                        first_shutdown_failure.as_deref().unwrap_or("unknown error")
                    ))
                } else {
                    Ok(())
                }
            })
            .context("cannot start history storage worker")?;
        started
            .await
            .context("history worker stopped during startup")??;
        let handle = Self {
            service: HistoryService {
                sender,
                next_bucket: Arc::new(AtomicU64::new(0)),
                next_process_bucket: Arc::new(AtomicU64::new(0)),
                next_bot_bucket: Arc::new(AtomicU64::new(0)),
                last_disk_capacity_sampled_at: Arc::new(AtomicU64::new(0)),
                dropped,
                failure,
                rejected_queries,
                gate: gate.clone(),
                slots: Arc::new(Semaphore::new(4)),
                retention_days,
            },
            gate,
            thread: Some(thread),
        };
        Ok(handle)
    }

    pub async fn stop(mut self) -> Result<()> {
        let deadline = Instant::now() + SHUTDOWN_WAIT_LIMIT;
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() && Instant::now() < deadline {
                tokio::time::sleep(
                    Duration::from_millis(10)
                        .min(deadline.saturating_duration_since(Instant::now())),
                )
                .await;
            }
            if !thread.is_finished() {
                return Err(anyhow::anyhow!(
                    "history storage worker did not stop within {} seconds; its accepted batch may still be draining",
                    SHUTDOWN_WAIT_LIMIT.as_secs()
                ));
            }
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("history storage worker panicked"))??;
        }
        Ok(())
    }

    fn request_stop(&self) {
        self.gate.fetch_or(SUBMISSION_GATE_CLOSED, Ordering::AcqRel);
    }
}

impl Drop for HistoryHandle {
    fn drop(&mut self) {
        let deadline = Instant::now() + SHUTDOWN_WAIT_LIMIT;
        self.request_stop();
        if let Some(thread) = self.thread.take() {
            while !thread.is_finished() && Instant::now() < deadline {
                thread::sleep(
                    Duration::from_millis(10)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
            // Dropping an unfinished JoinHandle detaches the worker, which will
            // finish its bounded drain after the current SQLite call returns.
        }
    }
}

struct Database {
    connection: Connection,
    config: HistoryConfig,
    _lock: File,
    #[cfg(test)]
    fail_post_commit_maintenance: bool,
}

fn restore_final_page_limit(connection: &Connection) -> Result<()> {
    let current_limit: i64 = connection.query_row("PRAGMA max_page_count", [], |row| row.get(0))?;
    let current_page_count: i64 =
        connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    if current_limit == FINAL_PAGE_LIMIT && current_page_count <= FINAL_PAGE_LIMIT {
        return Ok(());
    }
    if current_page_count > FINAL_PAGE_LIMIT {
        connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        // The replacement table is allocated while the v1 table still exists.
        // Dropping v1 leaves free pages before live v2 pages, which incremental
        // vacuum cannot move; VACUUM compacts them before lowering the page cap.
        connection.execute_batch("VACUUM;")?;
        connection.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
    }
    let page_count: i64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let freelist_count: i64 =
        connection.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    let auto_vacuum: i64 = connection.query_row("PRAGMA auto_vacuum", [], |row| row.get(0))?;
    ensure!(
        page_count <= FINAL_PAGE_LIMIT,
        "history database has {page_count} pages after migration compaction ({freelist_count} free pages, auto_vacuum={auto_vacuum}), above the permanent limit {FINAL_PAGE_LIMIT}"
    );
    connection.pragma_update(None, "max_page_count", FINAL_PAGE_LIMIT)?;
    let max_page_count: i64 =
        connection.query_row("PRAGMA max_page_count", [], |row| row.get(0))?;
    ensure!(
        max_page_count == FINAL_PAGE_LIMIT,
        "cannot restore the permanent history database page limit"
    );
    Ok(())
}

fn initialize_schema_v2(connection: &mut Connection) -> Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE system_history (
            resolution_ms INTEGER NOT NULL,
            bucket_unix_ms INTEGER NOT NULL,
            data TEXT NOT NULL CHECK(length(data)<=16384 AND json_valid(data)),
            PRIMARY KEY(resolution_ms, bucket_unix_ms)
        ) WITHOUT ROWID;
        CREATE TABLE process_history (
            bucket_unix_ms INTEGER NOT NULL,
            sampled_at_unix_ms INTEGER NOT NULL,
            pid INTEGER NOT NULL CHECK(pid>=0 AND pid<=4294967295),
            start_time_unix_seconds INTEGER NOT NULL CHECK(start_time_unix_seconds>0),
            parent_pid INTEGER,
            name TEXT NOT NULL CHECK(length(CAST(name AS BLOB))<=68),
            status TEXT NOT NULL CHECK(length(CAST(status AS BLOB))<=68),
            cpu_percent REAL CHECK(cpu_percent IS NULL OR cpu_percent>=0),
            rss_bytes INTEGER NOT NULL CHECK(rss_bytes>=0),
            virtual_memory_bytes INTEGER NOT NULL CHECK(virtual_memory_bytes>=0),
            user_id TEXT CHECK(user_id IS NULL OR length(CAST(user_id AS BLOB))<=68),
            PRIMARY KEY(bucket_unix_ms, pid, start_time_unix_seconds)
        ) WITHOUT ROWID;",
    )?;
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", PRE_AUDIT_SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

fn create_audit_table(connection: &mut Connection) -> Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS operation_audit (
            sequence INTEGER PRIMARY KEY AUTOINCREMENT,
            at_unix_ms INTEGER NOT NULL,
            correlation_id TEXT NOT NULL CHECK(length(correlation_id)<=64),
            operation TEXT NOT NULL CHECK(length(operation)<=32),
            path TEXT NOT NULL CHECK(length(path)<=2048),
            destination TEXT CHECK(destination IS NULL OR length(destination)<=2048),
            outcome TEXT NOT NULL CHECK(length(outcome)<=16),
            actor TEXT NOT NULL DEFAULT 'default' CHECK(length(actor)<=32)
        );
        CREATE INDEX IF NOT EXISTS operation_audit_correlation
            ON operation_audit(correlation_id, sequence);",
    )?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

fn migrate_schema_v3_to_v4(connection: &mut Connection) -> Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "ALTER TABLE operation_audit ADD COLUMN actor TEXT NOT NULL DEFAULT 'default' CHECK(length(actor)<=32);",
    )?;
    transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    transaction.commit()?;
    Ok(())
}

fn ensure_bot_history_tables(connection: &mut Connection) -> Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS bot_resource_history (
            bot_id TEXT NOT NULL CHECK(length(CAST(bot_id AS BLOB)) BETWEEN 1 AND 64),
            bucket_unix_ms INTEGER NOT NULL CHECK(bucket_unix_ms>=0),
            sampled_at_unix_ms INTEGER NOT NULL CHECK(sampled_at_unix_ms>=bucket_unix_ms),
            data TEXT NOT NULL CHECK(length(CAST(data AS BLOB))<=16384 AND json_valid(data)),
            PRIMARY KEY(bot_id, bucket_unix_ms)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS bot_resource_history_time
            ON bot_resource_history(bot_id, sampled_at_unix_ms);
        CREATE INDEX IF NOT EXISTS bot_resource_history_retention
            ON bot_resource_history(sampled_at_unix_ms, bot_id, bucket_unix_ms);
        CREATE TABLE IF NOT EXISTS bot_association_history (
            sequence INTEGER PRIMARY KEY AUTOINCREMENT,
            bot_id TEXT NOT NULL CHECK(length(CAST(bot_id AS BLOB)) BETWEEN 1 AND 64),
            at_unix_ms INTEGER NOT NULL CHECK(at_unix_ms>=0),
            data TEXT NOT NULL CHECK(length(CAST(data AS BLOB))<=16384 AND json_valid(data))
        );
        CREATE INDEX IF NOT EXISTS bot_association_history_time
            ON bot_association_history(bot_id, at_unix_ms, sequence);
        CREATE INDEX IF NOT EXISTS bot_association_history_retention
            ON bot_association_history(at_unix_ms, sequence);",
    )?;
    transaction.commit()?;
    Ok(())
}

fn migrate_schema_v1_to_v2(connection: &mut Connection) -> Result<()> {
    connection.pragma_update(None, "max_page_count", MIGRATION_PAGE_LIMIT)?;
    let migration = (|| -> Result<()> {
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute_batch(
            "CREATE TABLE system_history_v2 (
                resolution_ms INTEGER NOT NULL,
                bucket_unix_ms INTEGER NOT NULL,
                data TEXT NOT NULL CHECK(length(data)<=16384 AND json_valid(data)),
                PRIMARY KEY(resolution_ms, bucket_unix_ms)
            ) WITHOUT ROWID;
            INSERT INTO system_history_v2 (resolution_ms, bucket_unix_ms, data)
                SELECT resolution_ms, bucket_unix_ms, data FROM system_history;
            DROP TABLE system_history;
            ALTER TABLE system_history_v2 RENAME TO system_history;",
        )?;
        #[cfg(test)]
        pause_before_migration_commit_for_test(&transaction)?;
        transaction.pragma_update(None, "user_version", PRE_AUDIT_SCHEMA_VERSION)?;
        transaction.commit()?;
        Ok(())
    })();

    match migration {
        Ok(()) => restore_final_page_limit(connection),
        Err(error) => {
            if let Err(restore_error) = restore_final_page_limit(connection) {
                return Err(error.context(format!(
                    "migration failed and restoring the permanent page limit also failed: {restore_error:#}"
                )));
            }
            Err(error)
        }
    }
}

fn ensure_process_history_table(connection: &mut Connection) -> Result<()> {
    let transaction =
        connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute_batch(
        "CREATE TABLE IF NOT EXISTS process_history (
            bucket_unix_ms INTEGER NOT NULL,
            sampled_at_unix_ms INTEGER NOT NULL,
            pid INTEGER NOT NULL CHECK(pid>=0 AND pid<=4294967295),
            start_time_unix_seconds INTEGER NOT NULL CHECK(start_time_unix_seconds>0),
            parent_pid INTEGER,
            name TEXT NOT NULL CHECK(length(CAST(name AS BLOB))<=68),
            status TEXT NOT NULL CHECK(length(CAST(status AS BLOB))<=68),
            cpu_percent REAL CHECK(cpu_percent IS NULL OR cpu_percent>=0),
            rss_bytes INTEGER NOT NULL CHECK(rss_bytes>=0),
            virtual_memory_bytes INTEGER NOT NULL CHECK(virtual_memory_bytes>=0),
            user_id TEXT CHECK(user_id IS NULL OR length(CAST(user_id AS BLOB))<=68),
            PRIMARY KEY(bucket_unix_ms, pid, start_time_unix_seconds)
        ) WITHOUT ROWID;",
    )?;
    transaction.commit()?;
    Ok(())
}

#[cfg(test)]
fn pause_before_migration_commit_for_test(connection: &Connection) -> Result<()> {
    if let Some(path) = std::env::var_os(MIGRATION_TEST_PAUSE_ENV) {
        let page_limit: i64 =
            connection.query_row("PRAGMA max_page_count", [], |row| row.get(0))?;
        fs::write(path, page_limit.to_string())?;
        loop {
            thread::park_timeout(Duration::from_secs(30));
        }
    }
    Ok(())
}

fn private_file(path: &Path) -> Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.nlink() == 1,
        "history paths must be regular files without hard links"
    );
    ensure!(
        metadata.permissions().mode() & 0o077 == 0,
        "history file permissions must exclude group and other users"
    );
    Ok(file)
}

impl Database {
    fn open(mut config: HistoryConfig) -> Result<Self> {
        config.validate()?;
        let parent = config
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        config.path = parent
            .canonicalize()?
            .join(config.path.file_name().unwrap());
        let lock = private_file(&protected_paths(&config.path)[4])?;
        use std::os::fd::AsRawFd;
        ensure!(
            unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0,
            "history database is already used by another service"
        );
        let _database_file = private_file(&config.path)?;
        for sidecar in &protected_paths(&config.path)[1..4] {
            if fs::symlink_metadata(sidecar).is_ok() {
                private_file(sidecar)?;
            }
        }
        let mut connection = Connection::open_with_flags(
            &config.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        connection.busy_timeout(Duration::from_millis(250))?;
        let application: i64 =
            connection.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let is_new = application == 0 && version == 0;
        if is_new {
            let tables: i64 = connection.query_row(
                "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
                [],
                |row| row.get(0),
            )?;
            ensure!(
                tables == 0,
                "history path contains a different SQLite database"
            );
            connection.execute_batch("PRAGMA page_size=4096; PRAGMA auto_vacuum=INCREMENTAL;")?;
        } else {
            ensure!(
                application == APPLICATION_ID && (1..=SCHEMA_VERSION).contains(&version),
                "unsupported history database schema"
            );
        }
        connection.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-2048;
            PRAGMA journal_size_limit=4194304; PRAGMA wal_autocheckpoint=256;",
        )?;
        if is_new {
            initialize_schema_v2(&mut connection)?;
        } else if version == 1 {
            migrate_schema_v1_to_v2(&mut connection)?;
        }
        create_audit_table(&mut connection)?;
        if version == 3 {
            migrate_schema_v3_to_v4(&mut connection)?;
        }
        // Process history is an additive v2 table. Ensure older v2 databases
        // get it transactionally without rewriting existing system history.
        ensure_process_history_table(&mut connection)?;
        // Bot history is additive; existing v3 databases remain readable.
        ensure_bot_history_tables(&mut connection)?;
        // Recover the brief post-commit migration window if a process exited
        // before compacting pages and restoring the permanent limit.
        restore_final_page_limit(&connection)?;
        let database = Self {
            connection,
            config,
            _lock: lock,
            #[cfg(test)]
            fail_post_commit_maintenance: false,
        };
        Ok(database)
    }

    fn deadline(&self) -> Result<()> {
        self.deadline_at(Instant::now() + SQL_OPERATION_BUDGET)
    }

    fn deadline_at(&self, deadline: Instant) -> Result<()> {
        self.connection
            .progress_handler(1000, Some(move || Instant::now() > deadline))?;
        Ok(())
    }

    fn record(&mut self, point: HistoryPoint, _now: u64) -> Result<()> {
        self.deadline()?;
        self.write_point(point)?;
        Ok(())
    }

    fn record_audit(&mut self, event: crate::audit::AuditEvent) -> Result<()> {
        event.validate().map_err(anyhow::Error::msg)?;
        self.deadline()?;
        self.insert_audit(event)?;
        Ok(())
    }

    fn record_audit_during_shutdown(
        &mut self,
        event: crate::audit::AuditEvent,
        deadline: Instant,
    ) -> Result<()> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "history shutdown drain budget expired"
        );
        self.connection
            .busy_timeout(SQLITE_BUSY_TIMEOUT.min(remaining))?;
        self.deadline_at(deadline)?;
        self.insert_audit(event)?;
        Ok(())
    }

    fn insert_audit(&mut self, event: crate::audit::AuditEvent) -> Result<()> {
        let transaction = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO operation_audit
                (at_unix_ms, correlation_id, operation, path, destination, outcome, actor)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                event.at_unix_ms as i64,
                event.correlation_id,
                event.operation,
                event.path,
                event.destination,
                event.outcome,
                event.actor,
            ],
        )?;
        transaction.execute(
            "DELETE FROM operation_audit WHERE sequence <=
                (SELECT MAX(0, COALESCE(MAX(sequence), 0) - ?1) FROM operation_audit)",
            [crate::audit::AUDIT_RETENTION_ROWS as i64],
        )?;
        transaction.commit()?;
        Ok(())
    }

    fn record_during_shutdown(
        &mut self,
        point: HistoryPoint,
        _now: u64,
        shutdown_deadline: Instant,
    ) -> Result<()> {
        let remaining = shutdown_deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "history shutdown drain budget expired"
        );
        self.connection
            .busy_timeout(SQLITE_BUSY_TIMEOUT.min(remaining))?;
        self.deadline_at(shutdown_deadline)?;
        self.write_point(point)
    }

    fn record_processes(&mut self, batch: ProcessHistoryBatch) -> Result<()> {
        self.deadline()?;
        self.write_processes(batch)
    }

    fn record_processes_during_shutdown(
        &mut self,
        batch: ProcessHistoryBatch,
        shutdown_deadline: Instant,
    ) -> Result<()> {
        let remaining = shutdown_deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "history shutdown drain budget expired"
        );
        self.connection
            .busy_timeout(SQLITE_BUSY_TIMEOUT.min(remaining))?;
        self.deadline_at(shutdown_deadline)?;
        self.write_processes(batch)
    }

    fn write_processes(&mut self, batch: ProcessHistoryBatch) -> Result<()> {
        ensure!(
            batch.processes.len() <= PROCESS_HISTORY_TOP_N,
            "process history batch exceeds Top N"
        );
        ensure!(
            batch
                .bucket_unix_ms
                .is_multiple_of(PROCESS_HISTORY_INTERVAL_MS)
                && batch.sampled_at_unix_ms >= batch.bucket_unix_ms
                && batch.sampled_at_unix_ms
                    < batch
                        .bucket_unix_ms
                        .saturating_add(PROCESS_HISTORY_INTERVAL_MS),
            "process history batch has an invalid sampling bucket"
        );
        let bucket_unix_ms = i64::try_from(batch.bucket_unix_ms)?;
        let sampled_at_unix_ms = i64::try_from(batch.sampled_at_unix_ms)?;
        let transaction = self.connection.transaction()?;
        // Replace a bucket atomically so repeated service starts cannot append
        // a fresh Top N set to a bucket that already contains Top N rows.
        transaction.execute(
            "DELETE FROM process_history WHERE bucket_unix_ms=?1",
            [bucket_unix_ms],
        )?;
        let mut insert = transaction.prepare_cached(
            "INSERT INTO process_history (
                bucket_unix_ms, sampled_at_unix_ms, pid, start_time_unix_seconds,
                parent_pid, name, status, cpu_percent, rss_bytes, virtual_memory_bytes, user_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        for process in batch.processes {
            if process.start_time_unix_seconds == 0 {
                continue;
            }
            let cpu_percent = process
                .cpu_percent
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(f64::from);
            insert.execute(params![
                bucket_unix_ms,
                sampled_at_unix_ms,
                i64::from(process.pid),
                i64::try_from(process.start_time_unix_seconds)?,
                process.parent_pid.map(i64::from),
                history_label(&process.name),
                history_label(&process.status),
                cpu_percent,
                i64::try_from(process.rss_bytes)?,
                i64::try_from(process.virtual_memory_bytes)?,
                process.user_id.as_deref().map(history_label),
            ])?;
        }
        drop(insert);
        transaction.commit()?;
        Ok(())
    }

    fn record_bots(&mut self, batch: BotHistoryBatch) -> Result<()> {
        self.deadline()?;
        self.write_bots(batch)
    }

    fn record_bots_during_shutdown(
        &mut self,
        batch: BotHistoryBatch,
        shutdown_deadline: Instant,
    ) -> Result<()> {
        let remaining = shutdown_deadline.saturating_duration_since(Instant::now());
        ensure!(
            !remaining.is_zero(),
            "history shutdown drain budget expired"
        );
        self.connection
            .busy_timeout(SQLITE_BUSY_TIMEOUT.min(remaining))?;
        self.deadline_at(shutdown_deadline)?;
        self.write_bots(batch)
    }

    fn write_bots(&mut self, batch: BotHistoryBatch) -> Result<()> {
        ensure!(
            batch.samples.len() <= crate::bot::config::MAX_BOTS
                && batch.events.len() <= crate::bot::config::MAX_BOTS * 2,
            "Bot history batch exceeds its configured limit"
        );
        let transaction = self.connection.transaction()?;
        for sample in batch.samples {
            ensure!(
                sample.sampled_at_unix_ms <= i64::MAX as u64,
                "Bot history timestamp is too large"
            );
            if let Some(identity) = sample.generation {
                ensure!(
                    identity.pid > 0 && identity.start_time_unix_seconds > 0,
                    "Bot process generation is invalid"
                );
            }
            let bucket =
                sample.sampled_at_unix_ms / BOT_HISTORY_INTERVAL_MS * BOT_HISTORY_INTERVAL_MS;
            let data = serde_json::to_string(&sample)?;
            ensure!(
                data.len() <= MAX_BOT_HISTORY_JSON_BYTES,
                "Bot history sample exceeds its byte limit"
            );
            transaction.execute(
                "INSERT OR REPLACE INTO bot_resource_history
                    (bot_id, bucket_unix_ms, sampled_at_unix_ms, data)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    sample.bot_id.as_str(),
                    i64::try_from(bucket)?,
                    i64::try_from(sample.sampled_at_unix_ms)?,
                    data,
                ],
            )?;
            transaction.execute(
                "DELETE FROM bot_resource_history
                 WHERE bot_id=?1 AND bucket_unix_ms < (
                    SELECT bucket_unix_ms FROM bot_resource_history
                    WHERE bot_id=?1 ORDER BY bucket_unix_ms DESC
                    LIMIT 1 OFFSET ?2
                 )",
                params![
                    sample.bot_id.as_str(),
                    BOT_HISTORY_MAX_SAMPLES_PER_BOT.saturating_sub(1) as i64,
                ],
            )?;
        }
        for event in batch.events {
            ensure!(
                event.at_unix_ms <= i64::MAX as u64,
                "Bot event timestamp is too large"
            );
            let data = serde_json::to_string(&event)?;
            ensure!(
                data.len() <= MAX_BOT_HISTORY_JSON_BYTES,
                "Bot history event exceeds its byte limit"
            );
            transaction.execute(
                "INSERT INTO bot_association_history (bot_id, at_unix_ms, data)
                 VALUES (?1, ?2, ?3)",
                params![
                    event.bot_id.as_str(),
                    i64::try_from(event.at_unix_ms)?,
                    data
                ],
            )?;
            transaction.execute(
                "DELETE FROM bot_association_history
                 WHERE bot_id=?1 AND sequence < (
                    SELECT sequence FROM bot_association_history
                    WHERE bot_id=?1 ORDER BY sequence DESC
                    LIMIT 1 OFFSET ?2
                 )",
                params![
                    event.bot_id.as_str(),
                    BOT_HISTORY_MAX_EVENTS_PER_BOT.saturating_sub(1) as i64,
                ],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    fn write_point(&mut self, point: HistoryPoint) -> Result<()> {
        let transaction = self.connection.transaction()?;
        let inserted = transaction.execute(
            "INSERT OR IGNORE INTO system_history VALUES (?1,?2,?3)",
            params![
                INTERVAL_MS as i64,
                point.from_unix_ms as i64,
                serde_json::to_string(&point)?
            ],
        )?;
        if inserted > 0 {
            for resolution in &TIERS[1..] {
                let bucket = point.from_unix_ms / resolution * resolution;
                let existing: Option<String> = transaction.query_row(
                    "SELECT data FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms=?2",
                    params![*resolution as i64, bucket as i64], |row| row.get(0)).optional()?;
                let mut aggregate = if let Some(data) = existing {
                    let mut aggregate: HistoryPoint = serde_json::from_str(&data)?;
                    aggregate.merge(&point);
                    aggregate
                } else {
                    point.clone()
                };
                aggregate.from_unix_ms = bucket;
                aggregate.to_unix_ms = bucket + resolution;
                transaction.execute(
                    "INSERT OR REPLACE INTO system_history VALUES (?1,?2,?3)",
                    params![
                        *resolution as i64,
                        bucket as i64,
                        serde_json::to_string(&aggregate)?
                    ],
                )?;
            }
        }
        transaction.commit()?;
        Ok(())
    }

    fn cleanup_batch_if_due(
        &mut self,
        now: u64,
        status: &Mutex<RetentionStatus>,
    ) -> Option<Result<RetentionBatch, RetentionBatchFailure>> {
        let status = status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let not_due = !status.pending
            && now.saturating_sub(status.last_success_unix_ms.unwrap_or(0)) < 60_000;
        let retry_held = status
            .next_retry_unix_ms
            .is_some_and(|retry_at| now < retry_at);
        drop(status);
        if not_due || retry_held {
            return None;
        }
        Some(self.cleanup_batch(now))
    }

    fn cleanup_batch(
        &mut self,
        now: u64,
    ) -> std::result::Result<RetentionBatch, RetentionBatchFailure> {
        let started = Instant::now();
        if let Err(error) = self.connection.busy_timeout(RETENTION_RETRY_INTERVAL) {
            return Err(RetentionBatchFailure {
                error: error.into(),
                committed_rows_deleted: 0,
                duration: started.elapsed(),
            });
        }
        let deletion = (|| -> Result<(usize, bool)> {
            self.deadline_at(started + RETENTION_OPERATION_BUDGET)?;
            let retention = u64::from(self.config.retention_days) * DAY_MS;
            let transaction = self.connection.transaction()?;
            let mut rows_deleted = 0;
            let mut pending = false;
            for (resolution, keep) in
                TIERS
                    .into_iter()
                    .zip([DAY_MS, 7 * DAY_MS, 30 * DAY_MS, retention])
            {
                let deleted = transaction.execute(
                    "DELETE FROM system_history
                WHERE resolution_ms=?1 AND bucket_unix_ms IN (
                    SELECT bucket_unix_ms FROM system_history
                    WHERE resolution_ms=?1 AND bucket_unix_ms<?2
                    ORDER BY bucket_unix_ms LIMIT ?3
                )",
                    params![
                        resolution as i64,
                        now.saturating_sub(keep.min(retention)) as i64,
                        RETENTION_ROWS_PER_TIER as i64,
                    ],
                )?;
                rows_deleted += deleted;
                pending |= deleted == RETENTION_ROWS_PER_TIER;
            }
            let process_retention_ms = u64::from(PROCESS_HISTORY_RETENTION_DAYS) * DAY_MS;
            let process_rows_deleted = transaction.execute(
                "DELETE FROM process_history
                WHERE bucket_unix_ms IN (
                    SELECT DISTINCT bucket_unix_ms FROM process_history
                    WHERE bucket_unix_ms<?1 ORDER BY bucket_unix_ms LIMIT ?2
                )",
                params![
                    now.saturating_sub(process_retention_ms) as i64,
                    PROCESS_RETENTION_BUCKETS_PER_BATCH as i64,
                ],
            )?;
            rows_deleted += process_rows_deleted;
            pending |=
                process_rows_deleted >= PROCESS_HISTORY_TOP_N * PROCESS_RETENTION_BUCKETS_PER_BATCH;

            let bot_cutoff = now.saturating_sub(retention) as i64;
            let bot_sample_rows_deleted = transaction.execute(
                "DELETE FROM bot_resource_history
                WHERE (bot_id, bucket_unix_ms) IN (
                    SELECT bot_id, bucket_unix_ms FROM bot_resource_history
                    WHERE sampled_at_unix_ms<?1
                    ORDER BY sampled_at_unix_ms, bot_id, bucket_unix_ms LIMIT ?2
                )",
                params![bot_cutoff, BOT_SAMPLE_RETENTION_ROWS_PER_BATCH as i64],
            )?;
            rows_deleted += bot_sample_rows_deleted;
            pending |= bot_sample_rows_deleted >= BOT_SAMPLE_RETENTION_ROWS_PER_BATCH;

            let bot_event_rows_deleted = transaction.execute(
                "DELETE FROM bot_association_history
                WHERE sequence IN (
                    SELECT sequence FROM bot_association_history
                    WHERE at_unix_ms<?1 ORDER BY at_unix_ms, sequence LIMIT ?2
                )",
                params![bot_cutoff, BOT_EVENT_RETENTION_ROWS_PER_BATCH as i64],
            )?;
            rows_deleted += bot_event_rows_deleted;
            pending |= bot_event_rows_deleted >= BOT_EVENT_RETENTION_ROWS_PER_BATCH;
            ensure!(
                rows_deleted
                    <= RETENTION_BATCH_ROWS
                        + PROCESS_HISTORY_TOP_N * PROCESS_RETENTION_BUCKETS_PER_BATCH
                        + BOT_SAMPLE_RETENTION_ROWS_PER_BATCH
                        + BOT_EVENT_RETENTION_ROWS_PER_BATCH,
                "retention batch deleted more than its configured row limit"
            );
            transaction.commit()?;
            Ok((rows_deleted, pending))
        })();
        let restore_timeout = self.connection.busy_timeout(SQLITE_BUSY_TIMEOUT);
        let (rows_deleted, pending) = match (deletion, restore_timeout) {
            (Ok(batch), Ok(())) => batch,
            (Err(error), Ok(())) => {
                return Err(RetentionBatchFailure {
                    error,
                    committed_rows_deleted: 0,
                    duration: started.elapsed(),
                });
            }
            (Err(error), Err(restore_error)) => {
                return Err(RetentionBatchFailure {
                    error: error.context(format!(
                        "also failed to restore SQLite busy timeout: {restore_error}"
                    )),
                    committed_rows_deleted: 0,
                    duration: started.elapsed(),
                });
            }
            (Ok((rows_deleted, _)), Err(error)) => {
                return Err(RetentionBatchFailure {
                    error: error.into(),
                    committed_rows_deleted: rows_deleted,
                    duration: started.elapsed(),
                });
            }
        };

        #[cfg(test)]
        if self.fail_post_commit_maintenance {
            self.fail_post_commit_maintenance = false;
            return Err(RetentionBatchFailure {
                error: anyhow::anyhow!("test-injected post-commit retention maintenance failure"),
                committed_rows_deleted: rows_deleted,
                duration: started.elapsed(),
            });
        }

        if let Err(error) = self.connection.execute_batch(&format!(
            "PRAGMA incremental_vacuum({RETENTION_VACUUM_PAGES}); PRAGMA wal_checkpoint(PASSIVE);"
        )) {
            return Err(RetentionBatchFailure {
                error: error.into(),
                committed_rows_deleted: rows_deleted,
                duration: started.elapsed(),
            });
        }

        Ok(RetentionBatch {
            rows_deleted,
            pending,
            duration: started.elapsed(),
        })
    }

    fn query(&self, query: &HistoryQuery, now: u64) -> Result<HistoryResult> {
        self.query_with_resolution(query, now, None)
    }

    fn query_with_resolution(
        &self,
        query: &HistoryQuery,
        now: u64,
        requested_resolution_ms: Option<u64>,
    ) -> Result<HistoryResult> {
        query.validate(now).map_err(anyhow::Error::msg)?;
        self.deadline()?;
        let retention = u64::from(self.config.retention_days) * DAY_MS;
        let from = query.from.max(now.saturating_sub(retention));
        let age = now.saturating_sub(from);
        let resolution = requested_resolution_ms.unwrap_or_else(|| automatic_resolution(age));
        ensure!(
            TIERS.contains(&resolution),
            "history resolution must be one of the stored system tiers"
        );
        let start = from / resolution * resolution;
        let count = query.to.saturating_sub(start).div_ceil(resolution);
        let width = count.div_ceil(query.limit as u64).max(1) * resolution;
        let mut points: BTreeMap<u64, HistoryPoint> = BTreeMap::new();
        if from < query.to {
            let mut statement = self.connection.prepare("SELECT data FROM system_history
                WHERE resolution_ms=?1 AND bucket_unix_ms>=?2 AND bucket_unix_ms<?3 ORDER BY bucket_unix_ms LIMIT ?4")?;
            let rows = statement.query_map(
                params![
                    resolution as i64,
                    start as i64,
                    query.to as i64,
                    (SOURCE_LIMIT + 1) as i64
                ],
                |row| row.get::<_, String>(0),
            )?;
            for (index, row) in rows.enumerate() {
                ensure!(index < SOURCE_LIMIT, "history source row limit exceeded");
                let point: HistoryPoint = serde_json::from_str(&row?)?;
                let bucket = start + (point.from_unix_ms - start) / width * width;
                if let Some(aggregate) = points.get_mut(&bucket) {
                    aggregate.merge(&point);
                } else {
                    let mut aggregate = point;
                    aggregate.from_unix_ms = bucket;
                    aggregate.to_unix_ms = bucket + width;
                    points.insert(bucket, aggregate);
                }
            }
        }
        ensure!(points.len() <= query.limit, "history result limit exceeded");
        Ok(HistoryResult {
            object: HistoryObject::System,
            from_unix_ms: query.from,
            to_unix_ms: query.to,
            resolution_ms: resolution,
            bucket_width_ms: width,
            retention_days: self.config.retention_days,
            sample_interval_ms: INTERVAL_MS,
            dropped_samples: 0,
            points: points.into_values().collect(),
        })
    }

    fn query_processes(
        &self,
        query: &ProcessHistoryQuery,
        now: u64,
    ) -> Result<ProcessHistoryResult> {
        query.validate(now).map_err(anyhow::Error::msg)?;
        self.deadline()?;
        let retention_start =
            now.saturating_sub(u64::from(PROCESS_HISTORY_RETENTION_DAYS) * DAY_MS);
        let from = query.from.max(retention_start);
        let start = from / PROCESS_HISTORY_INTERVAL_MS * PROCESS_HISTORY_INTERVAL_MS;
        let identity = query.identity;
        let mut records = Vec::new();
        if from < query.to {
            let mut statement = self.connection.prepare(
                "SELECT bucket_unix_ms, sampled_at_unix_ms, pid, start_time_unix_seconds,
                    parent_pid, name, status, cpu_percent, rss_bytes, virtual_memory_bytes, user_id
                FROM process_history
                WHERE bucket_unix_ms>=?1 AND bucket_unix_ms<?2
                    AND (?3 IS NULL OR pid=?3)
                    AND (?4 IS NULL OR start_time_unix_seconds=?4)
                ORDER BY bucket_unix_ms, pid, start_time_unix_seconds LIMIT ?5",
            )?;
            let rows = statement.query_map(
                params![
                    i64::try_from(start)?,
                    i64::try_from(query.to)?,
                    identity.map(|value| i64::from(value.pid)),
                    identity
                        .map(|value| i64::try_from(value.start_time_unix_seconds))
                        .transpose()?,
                    (query.limit + 1) as i64,
                ],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, Option<f64>>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, Option<String>>(10)?,
                    ))
                },
            )?;
            for (index, row) in rows.enumerate() {
                ensure!(index < query.limit, "process history result limit exceeded");
                let (
                    bucket_unix_ms,
                    sampled_at_unix_ms,
                    pid,
                    start_time_unix_seconds,
                    parent_pid,
                    name,
                    status,
                    cpu_percent,
                    rss_bytes,
                    virtual_memory_bytes,
                    user_id,
                ) = row?;
                ensure!(
                    bucket_unix_ms >= 0
                        && sampled_at_unix_ms >= 0
                        && pid >= 0
                        && start_time_unix_seconds > 0
                        && rss_bytes >= 0
                        && virtual_memory_bytes >= 0,
                    "process history contains invalid numeric data"
                );
                records.push(ProcessHistoryRecord {
                    bucket_unix_ms: bucket_unix_ms as u64,
                    sampled_at_unix_ms: sampled_at_unix_ms as u64,
                    process: ProcessMetrics {
                        pid: u32::try_from(pid)?,
                        parent_pid: parent_pid.map(u32::try_from).transpose()?,
                        start_time_unix_seconds: start_time_unix_seconds as u64,
                        name,
                        command_hint: None,
                        exe_path: None,
                        cwd: None,
                        status,
                        cpu_percent: cpu_percent
                            .filter(|value| value.is_finite() && *value >= 0.0)
                            .map(|value| value as f32),
                        rss_bytes: rss_bytes as u64,
                        virtual_memory_bytes: virtual_memory_bytes as u64,
                        user_id,
                    },
                });
            }
        }
        Ok(ProcessHistoryResult {
            resolution_ms: PROCESS_HISTORY_INTERVAL_MS,
            bucket_width_ms: PROCESS_HISTORY_INTERVAL_MS,
            from_unix_ms: query.from,
            to_unix_ms: query.to,
            sample_interval_ms: PROCESS_HISTORY_INTERVAL_MS,
            top_n: PROCESS_HISTORY_TOP_N,
            retention_days: PROCESS_HISTORY_RETENTION_DAYS,
            dropped_samples: 0,
            records,
        })
    }

    fn query_bots(&self, query: &BotHistoryQuery, now: u64) -> Result<BotHistoryResult> {
        query.validate(now).map_err(anyhow::Error::msg)?;
        self.deadline()?;
        let retention_ms = u64::from(self.config.retention_days) * DAY_MS;
        let from = query
            .from
            .max(now.saturating_sub(retention_ms))
            .min(query.to);
        let mut records = Vec::new();
        let mut truncated = false;
        let mut statement = self.connection.prepare(
            "SELECT bucket_unix_ms, sampled_at_unix_ms, data
             FROM bot_resource_history
             WHERE bot_id=?1 AND sampled_at_unix_ms>=?2 AND sampled_at_unix_ms<?3
             ORDER BY sampled_at_unix_ms, bucket_unix_ms LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                query.bot_id.as_str(),
                i64::try_from(from)?,
                i64::try_from(query.to)?,
                query.limit.saturating_add(1) as i64,
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )?;
        for (index, row) in rows.enumerate() {
            if index >= query.limit {
                truncated = true;
                break;
            }
            let (bucket, sampled_at, data) = row?;
            ensure!(
                bucket >= 0 && sampled_at >= bucket,
                "Bot history has an invalid timestamp"
            );
            let sample: BotResourceSample = serde_json::from_str(&data)?;
            ensure!(
                sample.bot_id == query.bot_id && sample.sampled_at_unix_ms == sampled_at as u64,
                "Bot history row identity does not match its payload"
            );
            records.push(BotHistoryRecord {
                bucket_unix_ms: bucket as u64,
                sampled_at_unix_ms: sampled_at as u64,
                sample,
            });
        }
        drop(statement);

        let mut events = Vec::new();
        let mut statement = self.connection.prepare(
            "SELECT at_unix_ms, data FROM bot_association_history
             WHERE bot_id=?1 AND at_unix_ms>=?2 AND at_unix_ms<?3
             ORDER BY at_unix_ms, sequence LIMIT ?4",
        )?;
        let rows = statement.query_map(
            params![
                query.bot_id.as_str(),
                i64::try_from(from)?,
                i64::try_from(query.to)?,
                (BOT_HISTORY_EVENT_QUERY_LIMIT + 1) as i64,
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?;
        for (index, row) in rows.enumerate() {
            if index >= BOT_HISTORY_EVENT_QUERY_LIMIT {
                truncated = true;
                break;
            }
            let (at, data) = row?;
            ensure!(at >= 0, "Bot history event has an invalid timestamp");
            let event: BotAssociationEvent = serde_json::from_str(&data)?;
            ensure!(
                event.bot_id == query.bot_id && event.at_unix_ms == at as u64,
                "Bot event row identity does not match its payload"
            );
            events.push(BotAssociationHistoryRecord {
                at_unix_ms: at as u64,
                event,
            });
        }

        Ok(BotHistoryResult {
            bot_id: query.bot_id.clone(),
            from_unix_ms: from,
            to_unix_ms: query.to,
            retention_days: self.config.retention_days,
            sample_interval_ms: BOT_HISTORY_INTERVAL_MS,
            max_samples_per_bot: BOT_HISTORY_MAX_SAMPLES_PER_BOT,
            max_events_per_bot: BOT_HISTORY_MAX_EVENTS_PER_BOT,
            dropped_samples: 0,
            truncated,
            records,
            events,
        })
    }
    fn query_audit(&self, query: &AuditQuery, now: u64) -> Result<AuditResult> {
        query.validate(now).map_err(anyhow::Error::msg)?;
        self.deadline()?;
        let cursor = query.cursor.map(i64::try_from).transpose()?;
        let mut statement = self.connection.prepare(
            "SELECT sequence, at_unix_ms, operation, outcome, path, destination, actor FROM operation_audit
             WHERE at_unix_ms>=?1 AND at_unix_ms<=?2
                AND (?3 IS NULL OR operation=?3)
                AND (?4 IS NULL OR outcome=?4)
                AND (?5 IS NULL OR sequence<?5)
             ORDER BY sequence DESC LIMIT ?6",
        )?;
        let rows = statement.query_map(
            params![
                i64::try_from(query.from)?,
                i64::try_from(query.to)?,
                query.operation.as_deref(),
                query.outcome.as_deref(),
                cursor,
                i64::try_from(query.limit + 1)?,
            ],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                ))
            },
        )?;
        let mut items = Vec::with_capacity(query.limit + 1);
        for row in rows {
            let (sequence, at_unix_ms, operation, outcome, path, destination, actor) = row?;
            ensure!(
                sequence > 0 && at_unix_ms >= 0,
                "invalid audit record sequence or timestamp"
            );
            items.push(AuditItem {
                sequence: u64::try_from(sequence)?,
                at_unix_ms: at_unix_ms as u64,
                operation,
                outcome,
                path,
                destination,
                actor,
            });
        }
        let next_cursor = if items.len() > query.limit {
            items.truncate(query.limit);
            items.last().map(|item| item.sequence)
        } else {
            None
        };
        Ok(AuditResult {
            from_unix_ms: query.from,
            to_unix_ms: query.to,
            limit: query.limit,
            next_cursor,
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        bot::process::{
            AssociationStatus, BotAssociationEventKind, ProcessIdentity as BotProcessIdentity,
        },
        model::{CgroupResourceUsage, CgroupUnavailableReason, unix_ms},
    };
    use std::{
        future::Future,
        io::{BufRead, BufReader, Write},
        pin::Pin,
        process::{Child, Command as ProcessCommand, Stdio},
        task::{Context, Poll, Waker},
    };

    fn config(temp: &tempfile::TempDir, days: u16) -> HistoryConfig {
        HistoryConfig {
            path: temp.path().join("history.sqlite"),
            retention_days: days,
        }
    }

    fn system(time: u64, cpu: Option<f32>) -> SystemMetrics {
        SystemMetrics {
            sampled_at_unix_ms: time,
            platform: "linux".into(),
            architecture: "x86_64".into(),
            scope: "visible_os".into(),
            uptime_seconds: 0,
            cpu_count: 4,
            cpu_percent: cpu,
            memory_total_bytes: Some(1000),
            memory_used_bytes: Some(500),
            memory_available_bytes: Some(500),
            swap_total_bytes: Some(0),
            swap_used_bytes: Some(0),
            load_average: [1.0, 2.0, 3.0],
            disks_sampled_at_unix_ms: time,
            disks: Arc::new(vec![]),
            networks: vec![],
        }
    }

    fn bot_sample(bot_id: &crate::bot::BotId, sampled_at_unix_ms: u64) -> BotResourceSample {
        BotResourceSample {
            bot_id: bot_id.clone(),
            sampled_at_unix_ms,
            generation: Some(BotProcessIdentity {
                pid: 41,
                start_time_unix_seconds: 43,
            }),
            association: AssociationStatus::Associated,
            cgroup: CgroupResourceUsage::Unavailable {
                reason: CgroupUnavailableReason::MissingData,
            },
            tree_rss_bytes: Some(2048),
            rss_accounting: Some(crate::bot::process::RssAccounting::ProcessTreeSum {
                shared_memory_may_be_counted_multiple_times: true,
            }),
            tree_rss_sampled_at_unix_ms: Some(sampled_at_unix_ms),
            process_count: Some(1),
            desktop: crate::bot::process::DesktopStack::default(),
        }
    }

    fn bot_registered_event(bot_id: &crate::bot::BotId, at_unix_ms: u64) -> BotAssociationEvent {
        BotAssociationEvent {
            bot_id: bot_id.clone(),
            at_unix_ms,
            kind: BotAssociationEventKind::Registered,
            previous_generation: None,
            generation: Some(BotProcessIdentity {
                pid: 41,
                start_time_unix_seconds: 43,
            }),
            previous_status: None,
            status: Some(AssociationStatus::Associated),
        }
    }

    fn snapshot(
        system: SystemMetrics,
        processes_sampled_at_unix_ms: u64,
        processes_total: usize,
    ) -> Snapshot {
        Snapshot {
            collected_at: Instant::now(),
            system,
            processes_sampled_at_unix_ms,
            processes_total,
            processes: Arc::new(Vec::new()),
            process_threads: Arc::new(std::collections::HashMap::new()),
            bot_samples: Arc::new(Vec::new()),
            main_desktop: None,
        }
    }

    #[test]
    fn history_snapshot_captures_process_network_and_disk_metrics() {
        let time = 50_000;
        let mut base_system = system(time, Some(20.0));
        base_system.networks.push(crate::model::NetworkMetrics {
            name: "eth0".into(),
            received_bytes: 1000,
            transmitted_bytes: 2000,
            received_bytes_per_second: Some(1024.0),
            transmitted_bytes_per_second: Some(2048.0),
        });
        base_system.disks = Arc::new(vec![crate::model::DiskMetrics {
            name: "nvme0n1".into(),
            mount_point: "/".into(),
            total_bytes: Some(4096),
            available_bytes: Some(2048),
            total_read_bytes: Some(8192),
            total_written_bytes: Some(16384),
            read_bytes_per_second: Some(4096.0),
            written_bytes_per_second: Some(8192.0),
        }]);
        let observed = snapshot(base_system, time - 1000, 7);

        let point = HistoryPoint::sample_snapshot(&observed);
        assert_eq!(point.process_count.average, Some(7.0));
        assert_eq!(point.process_count.samples, 1);
        assert_eq!(point.networks.len(), 1);
        assert_eq!(point.networks[0].name, "eth0");
        assert_eq!(
            point.networks[0].received_bytes_per_second.average,
            Some(1024.0)
        );
        assert_eq!(
            point.networks[0].transmitted_bytes_per_second.average,
            Some(2048.0)
        );
        assert_eq!(point.disks.len(), 1);
        assert_eq!(point.disks[0].mount_point, "/");
        assert_eq!(point.disks[0].read_bytes_per_second.average, Some(4096.0));
        assert_eq!(
            point.disks[0].written_bytes_per_second.average,
            Some(8192.0)
        );

        let legacy_json = serde_json::to_value(&point).unwrap();
        let mut legacy_json = legacy_json;
        let object = legacy_json.as_object_mut().unwrap();
        for key in [
            "process_count",
            "networks",
            "disks",
            "networks_truncated",
            "disks_truncated",
        ] {
            object.remove(key);
        }
        let legacy: HistoryPoint = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy.process_count.samples, 0);
        assert!(legacy.networks.is_empty());
        assert!(legacy.disks.is_empty());

        let zero_processes =
            HistoryPoint::sample_snapshot(&snapshot(system(time, Some(20.0)), time, 0));
        assert_eq!(zero_processes.process_count.average, Some(0.0));
        let stale_processes = HistoryPoint::sample_snapshot(&snapshot(
            system(time, Some(20.0)),
            time - METRIC_FRESHNESS_MS - 1,
            7,
        ));
        assert_eq!(stale_processes.process_count.average, None);
    }

    #[test]
    fn history_metric_entities_are_bounded_and_keep_unavailable_distinct_from_zero() {
        let time = 50_000;
        let mut crowded_system = system(time, Some(20.0));
        crowded_system.networks = (0..MAX_HISTORY_NETWORKS + 2)
            .map(|index| crate::model::NetworkMetrics {
                name: format!("net-{index}-{}", "\"".repeat(100)),
                received_bytes: 1,
                transmitted_bytes: 1,
                received_bytes_per_second: (index == 0).then_some(0.0),
                transmitted_bytes_per_second: None,
            })
            .collect();
        crowded_system.disks = Arc::new(
            (0..MAX_HISTORY_DISKS + 2)
                .map(|index| crate::model::DiskMetrics {
                    name: format!("disk-{index}"),
                    mount_point: format!("/{}", "\\".repeat(100)),
                    total_bytes: None,
                    available_bytes: None,
                    total_read_bytes: None,
                    total_written_bytes: None,
                    read_bytes_per_second: None,
                    written_bytes_per_second: None,
                })
                .collect(),
        );
        let point = HistoryPoint::sample(&crowded_system);
        assert_eq!(point.networks.len(), MAX_HISTORY_NETWORKS);
        assert_eq!(point.disks.len(), MAX_HISTORY_DISKS);
        assert!(point.networks_truncated);
        assert!(point.disks_truncated);
        assert!(serde_json::to_vec(&point).unwrap().len() < 16_384);
        let mut aggregate = point.clone();
        aggregate.merge(&point);
        assert!(serde_json::to_vec(&aggregate).unwrap().len() < 16_384);

        let mut zero_system = system(time, Some(20.0));
        zero_system.networks.push(crate::model::NetworkMetrics {
            name: "eth0".into(),
            received_bytes: 0,
            transmitted_bytes: 0,
            received_bytes_per_second: Some(0.0),
            transmitted_bytes_per_second: None,
        });
        let zero = HistoryPoint::sample(&zero_system);
        assert_eq!(
            zero.networks[0].received_bytes_per_second.average,
            Some(0.0)
        );
        assert_eq!(zero.networks[0].transmitted_bytes_per_second.average, None);
    }

    #[test]
    fn weighted_buckets_keep_peaks_nulls_and_point_limits() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let base = now - 2 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        for (seconds, cpu) in [
            (0, Some(10.0)),
            (10, None),
            (20, Some(100.0)),
            (60, Some(100.0)),
        ] {
            database
                .record(
                    HistoryPoint::sample(&system(base + seconds * 1000, cpu)),
                    now,
                )
                .unwrap();
        }
        let query = HistoryQuery {
            from: base,
            to: base + 120_000,
            limit: 1,
        };
        let result = database.query(&query, now).unwrap();
        assert_eq!(result.resolution_ms, 60_000);
        assert_eq!(result.points.len(), 1);
        let point = &result.points[0];
        assert_eq!(point.samples, 4);
        assert_eq!(point.cpu_percent.samples, 3);
        assert_eq!(point.cpu_percent.average, Some(70.0));
        assert_eq!(point.cpu_percent.peak, Some(100.0));
        assert_eq!(point.memory_percent.average, Some(50.0));
        assert_eq!(point.swap_percent.average, None);
        assert_eq!(point.swap_used_bytes.average, Some(0.0));
        for limit in [1, 2, 3, 10, 2000] {
            let result = database
                .query(
                    &HistoryQuery {
                        limit,
                        ..query.clone()
                    },
                    now,
                )
                .unwrap();
            assert!(result.points.len() <= limit);
            assert_eq!(result.points.iter().map(|p| p.samples).sum::<u32>(), 4);
        }
    }

    #[test]
    fn unequal_minute_rollups_match_raw_samples_and_preserve_unavailable_metrics() {
        let temp = tempfile::tempdir().unwrap();
        let fixed_now = unix_ms();
        let base = (fixed_now - 2 * DAY_MS) / 60_000 * 60_000;
        let cpu_by_minute = [
            [Some(10.0), Some(20.0), None, None, None, None],
            [Some(30.0), Some(50.0), Some(70.0), Some(90.0), None, None],
            [Some(100.0), None, None, None, None, None],
            [None, None, None, None, None, None],
        ];
        let mut database = Database::open(config(&temp, 30)).unwrap();
        for (minute, samples) in cpu_by_minute.iter().enumerate() {
            for (slot, cpu) in samples.iter().copied().enumerate() {
                let sampled_at = base + minute as u64 * 60_000 + slot as u64 * INTERVAL_MS;
                database
                    .record(HistoryPoint::sample(&system(sampled_at, cpu)), fixed_now)
                    .unwrap();
            }
        }

        let result = database
            .query(
                &HistoryQuery {
                    from: base,
                    to: base + 4 * 60_000,
                    limit: 1,
                },
                fixed_now,
            )
            .unwrap();

        assert_eq!(result.resolution_ms, 60_000);
        assert_eq!(result.bucket_width_ms, 4 * 60_000);
        assert_eq!(result.points.len(), 1);
        let point = &result.points[0];
        assert_eq!(
            (point.from_unix_ms, point.to_unix_ms),
            (base, base + 4 * 60_000)
        );
        assert_eq!(point.samples, 24);
        // The raw valid CPU values sum to 370 across seven samples. Minute means
        // have unequal sample counts (2, 4, 1); averaging those means is wrong.
        assert_eq!(point.cpu_percent.samples, 7);
        assert_eq!(point.cpu_percent.average, Some(370.0 / 7.0));
        assert_eq!(point.cpu_percent.peak, Some(100.0));
        assert_eq!(point.memory_percent.samples, 24);
        assert_eq!(point.memory_percent.average, Some(50.0));
        assert_eq!(point.swap_percent.samples, 0);
        assert_eq!(point.swap_percent.average, None);
        assert_eq!(point.swap_percent.peak, None);
        assert_eq!(point.swap_used_bytes.samples, 24);
        assert_eq!(point.swap_used_bytes.average, Some(0.0));
    }

    #[test]
    fn boundary_query_across_utc_day_keeps_full_buckets_unique_and_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let fixed_now = unix_ms();
        let midnight = (fixed_now - 2 * DAY_MS) / DAY_MS * DAY_MS;
        let base = midnight - 2 * 60_000;
        let mut database = Database::open(config(&temp, 30)).unwrap();

        for sample_index in 0..24_u64 {
            let sampled_at = base + sample_index * INTERVAL_MS;
            database
                .record(
                    HistoryPoint::sample(&system(sampled_at, Some(sample_index as f32))),
                    fixed_now,
                )
                .unwrap();
        }
        // A duplicate source bucket must not replace its original value or add
        // another copy to any coarser tier.
        database
            .record(
                HistoryPoint::sample(&system(base + 2 * INTERVAL_MS, Some(999.0))),
                fixed_now,
            )
            .unwrap();

        let query = HistoryQuery {
            from: base + 15_000,
            to: base + 195_000,
            limit: 10,
        };
        let result = database.query(&query, fixed_now).unwrap();

        assert_eq!(base / DAY_MS + 1, (base + 2 * 60_000) / DAY_MS);
        assert_eq!(result.resolution_ms, 60_000);
        assert_eq!(result.bucket_width_ms, 60_000);
        assert_eq!(result.points.len(), 4);
        assert_eq!(
            result
                .points
                .iter()
                .map(|point| (point.from_unix_ms, point.to_unix_ms))
                .collect::<Vec<_>>(),
            vec![
                (base, base + 60_000),
                (base + 60_000, base + 120_000),
                (base + 120_000, base + 180_000),
                (base + 180_000, base + 240_000),
            ]
        );
        assert!(result.points[0].from_unix_ms < query.from);
        assert!(result.points[3].to_unix_ms > query.to);
        assert_eq!(
            result.points.iter().map(|point| point.samples).sum::<u32>(),
            24
        );
        assert_eq!(
            result
                .points
                .iter()
                .map(|point| point.cpu_percent.samples)
                .collect::<Vec<_>>(),
            vec![6, 6, 6, 6]
        );
        assert_eq!(
            result
                .points
                .iter()
                .map(|point| point.cpu_percent.average)
                .collect::<Vec<_>>(),
            vec![Some(2.5), Some(8.5), Some(14.5), Some(20.5)]
        );
        assert_eq!(
            result
                .points
                .iter()
                .map(|point| point.cpu_percent.peak)
                .collect::<Vec<_>>(),
            vec![Some(5.0), Some(11.0), Some(17.0), Some(23.0)]
        );
    }

    #[test]
    fn every_query_resolution_matches_sparse_raw_samples_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        let fixed_now = unix_ms();
        let mut database = Database::open(config(&temp, 60)).unwrap();
        let cases = [
            (INTERVAL_MS, 12 * 60 * 60 * 1000),
            (60_000, 2 * DAY_MS),
            (300_000, 14 * DAY_MS),
            (3_600_000, 45 * DAY_MS),
        ];

        for (resolution, age) in cases {
            let base = (fixed_now - age) / resolution * resolution;
            let raw_by_bucket: Vec<Vec<(u64, Option<f32>)>> = if resolution == INTERVAL_MS {
                vec![
                    vec![(0, Some(10.0))],
                    vec![(0, Some(20.0))],
                    vec![(0, None)],
                    vec![(0, None)],
                ]
            } else {
                vec![
                    vec![(0, Some(10.0))],
                    vec![
                        (0, Some(20.0)),
                        (INTERVAL_MS, None),
                        (2 * INTERVAL_MS, Some(40.0)),
                    ],
                    vec![
                        (0, Some(60.0)),
                        (INTERVAL_MS, None),
                        (2 * INTERVAL_MS, Some(80.0)),
                        (3 * INTERVAL_MS, Some(100.0)),
                        (4 * INTERVAL_MS, None),
                    ],
                    vec![(resolution - INTERVAL_MS, None)],
                ]
            };
            for (bucket_index, samples) in raw_by_bucket.iter().enumerate() {
                for (offset, cpu) in samples {
                    let sampled_at = base + bucket_index as u64 * resolution + offset;
                    database
                        .record(HistoryPoint::sample(&system(sampled_at, *cpu)), fixed_now)
                        .unwrap();
                }
            }

            let query_from = base + 1;
            let query_to = base + 4 * resolution - 1;
            let combined_query = HistoryQuery {
                from: query_from,
                to: query_to,
                limit: 1,
            };
            let combined_before_duplicate = database.query(&combined_query, fixed_now).unwrap();

            // Rewriting the sparsely populated first source bucket with a
            // different value must leave both the source and rollup tiers intact.
            database
                .record(HistoryPoint::sample(&system(base, Some(999.0))), fixed_now)
                .unwrap();

            let split = database
                .query(
                    &HistoryQuery {
                        from: query_from,
                        to: query_to,
                        limit: 4,
                    },
                    fixed_now,
                )
                .unwrap();
            let combined = database.query(&combined_query, fixed_now).unwrap();
            let (
                expected_bucket_samples,
                expected_cpu_samples,
                expected_averages,
                expected_peaks,
                expected_total_samples,
                expected_total_cpu_samples,
                expected_average,
                expected_peak,
            ) = if resolution == INTERVAL_MS {
                (
                    vec![1, 1, 1, 1],
                    vec![1, 1, 0, 0],
                    vec![Some(10.0), Some(20.0), None, None],
                    vec![Some(10.0), Some(20.0), None, None],
                    4,
                    2,
                    Some(15.0),
                    Some(20.0),
                )
            } else {
                (
                    vec![1, 3, 5, 1],
                    vec![1, 2, 3, 0],
                    vec![Some(10.0), Some(30.0), Some(80.0), None],
                    vec![Some(10.0), Some(40.0), Some(100.0), None],
                    10,
                    6,
                    Some(310.0 / 6.0),
                    Some(100.0),
                )
            };

            assert_eq!(split.resolution_ms, resolution);
            assert_eq!(split.bucket_width_ms, resolution);
            assert_eq!(split.points.len(), 4);
            assert_eq!(
                split
                    .points
                    .iter()
                    .map(|point| (point.from_unix_ms, point.to_unix_ms))
                    .collect::<Vec<_>>(),
                (0..4)
                    .map(|index| { (base + index * resolution, base + (index + 1) * resolution,) })
                    .collect::<Vec<_>>()
            );
            assert!(split.points[0].from_unix_ms < query_from);
            assert!(split.points[3].to_unix_ms > query_to);
            assert_eq!(
                split
                    .points
                    .iter()
                    .map(|point| point.samples)
                    .collect::<Vec<_>>(),
                expected_bucket_samples
            );
            assert_eq!(
                split
                    .points
                    .iter()
                    .map(|point| point.cpu_percent.samples)
                    .collect::<Vec<_>>(),
                expected_cpu_samples
            );
            assert_eq!(
                split
                    .points
                    .iter()
                    .map(|point| point.cpu_percent.average)
                    .collect::<Vec<_>>(),
                expected_averages
            );
            assert_eq!(
                split
                    .points
                    .iter()
                    .map(|point| point.cpu_percent.peak)
                    .collect::<Vec<_>>(),
                expected_peaks
            );

            assert_eq!(combined.resolution_ms, resolution);
            assert_eq!(combined.bucket_width_ms, 4 * resolution);
            assert_eq!(combined.points.len(), 1);
            let point = &combined.points[0];
            assert_eq!(
                (point.from_unix_ms, point.to_unix_ms),
                (base, base + 4 * resolution)
            );
            assert_eq!(point.samples, expected_total_samples);
            assert_eq!(point.cpu_percent.samples, expected_total_cpu_samples);
            assert_eq!(point.cpu_percent.average, expected_average);
            assert_eq!(point.cpu_percent.peak, expected_peak);
            assert_eq!(point.memory_percent.samples, expected_total_samples);
            assert_eq!(point.memory_percent.average, Some(50.0));
            assert_eq!(point.memory_percent.peak, Some(50.0));
            assert_eq!(point.memory_used_bytes.samples, expected_total_samples);
            assert_eq!(point.memory_used_bytes.average, Some(500.0));
            assert_eq!(point.memory_used_bytes.peak, Some(500.0));
            assert_eq!(point.memory_total_bytes.samples, expected_total_samples);
            assert_eq!(point.memory_total_bytes.average, Some(1000.0));
            assert_eq!(point.memory_total_bytes.peak, Some(1000.0));
            assert_eq!(point.swap_percent.samples, 0);
            assert_eq!(point.swap_percent.average, None);
            assert_eq!(point.swap_percent.peak, None);
            assert_eq!(point.swap_used_bytes.samples, expected_total_samples);
            assert_eq!(point.swap_used_bytes.average, Some(0.0));
            assert_eq!(point.swap_used_bytes.peak, Some(0.0));
            assert_eq!(point.swap_total_bytes.samples, expected_total_samples);
            assert_eq!(point.swap_total_bytes.average, Some(0.0));
            assert_eq!(point.swap_total_bytes.peak, Some(0.0));
            for (load, expected) in point.load_average.iter().zip([1.0, 2.0, 3.0]) {
                assert_eq!(load.samples, expected_total_samples);
                assert_eq!(load.average, Some(expected));
                assert_eq!(load.peak, Some(expected));
            }
            assert_eq!(
                serde_json::to_value(&combined).unwrap(),
                serde_json::to_value(&combined_before_duplicate).unwrap(),
                "a repeated source bucket must not change any query resolution"
            );
        }
    }

    #[test]
    fn query_resolution_switches_on_both_sides_of_each_retention_age_threshold() {
        let temp = tempfile::tempdir().unwrap();
        let fixed_now = unix_ms();
        let mut database = Database::open(config(&temp, 60)).unwrap();
        let cases = [
            (DAY_MS - INTERVAL_MS, INTERVAL_MS),
            (DAY_MS + INTERVAL_MS, 60_000),
            (7 * DAY_MS - INTERVAL_MS, 60_000),
            (7 * DAY_MS + INTERVAL_MS, 300_000),
            (30 * DAY_MS - INTERVAL_MS, 300_000),
            (30 * DAY_MS + INTERVAL_MS, 3_600_000),
        ];

        for (age, expected_resolution) in cases {
            let from = fixed_now - age;
            let sampled_at = from / INTERVAL_MS * INTERVAL_MS;
            database
                .record(
                    HistoryPoint::sample(&system(sampled_at, Some(25.0))),
                    fixed_now,
                )
                .unwrap();
            let result = database
                .query(
                    &HistoryQuery {
                        from,
                        to: from + 1,
                        limit: 1,
                    },
                    fixed_now,
                )
                .unwrap();

            assert_eq!(
                result.resolution_ms, expected_resolution,
                "age {age} ms must select the expected query resolution"
            );
            assert_eq!(result.retention_days, 60);
            assert_eq!(result.points.len(), 1);
            assert_eq!(
                (result.points[0].from_unix_ms, result.points[0].to_unix_ms),
                (
                    from / expected_resolution * expected_resolution,
                    from / expected_resolution * expected_resolution + expected_resolution,
                )
            );
        }
    }

    #[test]
    fn retention_applies_to_every_tier_and_reuses_free_pages() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        for age in [
            0,
            DAY_MS - INTERVAL_MS,
            DAY_MS + INTERVAL_MS,
            7 * DAY_MS - 60_000,
            7 * DAY_MS + 60_000,
            30 * DAY_MS - 3_600_000,
            31 * DAY_MS,
        ] {
            database
                .record(HistoryPoint::sample(&system(now - age, Some(20.0))), now)
                .unwrap();
        }
        let mut batches = 0;
        loop {
            let batch = database.cleanup_batch(now).unwrap();
            batches += 1;
            assert!(batch.rows_deleted <= RETENTION_BATCH_ROWS);
            if !batch.pending {
                break;
            }
            assert!(
                batches < 10,
                "fixture should finish within ten bounded batches"
            );
        }
        assert!(batches > 0);
        for (tier, keep) in TIERS
            .into_iter()
            .zip([DAY_MS, 7 * DAY_MS, 30 * DAY_MS, 30 * DAY_MS])
        {
            let oldest: u64 = database
                .connection
                .query_row(
                    "SELECT min(bucket_unix_ms) FROM system_history WHERE resolution_ms=?1",
                    [tier as i64],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap() as u64;
            assert!(oldest >= now - keep);
        }
        let empty = database
            .query(
                &HistoryQuery {
                    from: now - 40 * DAY_MS,
                    to: now - 35 * DAY_MS,
                    limit: 1000,
                },
                now,
            )
            .unwrap();
        assert!(empty.points.is_empty());
        database.config.retention_days = 1;
        loop {
            let batch = database.cleanup_batch(now).unwrap();
            assert!(batch.rows_deleted <= RETENTION_BATCH_ROWS);
            if !batch.pending {
                break;
            }
        }
        let expired: i64 = database
            .connection
            .query_row(
                "SELECT count(*) FROM system_history WHERE bucket_unix_ms<?1",
                [(now - DAY_MS) as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(expired, 0);
        assert_eq!(
            database
                .connection
                .query_row("PRAGMA max_page_count", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            65536
        );
    }

    #[test]
    fn bot_history_uses_configured_time_retention_for_samples_events_and_queries() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let cutoff = now - DAY_MS;
        let bot_id = crate::bot::BotId::new("retained-bot").unwrap();
        let mut database = Database::open(config(&temp, 1)).unwrap();
        let timestamps = [
            cutoff - BOT_HISTORY_INTERVAL_MS,
            cutoff,
            now - BOT_HISTORY_INTERVAL_MS,
        ];
        database
            .write_bots(BotHistoryBatch {
                samples: timestamps
                    .iter()
                    .map(|at| bot_sample(&bot_id, *at))
                    .collect(),
                events: timestamps
                    .iter()
                    .map(|at| bot_registered_event(&bot_id, *at))
                    .collect(),
            })
            .unwrap();

        let batch = database.cleanup_batch(now).unwrap();
        assert_eq!(batch.rows_deleted, 2);
        assert!(!batch.pending);

        let query = BotHistoryQuery {
            bot_id: bot_id.clone(),
            from: now - 10 * DAY_MS,
            to: now,
            limit: 100,
        };
        let result = database.query_bots(&query, now).unwrap();
        assert_eq!(result.from_unix_ms, cutoff);
        assert_eq!(result.retention_days, 1);
        assert_eq!(result.records.len(), 2);
        assert_eq!(result.events.len(), 2);
        assert_eq!(result.records[0].sampled_at_unix_ms, cutoff);
        assert_eq!(result.events[0].at_unix_ms, cutoff);
    }

    #[test]
    fn retention_keeps_exact_cutoff_and_removes_older_rows_in_each_tier() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        let keeps = [DAY_MS, 7 * DAY_MS, 30 * DAY_MS, 30 * DAY_MS];

        for (resolution, keep) in TIERS.into_iter().zip(keeps) {
            let cutoff = now - keep;
            for bucket in [cutoff - resolution, cutoff, cutoff + resolution] {
                let mut point = HistoryPoint::sample(&system(bucket, Some(1.0)));
                point.from_unix_ms = bucket;
                point.to_unix_ms = bucket + resolution;
                database
                    .connection
                    .execute(
                        "INSERT INTO system_history VALUES (?1,?2,?3)",
                        params![
                            resolution as i64,
                            bucket as i64,
                            serde_json::to_string(&point).unwrap()
                        ],
                    )
                    .unwrap();
            }
        }

        let batch = database.cleanup_batch(now).unwrap();
        assert_eq!(batch.rows_deleted, TIERS.len());
        assert!(!batch.pending);
        for resolution in TIERS {
            let remaining: i64 = database
                .connection
                .query_row(
                    "SELECT count(*) FROM system_history WHERE resolution_ms=?1",
                    [resolution as i64],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                remaining, 2,
                "resolution {resolution} must keep cutoff rows"
            );
            let oldest: i64 = database
                .connection
                .query_row(
                    "SELECT min(bucket_unix_ms) FROM system_history WHERE resolution_ms=?1",
                    [resolution as i64],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(
                oldest as u64,
                now - keeps[TIERS.iter().position(|tier| *tier == resolution).unwrap()]
            );
        }
    }

    #[test]
    fn retention_failure_is_reported_and_retried_without_losing_rows() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        let resolution = TIERS[0];
        let cutoff = now - DAY_MS;
        let mut point = HistoryPoint::sample(&system(cutoff - resolution, Some(1.0)));
        point.from_unix_ms = cutoff - resolution;
        point.to_unix_ms = cutoff;
        database
            .connection
            .execute(
                "INSERT INTO system_history VALUES (?1,?2,?3)",
                params![
                    resolution as i64,
                    point.from_unix_ms as i64,
                    serde_json::to_string(&point).unwrap()
                ],
            )
            .unwrap();
        database
            .connection
            .execute_batch(
                "CREATE TRIGGER fail_retention_delete BEFORE DELETE ON system_history
             BEGIN SELECT RAISE(ABORT, 'injected retention failure'); END;",
            )
            .unwrap();

        let status = Mutex::new(RetentionStatus {
            pending: true,
            ..RetentionStatus::default()
        });
        let failed_at = now;
        let failure = database
            .cleanup_batch_if_due(now, &status)
            .expect("first pass is due");
        assert!(failure.is_err());
        publish_retention_attempt(&status, failed_at, failure);
        let failed_status = status.lock().unwrap().clone();
        assert!(failed_status.pending);
        assert_eq!(failed_status.consecutive_failures, 1);
        let failure_message = failed_status.last_error.clone().unwrap();
        assert!(failure_message.contains("injected retention failure"));
        let remaining: i64 = database
            .connection
            .query_row(
                "SELECT count(*) FROM system_history WHERE resolution_ms=?1",
                [resolution as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            remaining, 1,
            "a failed transaction must roll back the batch"
        );

        database
            .connection
            .execute_batch("DROP TRIGGER fail_retention_delete;")
            .unwrap();
        thread::sleep(RETENTION_RETRY_INTERVAL + Duration::from_millis(10));
        let retried_at = now + RETENTION_RETRY_INTERVAL.as_millis() as u64;
        let retry = database
            .cleanup_batch_if_due(retried_at, &status)
            .expect("failure schedules retry");
        assert!(retry.is_ok());
        publish_retention_attempt(&status, retried_at, retry);
        let recovered = status.lock().unwrap().clone();
        assert!(!recovered.pending);
        assert_eq!(recovered.consecutive_failures, 0);
        assert!(recovered.last_error.is_none());
        assert_eq!(recovered.rows_deleted, 1);
        let report = serde_json::json!({
            "fixed_now_unix_ms": now,
            "failed_attempt": {
                "pending": failed_status.pending,
                "consecutive_failures": failed_status.consecutive_failures,
                "last_error": failure_message,
                "rows_rolled_back_and_still_present": remaining,
            },
            "recovered_attempt": {
                "pending": recovered.pending,
                "consecutive_failures": recovered.consecutive_failures,
                "last_error": recovered.last_error,
                "rows_deleted": recovered.rows_deleted,
            },
            "retry_interval_ms": RETENTION_RETRY_INTERVAL.as_millis(),
        });
        println!(
            "H05_RETENTION_RETRY_REPORT={}",
            serde_json::to_string(&report).unwrap()
        );
        if let Some(report_path) = std::env::var_os("BOT_VM_OPS_H05_RETRY_REPORT") {
            let report_path = PathBuf::from(report_path);
            fs::create_dir_all(report_path.parent().unwrap_or(Path::new("."))).unwrap();
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
    }

    #[test]
    fn post_commit_maintenance_failure_keeps_committed_count_and_retry_does_not_double_count() {
        let temp = tempfile::tempdir().unwrap();
        let now = 100 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        let resolution = TIERS[0];
        let cutoff = now - DAY_MS;
        let bucket = cutoff - resolution;
        let mut point = HistoryPoint::sample(&system(bucket, Some(1.0)));
        point.from_unix_ms = bucket;
        point.to_unix_ms = bucket + resolution;
        database
            .connection
            .execute(
                "INSERT INTO system_history VALUES (?1,?2,?3)",
                params![
                    resolution as i64,
                    bucket as i64,
                    serde_json::to_string(&point).unwrap()
                ],
            )
            .unwrap();
        database.fail_post_commit_maintenance = true;
        let status = Mutex::new(RetentionStatus {
            pending: true,
            ..RetentionStatus::default()
        });

        let failed_at = now;
        let failure = database
            .cleanup_batch_if_due(failed_at, &status)
            .expect("pending cleanup is due");
        assert!(failure.is_err());
        publish_retention_attempt(&status, failed_at, failure);
        let remaining: i64 = database
            .connection
            .query_row(
                "SELECT count(*) FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms=?2",
                params![resolution as i64, bucket as i64],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0, "the delete transaction already committed");
        let failed = status.lock().unwrap().clone();
        assert!(failed.pending);
        assert_eq!(failed.rows_deleted, 1);
        assert_eq!(failed.last_batch_rows_deleted, 1);
        assert_eq!(failed.consecutive_failures, 1);
        assert!(
            failed
                .last_error
                .as_deref()
                .unwrap()
                .contains("post-commit")
        );
        assert_eq!(failed.recent_batches[0].rows_deleted, Some(1));
        assert!(failed.recent_batches[0].error.is_some());

        thread::sleep(RETENTION_RETRY_INTERVAL + Duration::from_millis(10));
        let recovered_at = now + RETENTION_RETRY_INTERVAL.as_millis() as u64 + 10;
        let retry = database
            .cleanup_batch_if_due(recovered_at, &status)
            .expect("failed maintenance schedules a retry");
        assert!(retry.is_ok());
        publish_retention_attempt(&status, recovered_at, retry);
        let recovered = status.lock().unwrap().clone();
        assert!(!recovered.pending);
        assert_eq!(
            recovered.rows_deleted, 1,
            "the retry must not count the delete twice"
        );
        assert_eq!(recovered.last_batch_rows_deleted, 0);
        assert_eq!(recovered.consecutive_failures, 0);
        assert!(recovered.last_error.is_none());
        assert_eq!(recovered.recent_batches.len(), 2);
        assert_eq!(recovered.recent_batches[1].rows_deleted, Some(0));
        assert!(recovered.recent_batches[1].error.is_none());

        let report = serde_json::json!({
            "fixed_now_unix_ms": now,
            "failed_attempt": {
                "pending": failed.pending,
                "committed_rows_deleted": failed.rows_deleted,
                "rows_remaining": remaining,
                "consecutive_failures": failed.consecutive_failures,
                "last_error": failed.last_error,
            },
            "retry_attempt": {
                "pending": recovered.pending,
                "rows_deleted_this_batch": recovered.last_batch_rows_deleted,
                "cumulative_rows_deleted": recovered.rows_deleted,
                "consecutive_failures": recovered.consecutive_failures,
                "last_error": recovered.last_error,
            },
            "retry_interval_ms": RETENTION_RETRY_INTERVAL.as_millis(),
        });
        println!(
            "H05_POST_COMMIT_REPORT={}",
            serde_json::to_string(&report).unwrap()
        );
        if let Some(report_path) = std::env::var_os("BOT_VM_OPS_H05_POST_COMMIT_REPORT") {
            let report_path = PathBuf::from(report_path);
            fs::create_dir_all(report_path.parent().unwrap_or(Path::new("."))).unwrap();
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
    }

    #[test]
    fn retention_batch_report_records_bounded_progress_and_sqlite_growth() {
        let temp = tempfile::tempdir().unwrap();
        let fixed_now = 100 * DAY_MS;
        let mut database = Database::open(config(&temp, 30)).unwrap();
        let transaction = database.connection.transaction().unwrap();
        for (resolution, keep) in
            TIERS
                .into_iter()
                .zip([DAY_MS, 7 * DAY_MS, 30 * DAY_MS, 30 * DAY_MS])
        {
            let base = (fixed_now - keep - 60 * DAY_MS) / resolution * resolution;
            for index in 0..512_u64 {
                let bucket = base + index * resolution;
                let mut point = HistoryPoint::sample(&system(bucket, Some(1.0)));
                point.from_unix_ms = bucket;
                point.to_unix_ms = bucket + resolution;
                transaction
                    .execute(
                        "INSERT INTO system_history VALUES (?1,?2,?3)",
                        params![
                            resolution as i64,
                            bucket as i64,
                            serde_json::to_string(&point).unwrap()
                        ],
                    )
                    .unwrap();
            }
        }
        transaction.commit().unwrap();

        let observe = |database: &Database| {
            let page_count: i64 = database
                .connection
                .query_row("PRAGMA page_count", [], |row| row.get(0))
                .unwrap();
            let freelist_count: i64 = database
                .connection
                .query_row("PRAGMA freelist_count", [], |row| row.get(0))
                .unwrap();
            let wal_path = protected_paths(&database.config.path)[1].clone();
            serde_json::json!({
                "database_bytes": fs::metadata(&database.config.path).map(|metadata| metadata.len()).unwrap_or(0),
                "wal_bytes": fs::metadata(wal_path).map(|metadata| metadata.len()).unwrap_or(0),
                "page_count": page_count,
                "freelist_count": freelist_count,
            })
        };
        let before = observe(&database);
        let status = Mutex::new(RetentionStatus {
            pending: true,
            ..RetentionStatus::default()
        });
        let mut rounds = 0;
        while status
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pending
        {
            let result = database
                .cleanup_batch_if_due(fixed_now, &status)
                .expect("pending cleanup is due");
            assert!(result.is_ok());
            publish_retention_attempt(&status, fixed_now, result);
            rounds += 1;
            assert!(rounds <= 10, "fixture should drain in ten bounded rounds");
        }
        let status = status
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let after = observe(&database);
        let batch_rows: Vec<usize> = status
            .recent_batches
            .iter()
            .map(|batch| batch.rows_deleted.unwrap_or_default())
            .collect();
        let batch_details: Vec<serde_json::Value> = status
            .recent_batches
            .iter()
            .map(|batch| {
                serde_json::json!({
                    "attempted_at_unix_ms": batch.attempted_at_unix_ms,
                    "duration_us": batch.duration_us,
                    "rows_deleted": batch.rows_deleted,
                    "pending": batch.pending,
                    "error": batch.error,
                })
            })
            .collect();
        assert_eq!(status.rows_deleted, 4 * 512);
        assert_eq!(batch_rows.iter().sum::<usize>(), 4 * 512);
        assert!(batch_rows.iter().all(|rows| *rows <= RETENTION_BATCH_ROWS));
        assert_eq!(batch_rows.len(), rounds);
        assert!(!status.pending);
        assert_eq!(status.consecutive_failures, 0);
        assert!(status.last_error.is_none());

        let report = serde_json::json!({
            "platform": std::env::consts::OS,
            "architecture": std::env::consts::ARCH,
            "fixed_now_unix_ms": fixed_now,
            "batch_row_cap": RETENTION_BATCH_ROWS,
            "batch_rows_deleted": batch_rows,
            "batch_durations_us": status.recent_batches.iter().map(|batch| batch.duration_us).collect::<Vec<_>>(),
            "batches": batch_details,
            "total_rows_deleted": status.rows_deleted,
            "completed_batches": status.batches,
            "pending": status.pending,
            "consecutive_failures": status.consecutive_failures,
            "database_before": before,
            "database_after": after,
            "scope_note": "Fixed-clock bounded SQLite fixture on the current host; not Linux or 24-hour stability evidence.",
        });
        println!(
            "H05_RETENTION_BATCH_REPORT={}",
            serde_json::to_string(&report).unwrap()
        );
        if let Some(report_path) = std::env::var_os("BOT_VM_OPS_H05_BATCH_REPORT") {
            let report_path = PathBuf::from(report_path);
            fs::create_dir_all(report_path.parent().unwrap_or(Path::new("."))).unwrap();
            fs::write(report_path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
        }
    }

    #[tokio::test]
    async fn worker_persists_without_a_browser_flushes_and_deduplicates_after_restart() {
        let temp = tempfile::tempdir().unwrap();
        let now = unix_ms();
        let time = now.saturating_sub(30_000);
        let config = config(&temp, 30);
        let handle = HistoryHandle::start(config.clone()).await.unwrap();
        let sample = system(time, Some(43.0));
        handle.service.record(&sample);
        handle.service.record(&sample);
        let query = HistoryQuery {
            from: time - INTERVAL_MS,
            to: now,
            limit: 1000,
        };
        let first = handle.service.query(query.clone()).await.unwrap();
        assert_eq!(first.points.iter().map(|p| p.samples).sum::<u32>(), 1);
        handle.stop().await.unwrap();
        let reopened = HistoryHandle::start(config).await.unwrap();
        reopened.service.record(&sample);
        let responses = tokio::join!(
            reopened.service.query(query.clone()),
            reopened.service.query(query)
        );
        for result in [responses.0, responses.1] {
            let result = result.unwrap();
            assert_eq!(result.points.len(), 1);
            assert_eq!(result.points[0].cpu_percent.average, Some(43.0));
            assert_eq!(result.points[0].samples, 1);
        }
        reopened.stop().await.unwrap();
    }

    #[tokio::test]
    async fn admission_linearized_before_close_is_drained_after_close() {
        let temp = tempfile::tempdir().unwrap();
        let config = config(&temp, 30);
        let handle = HistoryHandle::start(config.clone()).await.unwrap();

        // Hold a real submission permit to model a producer paused after its
        // admission CAS and before its nonblocking queue send.
        let permit = handle
            .service
            .begin_submission()
            .expect("the open gate admits the producer");
        handle.request_stop();
        assert!(
            handle.service.begin_submission().is_none(),
            "the close RMW rejects admissions that linearize afterward"
        );

        let sample_time = unix_ms().saturating_sub(20_000);
        handle.service.record_point_admitted(
            HistoryPoint::sample(&system(sample_time, Some(55.0))),
            permit,
        );
        handle
            .stop()
            .await
            .expect("shutdown waits for the pre-close producer and drains its send");

        let connection = Connection::open(config.path).unwrap();
        let persisted: i64 = connection
            .query_row(
                "SELECT count(*) FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms=?2",
                params![
                    INTERVAL_MS as i64,
                    (sample_time / INTERVAL_MS * INTERVAL_MS) as i64
                ],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(persisted, 1, "the admitted sample must survive shutdown");
    }

    #[tokio::test]
    async fn full_queue_and_query_slots_reject_work_without_waiting() {
        let (sender, _receiver) = mpsc::sync_channel(1);
        let service = HistoryService {
            sender,
            next_bucket: Arc::new(AtomicU64::new(0)),
            next_process_bucket: Arc::new(AtomicU64::new(0)),
            next_bot_bucket: Arc::new(AtomicU64::new(0)),
            last_disk_capacity_sampled_at: Arc::new(AtomicU64::new(0)),
            dropped: Arc::new(AtomicU64::new(0)),
            rejected_queries: Arc::new(AtomicU64::new(0)),
            failure: Arc::new(AtomicBool::new(false)),
            gate: Arc::new(AtomicUsize::new(0)),
            slots: Arc::new(Semaphore::new(4)),
            retention_days: 30,
        };
        let now = unix_ms();
        service.record(&system(now - 20_000, Some(1.0)));
        service.record(&system(now, Some(2.0)));
        assert_eq!(service.dropped.load(Ordering::Relaxed), 1);
        let query = HistoryQuery {
            from: now - 60_000,
            to: now,
            limit: 1000,
        };
        assert!(matches!(
            service.query(query.clone()).await,
            Err(HistoryError::Busy)
        ));
        assert_eq!(service.rejected_queries(), 1);
        let _all_slots = service.slots.clone().try_acquire_many_owned(4).unwrap();
        assert!(matches!(
            service.query(query).await,
            Err(HistoryError::Busy)
        ));
        assert_eq!(service.rejected_queries(), 2);
    }

    #[tokio::test]
    async fn worker_panic_fails_queries_instead_of_returning_empty_data() {
        let temp = tempfile::tempdir().unwrap();
        let handle = HistoryHandle::start(config(&temp, 30)).await.unwrap();
        let service = handle.service.clone();
        assert!(service.sender.try_send(Command::Crash).is_ok());

        let result = tokio::time::timeout(
            Duration::from_secs(2),
            service.query(HistoryQuery {
                from: unix_ms().saturating_sub(60_000),
                to: unix_ms(),
                limit: 10,
            }),
        )
        .await
        .expect("worker failure must return promptly");
        assert!(matches!(result, Err(HistoryError::Unavailable)));
        assert_eq!(service.rejected_queries(), 1);
        assert!(
            handle.stop().await.is_err(),
            "stop must surface the worker panic"
        );
    }

    fn pause_worker(handle: &HistoryHandle) -> mpsc::Sender<()> {
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        assert!(
            handle
                .service
                .sender
                .try_send(Command::Pause {
                    entered: entered_tx,
                    release: release_rx,
                })
                .is_ok()
        );
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker did not enter the pause fixture");
        release_tx
    }

    fn poll_once<F: Future>(future: Pin<&mut F>) -> Poll<F::Output> {
        let mut context = Context::from_waker(Waker::noop());
        future.poll(&mut context)
    }

    #[tokio::test]
    async fn shutdown_counts_an_enqueued_query_once() {
        let temp = tempfile::tempdir().unwrap();
        let handle = HistoryHandle::start(config(&temp, 30)).await.unwrap();
        let service = handle.service.clone();
        let release = pause_worker(&handle);
        let mut query = Box::pin(service.query(HistoryQuery {
            from: unix_ms().saturating_sub(60_000),
            to: unix_ms(),
            limit: 10,
        }));
        assert!(poll_once(query.as_mut()).is_pending());
        assert_eq!(service.rejected_queries(), 0);

        handle.request_stop();
        release.send(()).unwrap();
        handle.stop().await.unwrap();
        assert!(matches!(
            poll_once(query.as_mut()),
            Poll::Ready(Err(HistoryError::Unavailable))
        ));
        assert_eq!(service.rejected_queries(), 1);
    }

    #[tokio::test]
    async fn draining_a_timed_out_query_does_not_count_it_again() {
        let temp = tempfile::tempdir().unwrap();
        let handle = HistoryHandle::start(config(&temp, 30)).await.unwrap();
        let service = handle.service.clone();
        let release = pause_worker(&handle);
        let mut query = Box::pin(service.query_with_timeout(
            HistoryQuery {
                from: unix_ms().saturating_sub(60_000),
                to: unix_ms(),
                limit: 10,
            },
            Duration::from_millis(10),
        ));
        assert!(poll_once(query.as_mut()).is_pending());
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(matches!(
            poll_once(query.as_mut()),
            Poll::Ready(Err(HistoryError::Busy))
        ));
        assert_eq!(service.rejected_queries(), 1);

        handle.request_stop();
        release.send(()).unwrap();
        handle.stop().await.unwrap();
        assert_eq!(service.rejected_queries(), 1);
    }

    #[cfg(unix)]
    fn fill_stderr_pipe() {
        use std::io;

        let fd = 2;
        let original = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        assert!(original >= 0, "get child stderr flags");
        assert!(unsafe { libc::fcntl(fd, libc::F_SETFL, original | libc::O_NONBLOCK) } >= 0);
        let bytes = [b'X'; 4096];
        loop {
            let written = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
            if written >= 0 {
                continue;
            }
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::WouldBlock {
                break;
            }
            if error.kind() != io::ErrorKind::Interrupted {
                panic!("fill child stderr pipe: {error}");
            }
        }
        assert!(unsafe { libc::fcntl(fd, libc::F_SETFL, original) } >= 0);
    }

    #[cfg(unix)]
    struct TestChild {
        process: Child,
        stdout_reader: Option<thread::JoinHandle<()>>,
        stderr_reader: Option<thread::JoinHandle<()>>,
    }

    #[cfg(unix)]
    impl Drop for TestChild {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
            if let Some(reader) = self.stderr_reader.take() {
                let _ = reader.join();
            }
            if let Some(reader) = self.stdout_reader.take() {
                let _ = reader.join();
            }
        }
    }

    #[cfg(unix)]
    fn verify_blocked_log_child(mode: &str, database_path: &Path, marker: &str) {
        const CHILD_TEST: &str =
            "history::tests::blocked_stderr_log_does_not_block_shutdown_or_drop";
        const MODE_ENV: &str = "BOT_VM_OPS_TEST_BLOCKED_LOG_MODE";
        const DATABASE_ENV: &str = "BOT_VM_OPS_TEST_BLOCKED_LOG_DATABASE";

        let mut child = TestChild {
            process: ProcessCommand::new(std::env::current_exe().unwrap())
                .args(["--exact", CHILD_TEST, "--nocapture"])
                .env(MODE_ENV, mode)
                .env(DATABASE_ENV, database_path)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .expect("spawn blocked-stderr child test"),
            stdout_reader: None,
            stderr_reader: None,
        };
        let stdout = child.process.stdout.take().unwrap();
        let (line_tx, line_rx) = mpsc::channel();
        child.stdout_reader = Some(thread::spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match stdout.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if line_tx.send(line).is_err() {
                            break;
                        }
                    }
                }
            }
        }));

        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "child did not report {marker}");
            let line = line_rx
                .recv_timeout(remaining)
                .expect("blocked-stderr child exceeded its timeout");
            if line.trim() == marker {
                break;
            }
        }

        let stderr = child.process.stderr.take().unwrap();
        child.stderr_reader = Some(thread::spawn(move || {
            let mut stderr = stderr;
            let mut sink = std::io::sink();
            let _ = std::io::copy(&mut stderr, &mut sink);
        }));
        let exit_deadline = Instant::now() + Duration::from_secs(6);
        let status = loop {
            if let Some(status) = child.process.try_wait().unwrap() {
                break status;
            }
            assert!(
                Instant::now() < exit_deadline,
                "child did not exit after {marker}"
            );
            thread::sleep(Duration::from_millis(10));
        };
        assert!(
            status.success(),
            "child exited unsuccessfully after {marker}: {status}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn blocked_stderr_log_does_not_block_shutdown_or_drop() {
        const MODE_ENV: &str = "BOT_VM_OPS_TEST_BLOCKED_LOG_MODE";
        const DATABASE_ENV: &str = "BOT_VM_OPS_TEST_BLOCKED_LOG_DATABASE";
        if let Ok(mode) = std::env::var(MODE_ENV) {
            let path = PathBuf::from(std::env::var_os(DATABASE_ENV).unwrap());
            let handle = HistoryHandle::start(HistoryConfig {
                path: path.clone(),
                retention_days: 30,
            })
            .await
            .unwrap();
            let blocker = Connection::open(&path).unwrap();
            blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
            fill_stderr_pipe();
            TEST_DROP_LOG_REACHED.store(false, Ordering::Relaxed);

            let service = handle.service.clone();
            let (producer_done_tx, producer_done_rx) = mpsc::channel();
            let producer = thread::spawn(move || {
                let base = unix_ms().saturating_sub(300 * INTERVAL_MS);
                for index in 0..256_u64 {
                    service.record(&system(base + index * INTERVAL_MS, Some(30.0)));
                }
                let _ = producer_done_tx.send(());
            });
            let log_deadline = Instant::now() + Duration::from_secs(5);
            while !TEST_DROP_LOG_REACHED.load(Ordering::Acquire) {
                assert!(
                    Instant::now() < log_deadline,
                    "record never reached its drop logger"
                );
                thread::sleep(Duration::from_millis(1));
            }
            assert!(
                producer_done_rx
                    .recv_timeout(Duration::from_millis(50))
                    .is_err(),
                "record must remain blocked on the full stderr pipe"
            );

            let started = Instant::now();
            match mode.as_str() {
                "stop" => {
                    let result = tokio::time::timeout(Duration::from_secs(4), handle.stop())
                        .await
                        .expect("stop exceeded its three-second bound");
                    assert!(
                        result.is_err(),
                        "the locked accepted batch should fail explicitly"
                    );
                    assert!(started.elapsed() < SHUTDOWN_WAIT_LIMIT);
                    writeln!(std::io::stdout().lock(), "STOP_RETURNED").unwrap();
                }
                "drop" => {
                    drop(handle);
                    assert!(started.elapsed() < SHUTDOWN_WAIT_LIMIT);
                    writeln!(std::io::stdout().lock(), "DROP_RETURNED").unwrap();
                }
                other => panic!("unknown child mode: {other}"),
            }
            drop(blocker);
            producer
                .join()
                .expect("record producer thread did not finish");
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        verify_blocked_log_child("stop", &temp.path().join("stop.sqlite"), "STOP_RETURNED");
        verify_blocked_log_child("drop", &temp.path().join("drop.sqlite"), "DROP_RETURNED");
    }

    #[test]
    fn rejects_symlinks_insecure_files_and_second_writer() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let config = config(&temp, 30);
        let target = temp.path().join("target");
        fs::write(&target, "keep").unwrap();
        symlink(&target, &config.path).unwrap();
        assert!(Database::open(config.clone()).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep");
        fs::remove_file(&config.path).unwrap();
        fs::write(&config.path, "").unwrap();
        fs::set_permissions(&config.path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Database::open(config.clone()).is_err());
        fs::set_permissions(&config.path, fs::Permissions::from_mode(0o600)).unwrap();
        let _database = Database::open(config.clone()).unwrap();
        let files = crate::files::FileService::open(
            temp.path(),
            &temp.path().join("audit.jsonl"),
            &protected_paths(&config.path),
        )
        .unwrap();
        for path in protected_paths(&config.path) {
            let name = path.file_name().unwrap().to_str().unwrap();
            assert_eq!(
                files.download(name).unwrap_err().status,
                axum::http::StatusCode::BAD_REQUEST
            );
            assert_eq!(
                files.remove(name).unwrap_err().status,
                axum::http::StatusCode::BAD_REQUEST
            );
        }
        assert!(Database::open(config).is_err());
    }

    #[test]
    fn rejects_unbounded_or_invalid_queries() {
        let now = 500 * DAY_MS;
        for query in [
            HistoryQuery {
                from: now,
                to: now,
                limit: 1000,
            },
            HistoryQuery {
                from: now,
                to: now + 60_001,
                limit: 1000,
            },
            HistoryQuery {
                from: now - 366 * DAY_MS,
                to: now,
                limit: 1000,
            },
            HistoryQuery {
                from: now - 1000,
                to: now,
                limit: 0,
            },
            HistoryQuery {
                from: now - 1000,
                to: now,
                limit: 2001,
            },
        ] {
            assert!(query.validate(now).is_err());
        }
    }

    struct MigrationChild(std::process::Child);

    impl Drop for MigrationChild {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn create_v1_fixture(path: &Path, bucket: u64) -> String {
        let connection = Connection::open(path).expect("create child migration fixture");
        connection
            .execute_batch(
                "PRAGMA page_size=4096;
                PRAGMA auto_vacuum=INCREMENTAL;
                CREATE TABLE system_history (
                    resolution_ms INTEGER NOT NULL,
                    bucket_unix_ms INTEGER NOT NULL,
                    data TEXT NOT NULL CHECK(length(data)<=16384),
                    PRIMARY KEY(resolution_ms, bucket_unix_ms)
                ) WITHOUT ROWID;",
            )
            .expect("create child v1 schema");
        connection
            .pragma_update(None, "application_id", APPLICATION_ID)
            .expect("set child fixture application id");
        connection
            .pragma_update(None, "user_version", 1)
            .expect("set child fixture v1 version");
        let data = serde_json::to_string(&HistoryPoint::sample(&system(bucket, Some(43.0))))
            .expect("serialize v1 fixture point");
        connection
            .execute(
                "INSERT INTO system_history VALUES (?1, ?2, ?3)",
                params![INTERVAL_MS as i64, bucket as i64, data],
            )
            .expect("seed child v1 row");
        drop(connection);
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .expect("restrict child v1 fixture permissions");
        data
    }

    #[test]
    fn v1_migration_restores_final_page_limit_on_writer_connection() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("history.sqlite");
        let bucket = unix_ms().saturating_sub(30_000) / INTERVAL_MS * INTERVAL_MS;
        create_v1_fixture(&path, bucket);

        let database = Database::open(HistoryConfig {
            path,
            retention_days: 30,
        })
        .unwrap();
        let page_count: i64 = database
            .connection
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        let max_page_count: i64 = database
            .connection
            .query_row("PRAGMA max_page_count", [], |row| row.get(0))
            .unwrap();
        assert!(page_count <= FINAL_PAGE_LIMIT);
        assert_eq!(max_page_count, FINAL_PAGE_LIMIT);
    }

    #[tokio::test]
    async fn interrupted_migration_process_rolls_back_then_application_upgrades() {
        const CHILD_DATABASE_ENV: &str = "BOT_VM_OPS_TEST_MIGRATION_DATABASE";
        const TEST_NAME: &str =
            "history::tests::interrupted_migration_process_rolls_back_then_application_upgrades";

        if let Some(path) = std::env::var_os(CHILD_DATABASE_ENV) {
            // The test-only hook pauses Database::open after table replacement
            // and before user_version/COMMIT. The parent terminates this process.
            let _ = Database::open(HistoryConfig {
                path: PathBuf::from(path),
                retention_days: 30,
            });
            panic!("migration child returned without reaching the test pause");
        }

        tokio::time::timeout(Duration::from_secs(30), async {
            let temp = tempfile::tempdir().expect("temporary database directory");
            let path = temp.path().join("history.sqlite");
            let ready = temp.path().join("migration-paused");
            let bucket = unix_ms().saturating_sub(30_000) / INTERVAL_MS * INTERVAL_MS;
            let original_data = create_v1_fixture(&path, bucket);

            let mut child = MigrationChild(
                std::process::Command::new(std::env::current_exe().expect("test binary path"))
                    .arg("--exact")
                    .arg(TEST_NAME)
                    .arg("--nocapture")
                    .arg("--test-threads=1")
                    .env(CHILD_DATABASE_ENV, &path)
                    .env(MIGRATION_TEST_PAUSE_ENV, &ready)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("spawn test process for real Rust migration"),
            );
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if ready.exists() {
                        break;
                    }
                    if let Some(status) = child.0.try_wait().expect("poll migration child") {
                        panic!("migration child exited before pause: {status}");
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect("Rust migration did not reach its uncommitted pause in 10 seconds");
            let paused_limit: i64 = fs::read_to_string(&ready)
                .expect("read test-only migration pause marker")
                .parse()
                .expect("parse temporary page limit");
            assert_eq!(paused_limit, MIGRATION_PAGE_LIMIT);

            child
                .0
                .kill()
                .expect("interrupt real Rust migration process");
            child.0.wait().expect("reap interrupted Rust migration");

            let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("open recovered v1 database read-only");
            let application: i64 = connection
                .query_row("PRAGMA application_id", [], |row| row.get(0))
                .expect("read recovered application id");
            let version: i64 = connection
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .expect("read recovered user version");
            let schema: String = connection
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type='table' AND name='system_history'",
                    [],
                    |row| row.get(0),
                )
                .expect("read recovered original table");
            let scratch_tables: i64 = connection
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE name='system_history_v2'",
                    [],
                    |row| row.get(0),
                )
                .expect("check recovered migration table");
            let data: String = connection
                .query_row(
                    "SELECT data FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms=?2",
                    params![INTERVAL_MS as i64, bucket as i64],
                    |row| row.get(0),
                )
                .expect("read recovered original row");
            assert_eq!(application, APPLICATION_ID);
            assert_eq!(version, 1);
            assert!(!schema.contains("json_valid"));
            assert_eq!(scratch_tables, 0);
            assert_eq!(data, original_data);
            drop(connection);

            let handle = tokio::time::timeout(
                Duration::from_secs(5),
                HistoryHandle::start(HistoryConfig {
                    path: path.clone(),
                    retention_days: 30,
                }),
            )
            .await
            .expect("post-interruption Rust migration exceeded 5 seconds")
            .expect("recovered v1 database should migrate");
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                handle.service.query(HistoryQuery {
                    from: bucket,
                    to: bucket + INTERVAL_MS,
                    limit: 10,
                }),
            )
            .await
            .expect("post-recovery query exceeded 5 seconds")
            .expect("recovered v1 row should remain queryable");
            assert_eq!(result.points.len(), 1);
            assert_eq!(result.points[0].cpu_percent.average, Some(43.0));
            handle.stop().await.expect("stop upgraded history worker");

            let database = Database::open(HistoryConfig {
                path: path.clone(),
                retention_days: 30,
            })
            .expect("reopen upgraded v2 directly");
            let max_page_count: i64 = database
                .connection
                .query_row("PRAGMA max_page_count", [], |row| row.get(0))
                .expect("read restored permanent page limit");
            assert_eq!(max_page_count, FINAL_PAGE_LIMIT);

            let (application, version): (i64, i64) = {
                let connection =
                    Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                        .expect("open upgraded database read-only");
                (
                    connection
                        .query_row("PRAGMA application_id", [], |row| row.get(0))
                        .expect("read upgraded application id"),
                    connection
                        .query_row("PRAGMA user_version", [], |row| row.get(0))
                        .expect("read upgraded user version"),
                )
            };
            assert_eq!((application, version), (APPLICATION_ID, SCHEMA_VERSION));
        })
        .await
        .expect("interrupted Rust migration recovery exceeded 30 seconds");
    }
}
