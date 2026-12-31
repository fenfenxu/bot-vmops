use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::Arc, time::SystemTime};

/// cgroup resource sampling is kept with the Bot implementation while its
/// public result types live in this model module.
#[path = "bot/cgroup.rs"]
pub mod cgroup;

pub const SCHEMA_VERSION: u32 = 1;

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |duration| {
            duration.as_millis().min(u128::from(u64::MAX)) as u64
        })
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response<T> {
    pub schema_version: u32,
    pub data: T,
}

impl<T> Response<T> {
    pub fn new(data: T) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            data,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorResponse {
    pub schema_version: u32,
    pub error: ErrorDetail,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
}

impl ErrorResponse {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            error: ErrorDetail {
                code: code.into(),
                message: message.into(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemMetrics {
    pub sampled_at_unix_ms: u64,
    pub platform: String,
    pub architecture: String,
    /// Metrics describe the visible OS, which may be a container namespace.
    pub scope: String,
    pub uptime_seconds: u64,
    pub cpu_count: usize,
    pub cpu_percent: Option<f32>,
    pub memory_total_bytes: Option<u64>,
    pub memory_used_bytes: Option<u64>,
    pub memory_available_bytes: Option<u64>,
    pub swap_total_bytes: Option<u64>,
    pub swap_used_bytes: Option<u64>,
    pub load_average: [f64; 3],
    pub disks_sampled_at_unix_ms: u64,
    pub disks: Arc<Vec<DiskMetrics>>,
    pub networks: Vec<NetworkMetrics>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskMetrics {
    pub name: String,
    pub mount_point: String,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub total_read_bytes: Option<u64>,
    pub total_written_bytes: Option<u64>,
    pub read_bytes_per_second: Option<f64>,
    pub written_bytes_per_second: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkMetrics {
    pub name: String,
    pub received_bytes: u64,
    pub transmitted_bytes: u64,
    pub received_bytes_per_second: Option<f64>,
    pub transmitted_bytes_per_second: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessMetrics {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub start_time_unix_seconds: u64,
    pub name: String,
    /// Optional basename of the interpreter entry point (script, jar, dll);
    /// never contains command arguments or paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_hint: Option<String>,
    /// Resolved executable path; `None` when unreadable or unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<String>,
    /// Process working directory; `None` when unreadable or unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    pub status: String,
    /// 100% means one fully occupied CPU core; values may exceed 100%.
    pub cpu_percent: Option<f32>,
    pub rss_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub user_id: Option<String>,
}

/// A process instance is identified by its PID and kernel start time. A PID
/// alone can be reused while history is still retained.
#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_time_unix_seconds: u64,
}

impl ProcessMetrics {
    pub fn identity(&self) -> ProcessIdentity {
        ProcessIdentity {
            pid: self.pid,
            start_time_unix_seconds: self.start_time_unix_seconds,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadMetrics {
    pub tid: u32,
    pub start_time_ticks: u64,
    pub name: String,
    pub status: String,
    pub cpu_percent: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ProcessThreads {
    Available {
        threads: Vec<ThreadMetrics>,
        cache_truncated: bool,
    },
    Unavailable,
    Unsupported,
}

/// Resource accounting reported by the current cgroup namespace.
///
/// `memory_current_bytes` is the memory controller's aggregate charge for the
/// cgroup (which can include file cache and kernel memory). It is not process
/// RSS and must not be added to or substituted for process-tree RSS.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CgroupResourceMetrics {
    pub sampled_at_unix_ms: u64,
    pub scope: CgroupResourceScope,
    /// Aggregate CPU time charged to all tasks in this cgroup.
    pub cpu_usage_usec_total: u64,
    /// CPU use as a percentage of one logical CPU; values can exceed 100%.
    pub cpu_percent: Option<f64>,
    /// Aggregate memory controller usage, not process RSS.
    pub memory_current_bytes: u64,
    /// `None` means the cgroup has no finite memory limit (`memory.max = max`).
    pub memory_limit_bytes: Option<u64>,
}

/// The reported cgroup path is relative to the caller's visible cgroup
/// namespace. It does not claim to identify the host's full hierarchy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "namespace", rename_all = "snake_case")]
pub enum CgroupResourceScope {
    Current { path: String },
}

/// Missing or inaccessible cgroup data is explicitly unavailable. Unsupported
/// cgroup versions retain their own reason instead of looking like zero usage.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CgroupResourceUsage {
    Available { metrics: CgroupResourceMetrics },
    Unavailable { reason: CgroupUnavailableReason },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CgroupUnavailableReason {
    UnsupportedVersion,
    MissingData,
    PermissionDenied,
    MalformedData,
    UnsafePath,
    LimitExceeded,
    IoError,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub collected_at: std::time::Instant,
    pub system: SystemMetrics,
    pub processes_sampled_at_unix_ms: u64,
    pub processes_total: usize,
    pub processes: Arc<Vec<ProcessMetrics>>,
    pub process_threads: Arc<HashMap<u32, ProcessThreads>>,
    /// Latest Bot resource samples at the Bot sampling cadence. Empty before
    /// the first Bot sample and when no Bots are registered.
    pub bot_samples: Arc<Vec<crate::bot::process::BotResourceSample>>,
    /// Shared DISPLAY=:1 desktop, when environment matching observed it.
    /// `None` means the collector did not read DISPLAY, not that the desktop is idle.
    pub main_desktop: Option<crate::bot::process::MainDesktopSample>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProcessList {
    pub sampled_at_unix_ms: u64,
    pub total_visible: usize,
    pub cached_count: usize,
    pub cache_truncated: bool,
    pub matched_count: usize,
    pub offset: usize,
    pub limit: usize,
    pub sort: String,
    pub processes: Vec<ProcessMetrics>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ProcessDetail {
    pub sampled_at_unix_ms: u64,
    pub process: ProcessMetrics,
    pub threads: ProcessThreads,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Health {
    pub status: String,
    pub version: String,
    pub sampled_at_unix_ms: Option<u64>,
    pub sample_age_ms: Option<u64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub instructions: String,
}
