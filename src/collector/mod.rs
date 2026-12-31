use crate::{
    bot::{BotRegistry, process as bot_process},
    config::CollectorConfig,
    model::{DiskMetrics, NetworkMetrics, ProcessMetrics, Snapshot, SystemMetrics, unix_ms},
};
use anyhow::{Context, Result};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, mpsc},
    thread,
    time::Instant,
};
use sysinfo::{
    DiskRefreshKind, Disks, MemoryRefreshKind, Networks, ProcessRefreshKind, ProcessesToUpdate,
    System, UpdateKind,
};
use tokio::sync::watch;

mod disk_io;

#[cfg(target_os = "linux")]
mod process_command;
#[cfg(target_os = "linux")]
mod process_env;
mod threads;

const DISK_CAPACITY_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);

/// One collector owns all sysinfo state. Subscribers only see immutable snapshots.
pub struct CollectorHandle {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

/// Optional collector dependencies. Absent history disables persistence; an
/// empty registry disables Bot sampling. `Default` matches the bare collector.
#[derive(Default)]
pub struct CollectorDeps {
    pub history: Option<crate::history::HistoryService>,
    pub registry: BotRegistry,
}

impl CollectorHandle {
    /// Start the single collector with the registered Bot snapshot. Bot
    /// resources are sampled on this collector thread and persisted through
    /// the existing bounded history worker.
    pub fn start(
        config: CollectorConfig,
        sender: watch::Sender<Option<Arc<Snapshot>>>,
        deps: CollectorDeps,
    ) -> Result<Self> {
        let CollectorDeps { history, registry } = deps;
        config.validate()?;
        let (stop, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("metrics-collector".into())
            .spawn(move || {
                let mut collector = Collector::new();
                loop {
                    let started = Instant::now();
                    let snapshot = Arc::new(collector.sample(&config));
                    if let Some(batch) =
                        collector.sample_registered_bots(&registry, Instant::now(), unix_ms())
                    {
                        collector.bot_samples = Arc::new(batch.samples.clone());
                        if let Some(history) = &history {
                            history.record_bot_batch(&batch);
                        }
                    }
                    if let Some(history) = &history {
                        history.record_snapshot(&snapshot);
                    }
                    sender.send_replace(Some(snapshot));
                    let wait = config
                        .sample_interval
                        .saturating_sub(started.elapsed())
                        .max(std::time::Duration::from_millis(50));
                    match receiver.recv_timeout(wait) {
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        _ => break,
                    }
                }
            })
            .context("cannot start metrics collector")?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }

    pub fn stop(mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("metrics collector panicked"))?;
        }
        Ok(())
    }
}

impl Drop for CollectorHandle {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

pub struct Collector {
    system: System,
    networks: Networks,
    disks: Disks,
    previous_sample: Option<Instant>,
    previous_networks: HashMap<String, (u64, u64)>,
    previous_disks: HashMap<String, (u64, u64)>,
    last_disk_sample: Option<Instant>,
    last_capacity_sample: Option<Instant>,
    disks_sampled_at: u64,
    disk_capacity_sampled_at_unix_ms: u64,
    disk_metrics: Arc<Vec<DiskMetrics>>,
    last_process_sample: Option<Instant>,
    processes_sampled_at: u64,
    process_baselines: HashMap<u32, (u64, u64)>,
    process_metrics: Arc<Vec<ProcessMetrics>>,
    processes_total: usize,
    bot_association_scanner: bot_process::BotProcessAssociationScanner,
    bot_resource_sampler: bot_process::BotResourceSampler,
    /// Configured environment keys whose values the collector extracts from
    /// `/proc/<pid>/environ` (Linux only). Empty when no Bot uses env matching.
    env_match_keys: Vec<String>,
    /// Latest extracted values keyed by process identity; only configured
    /// keys are present and nothing else from environ is retained.
    env_matches: bot_process::EnvVarMap,
    /// Latest Bot resource samples, carried into each Snapshot like the cached
    /// process/disk metrics. Refreshed at the Bot sampling cadence (4s), so a
    /// 2s system Snapshot may carry a slightly older Bot sample.
    bot_samples: Arc<Vec<bot_process::BotResourceSample>>,
    main_desktop: Option<bot_process::MainDesktopSample>,
    threads: threads::ThreadCollector,
    process_threads: Arc<HashMap<u32, crate::model::ProcessThreads>>,
}

impl Default for Collector {
    fn default() -> Self {
        Self::new()
    }
}

impl Collector {
    pub fn new() -> Self {
        // Reopening /proc stat files trades a little CPU for bounded FD use.
        sysinfo::set_open_files_limit(0);
        Self {
            system: System::new(),
            networks: Networks::new(),
            disks: Disks::new(),
            previous_sample: None,
            previous_networks: HashMap::new(),
            previous_disks: HashMap::new(),
            last_disk_sample: None,
            last_capacity_sample: None,
            disks_sampled_at: 0,
            disk_capacity_sampled_at_unix_ms: 0,
            disk_metrics: Arc::new(Vec::new()),
            last_process_sample: None,
            processes_sampled_at: 0,
            process_baselines: HashMap::new(),
            process_metrics: Arc::new(Vec::new()),
            processes_total: 0,
            bot_association_scanner: bot_process::BotProcessAssociationScanner::default(),
            bot_resource_sampler: bot_process::BotResourceSampler::default(),
            env_match_keys: Vec::new(),
            env_matches: HashMap::new(),
            bot_samples: Arc::new(Vec::new()),
            main_desktop: None,
            threads: threads::ThreadCollector::default(),
            process_threads: Arc::new(HashMap::new()),
        }
    }

    pub fn sample(&mut self, config: &CollectorConfig) -> Snapshot {
        let now = Instant::now();
        self.system.refresh_cpu_usage();
        self.system
            .refresh_memory_specifics(MemoryRefreshKind::everything());
        self.networks.refresh(true);
        let elapsed = self
            .previous_sample
            .map(|previous| now.duration_since(previous).as_secs_f64());
        let network_counters = self
            .networks
            .iter()
            .map(|(name, network)| {
                (
                    name.clone(),
                    (network.total_received(), network.total_transmitted()),
                )
            })
            .collect::<Vec<_>>();
        let network_rates =
            counter_rates_by_device(network_counters, &mut self.previous_networks, elapsed);
        let networks = self
            .networks
            .iter()
            .map(|(name, network)| {
                let (received_rate, transmitted_rate) =
                    network_rates.get(name).copied().unwrap_or((None, None));
                NetworkMetrics {
                    name: name.clone(),
                    received_bytes: network.total_received(),
                    transmitted_bytes: network.total_transmitted(),
                    received_bytes_per_second: received_rate,
                    transmitted_bytes_per_second: transmitted_rate,
                }
            })
            .collect();
        let disk_sample_due = self
            .last_disk_sample
            .is_none_or(|last| now.duration_since(last) >= config.disk_interval);
        let capacity_sample_due = self
            .last_capacity_sample
            .is_none_or(|last| now.duration_since(last) >= DISK_CAPACITY_INTERVAL);
        if disk_sample_due || capacity_sample_due {
            self.sample_disks(now, capacity_sample_due);
        }
        if self
            .last_process_sample
            .is_none_or(|last| now.duration_since(last) >= config.process_interval)
        {
            self.sample_processes(config, Instant::now());
        }
        let load = System::load_average();
        let memory_available = self.system.total_memory() > 0;
        let system = SystemMetrics {
            sampled_at_unix_ms: unix_ms(),
            platform: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            scope: "visible_os".into(),
            uptime_seconds: System::uptime(),
            cpu_count: self.system.cpus().len(),
            cpu_percent: self
                .previous_sample
                .filter(|_| !self.system.cpus().is_empty())
                .and_then(|_| finite_cpu(self.system.global_cpu_usage())),
            memory_total_bytes: memory_available.then(|| self.system.total_memory()),
            memory_used_bytes: memory_available.then(|| self.system.used_memory()),
            memory_available_bytes: memory_available.then(|| self.system.available_memory()),
            swap_total_bytes: memory_available.then(|| self.system.total_swap()),
            swap_used_bytes: memory_available.then(|| self.system.used_swap()),
            load_average: [load.one, load.five, load.fifteen],
            disks_sampled_at_unix_ms: self.disks_sampled_at,
            disks: self.disk_metrics.clone(),
            networks,
        };
        self.previous_sample = Some(now);
        Snapshot {
            collected_at: Instant::now(),
            system,
            processes_sampled_at_unix_ms: self.processes_sampled_at,
            processes_total: self.processes_total,
            processes: self.process_metrics.clone(),
            process_threads: self.process_threads.clone(),
            bot_samples: self.bot_samples.clone(),
            main_desktop: self.main_desktop.clone(),
        }
    }

    /// Return Bot associations from the collector's latest process sample.
    /// Results are refreshed at most once per 10 seconds and include the source
    /// sample timestamp so callers can identify cached data.
    pub fn bot_process_associations(
        &mut self,
        registry: &crate::bot::BotRegistry,
    ) -> Option<Arc<Vec<bot_process::BotProcessAssociation>>> {
        self.bot_process_associations_at(registry, Instant::now())
    }

    /// Read only the configured environment keys for each visible process.
    /// Linux reads a bounded `/proc/<pid>/environ` snapshot; other platforms
    /// report no data, which keeps env-matched Bots `unmatched` rather than
    /// guessing from process names.
    fn refresh_env_matches(&mut self, registry: &BotRegistry, now: Instant) {
        self.env_match_keys =
            bot_process::BotProcessAssociationScanner::required_env_keys(registry);
        if self.env_match_keys.is_empty() {
            self.env_matches.clear();
            return;
        }
        #[cfg(target_os = "linux")]
        {
            let _ = now;
            self.env_matches = process_env::extract_env_matches(&self.system, &self.env_match_keys);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = now;
            self.env_matches.clear();
        }
    }

    fn bot_process_associations_at(
        &mut self,
        registry: &BotRegistry,
        now: Instant,
    ) -> Option<Arc<Vec<bot_process::BotProcessAssociation>>> {
        if self.processes_sampled_at == 0 {
            return None;
        }
        self.refresh_env_matches(registry, now);
        let display_was_observed = self.env_match_keys.iter().any(|key| key == "DISPLAY");
        self.main_desktop = bot_process::summarize_main_desktop(
            &self.process_metrics,
            &self.env_matches,
            self.processes_sampled_at,
            display_was_observed,
        );
        Some(self.bot_association_scanner.scan(
            registry,
            &self.process_metrics,
            self.processes_total,
            self.processes_sampled_at,
            now,
            &self.env_matches,
        ))
    }

    /// Sample only the cgroups belonging to the latest Bot-associated process
    /// roots. The process list itself is reused from the existing snapshot;
    /// only those bounded PIDs are refreshed to revalidate PID/start-time
    /// identity before and after reading cgroup files.
    pub fn sample_registered_bots(
        &mut self,
        registry: &BotRegistry,
        now: Instant,
        sampled_at_unix_ms: u64,
    ) -> Option<bot_process::BotResourceBatch> {
        self.sample_registered_bots_inner(registry, now, sampled_at_unix_ms, None)
    }

    /// Procfs-root seam used by isolated tests. Production callers should use
    /// `sample_registered_bots`, which always reads the host `/proc` view.
    pub fn sample_registered_bots_from_proc_root(
        &mut self,
        registry: &BotRegistry,
        now: Instant,
        sampled_at_unix_ms: u64,
        proc_root: &std::path::Path,
    ) -> Option<bot_process::BotResourceBatch> {
        self.sample_registered_bots_inner(registry, now, sampled_at_unix_ms, Some(proc_root))
    }

    fn sample_registered_bots_inner(
        &mut self,
        registry: &BotRegistry,
        now: Instant,
        sampled_at_unix_ms: u64,
        proc_root: Option<&std::path::Path>,
    ) -> Option<bot_process::BotResourceBatch> {
        if !self.bot_resource_sampler.is_due(now) || self.processes_sampled_at == 0 {
            return None;
        }
        let associations = self.bot_process_associations_at(registry, now)?;
        let system = &mut self.system;
        let verify = |identities: &[bot_process::ProcessIdentity]| {
            refresh_process_identities(system, identities)
        };
        if let Some(proc_root) = proc_root {
            self.bot_resource_sampler.sample_from_proc_root(
                &associations,
                now,
                sampled_at_unix_ms,
                proc_root,
                verify,
            )
        } else {
            self.bot_resource_sampler.sample_current_proc(
                &associations,
                now,
                sampled_at_unix_ms,
                verify,
            )
        }
    }

    fn sample_disks(&mut self, now: Instant, refresh_capacity: bool) {
        let refresh_kind = if refresh_capacity {
            DiskRefreshKind::everything()
        } else {
            DiskRefreshKind::nothing().with_io_usage()
        };
        self.disks.refresh_specifics(true, refresh_kind);
        let io_counters = disk_io::read_counters();
        let elapsed = self
            .last_disk_sample
            .map(|previous| now.duration_since(previous).as_secs_f64());
        let counters_by_disk = self
            .disks
            .iter()
            .map(|disk| {
                let name = disk.name().to_string_lossy().into_owned();
                let mount_point = disk.mount_point().to_string_lossy().into_owned();
                let key = format!("{name}\0{mount_point}");
                let usage = io_counters.as_ref().and_then(|counters| {
                    disk_io::device_name(&name).and_then(|device| counters.get(&device).copied())
                });
                (key, usage)
            })
            .collect::<HashMap<_, _>>();
        let disk_rates = counter_rates_by_device(
            counters_by_disk
                .iter()
                .filter_map(|(key, counters)| counters.map(|value| (key.clone(), value))),
            &mut self.previous_disks,
            elapsed,
        );
        let metrics =
            self.disks
                .iter()
                .map(|disk| {
                    let name = disk.name().to_string_lossy().into_owned();
                    let mount_point = disk.mount_point().to_string_lossy().into_owned();
                    let key = format!("{name}\0{mount_point}");
                    let cached = self.disk_metrics.iter().find(|previous| {
                        previous.name == name && previous.mount_point == mount_point
                    });
                    let usage = counters_by_disk.get(&key).copied().flatten();
                    let (read_rate, written_rate) =
                        disk_rates.get(&key).copied().unwrap_or((None, None));
                    DiskMetrics {
                        name,
                        mount_point,
                        total_bytes: if refresh_capacity {
                            (disk.total_space() > 0).then(|| disk.total_space())
                        } else {
                            cached.and_then(|previous| previous.total_bytes)
                        },
                        available_bytes: if refresh_capacity {
                            (disk.total_space() > 0).then(|| disk.available_space())
                        } else {
                            cached.and_then(|previous| previous.available_bytes)
                        },
                        total_read_bytes: usage.map(|value| value.0),
                        total_written_bytes: usage.map(|value| value.1),
                        read_bytes_per_second: read_rate,
                        written_bytes_per_second: written_rate,
                    }
                })
                .collect::<Vec<_>>();
        self.disk_metrics = Arc::new(metrics);
        self.last_disk_sample = Some(now);
        self.disks_sampled_at = unix_ms();
        if refresh_capacity {
            self.last_capacity_sample = Some(now);
            self.disk_capacity_sampled_at_unix_ms = unix_ms();
        }
    }

    fn sample_processes(&mut self, config: &CollectorConfig, now: Instant) {
        let elapsed = self
            .last_process_sample
            .map(|last| now.duration_since(last).as_secs_f64());
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .without_tasks()
                .with_cpu()
                .with_memory()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cwd(UpdateKind::OnlyIfNotSet)
                .with_user(UpdateKind::OnlyIfNotSet),
        );
        let mut metrics = self
            .system
            .processes()
            .iter()
            .map(|(pid, process)| {
                let pid = pid.as_u32();
                let start = process.start_time();
                ProcessMetrics {
                    pid,
                    parent_pid: process.parent().map(|pid| pid.as_u32()),
                    start_time_unix_seconds: start,
                    name: process.name().to_string_lossy().into_owned(),
                    command_hint: None,
                    exe_path: process
                        .exe()
                        .filter(|path| !path.as_os_str().is_empty())
                        .map(|path| path.to_string_lossy().into_owned()),
                    cwd: process
                        .cwd()
                        .filter(|path| !path.as_os_str().is_empty())
                        .map(|path| path.to_string_lossy().into_owned()),
                    status: process.status().to_string(),
                    cpu_percent: process_cpu(
                        start,
                        process.accumulated_cpu_time(),
                        self.process_baselines.get(&pid).copied(),
                        elapsed,
                    ),
                    rss_bytes: process.memory(),
                    virtual_memory_bytes: process.virtual_memory(),
                    user_id: process.user_id().map(|user| user.to_string()),
                }
            })
            .collect::<Vec<_>>();
        self.process_baselines = self
            .system
            .processes()
            .iter()
            .map(|(pid, process)| {
                (
                    pid.as_u32(),
                    (process.start_time(), process.accumulated_cpu_time()),
                )
            })
            .collect();
        self.processes_total =
            rank_and_truncate_processes(&mut metrics, config.max_cached_processes);
        self.add_command_hints(&mut metrics);
        self.process_threads = Arc::new(self.threads.sample(&metrics, now));
        self.process_metrics = Arc::new(metrics);
        self.last_process_sample = Some(now);
        self.processes_sampled_at = unix_ms();
    }

    #[cfg(target_os = "linux")]
    fn add_command_hints(&mut self, metrics: &mut [ProcessMetrics]) {
        let candidates = metrics
            .iter()
            .filter(|process| process_command::supports_executable(&process.name))
            .map(|process| {
                (
                    sysinfo::Pid::from_u32(process.pid),
                    process.start_time_unix_seconds,
                )
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            return;
        }

        let pids = candidates.iter().map(|(pid, _)| *pid).collect::<Vec<_>>();
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing(),
        );

        let hints = candidates
            .iter()
            .filter_map(|(pid, start_time)| {
                let process = self.system.process(*pid)?;
                (process.exists() && process.start_time() == *start_time)
                    .then(|| process_command::command_hint(pid.as_u32()))
                    .flatten()
                    .map(|hint| (pid.as_u32(), hint))
            })
            .collect::<HashMap<_, _>>();

        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing(),
        );
        for metric in metrics {
            if !process_command::supports_executable(&metric.name) {
                continue;
            }
            let pid = sysinfo::Pid::from_u32(metric.pid);
            let still_same_process = self.system.process(pid).is_some_and(|process| {
                process.exists() && process.start_time() == metric.start_time_unix_seconds
            });
            if still_same_process {
                metric.command_hint = hints.get(&metric.pid).cloned();
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn add_command_hints(&mut self, _metrics: &mut [ProcessMetrics]) {}
}

fn refresh_process_identities(
    system: &mut System,
    identities: &[bot_process::ProcessIdentity],
) -> HashSet<bot_process::ProcessIdentity> {
    let mut pids = identities
        .iter()
        .map(|identity| sysinfo::Pid::from_u32(identity.pid))
        .collect::<Vec<_>>();
    pids.sort_unstable();
    pids.dedup();
    if !pids.is_empty() {
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing(),
        );
    }
    identities
        .iter()
        .filter(|identity| {
            system
                .process(sysinfo::Pid::from_u32(identity.pid))
                .is_some_and(|process| {
                    process.exists() && process.start_time() == identity.start_time_unix_seconds
                })
        })
        .copied()
        .collect()
}

fn rank_and_truncate_processes(metrics: &mut Vec<ProcessMetrics>, limit: usize) -> usize {
    metrics.sort_unstable_by(|left, right| {
        right
            .rss_bytes
            .cmp(&left.rss_bytes)
            .then(left.pid.cmp(&right.pid))
    });
    let total = metrics.len();
    metrics.truncate(limit);
    total
}

fn finite_cpu(value: f32) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

/// Process CPU uses its own wall-clock interval, never the faster system CPU baseline.
fn process_cpu(
    start: u64,
    cpu_ms: u64,
    previous: Option<(u64, u64)>,
    elapsed: Option<f64>,
) -> Option<f32> {
    let (previous_start, previous_cpu) = previous?;
    if start == 0 || start != previous_start {
        return None;
    }
    // CPU-milliseconds / wall seconds / 10 gives percent of one logical core.
    finite_cpu((counter_rate(cpu_ms, Some(previous_cpu), elapsed)? / 10.0) as f32)
}

/// Counter reset/removal and the first sample are unavailable, not zero traffic.
fn counter_rate(current: u64, previous: Option<u64>, elapsed: Option<f64>) -> Option<f64> {
    let elapsed = elapsed?;
    if !elapsed.is_finite() || elapsed <= 0.0 {
        return None;
    }
    Some(current.checked_sub(previous?)? as f64 / elapsed)
}

fn counter_rates_by_device(
    current: impl IntoIterator<Item = (String, (u64, u64))>,
    previous: &mut HashMap<String, (u64, u64)>,
    elapsed: Option<f64>,
) -> HashMap<String, (Option<f64>, Option<f64>)> {
    let mut next = HashMap::new();
    let mut rates = HashMap::new();
    for (id, (received, transmitted)) in current {
        let baseline = previous.get(&id);
        rates.insert(
            id.clone(),
            (
                counter_rate(received, baseline.map(|value| value.0), elapsed),
                counter_rate(transmitted, baseline.map(|value| value.1), elapsed),
            ),
        );
        next.insert(id, (received, transmitted));
    }
    *previous = next;
    rates
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_cache_keeps_highest_rss_rows_and_reports_pre_truncation_total() {
        let process = |pid, rss_bytes| ProcessMetrics {
            pid,
            parent_pid: None,
            start_time_unix_seconds: 100 + u64::from(pid),
            name: format!("process-{pid}"),
            command_hint: None,
            exe_path: None,
            cwd: None,
            status: "sleeping".into(),
            cpu_percent: None,
            rss_bytes,
            virtual_memory_bytes: rss_bytes,
            user_id: None,
        };
        let mut metrics = vec![
            process(5, 50),
            process(2, 100),
            process(4, 100),
            process(1, 10),
        ];

        let total = rank_and_truncate_processes(&mut metrics, 2);

        assert_eq!(total, 4);
        assert_eq!(metrics.len(), 2);
        assert_eq!(metrics[0].pid, 2);
        assert_eq!(metrics[1].pid, 4);
    }

    #[test]
    fn counter_rates_preserve_reset_and_warmup_semantics() {
        assert_eq!(counter_rate(300, Some(100), Some(2.0)), Some(100.0));
        assert_eq!(counter_rate(100, Some(100), Some(2.0)), Some(0.0));
        assert_eq!(counter_rate(5, Some(100), Some(2.0)), None);
        assert_eq!(counter_rate(100, None, Some(2.0)), None);
        assert_eq!(counter_rate(100, Some(10), Some(0.0)), None);
    }

    #[test]
    fn removed_device_loses_its_baseline_before_reappearing() {
        let mut previous = HashMap::new();
        let first =
            counter_rates_by_device([("eth0".to_owned(), (100, 200))], &mut previous, Some(2.0));
        assert_eq!(first.get("eth0"), Some(&(None, None)));

        let second =
            counter_rates_by_device([("eth0".to_owned(), (300, 600))], &mut previous, Some(2.0));
        assert_eq!(second.get("eth0"), Some(&(Some(100.0), Some(200.0))));

        let removed = counter_rates_by_device([], &mut previous, Some(2.0));
        assert!(removed.is_empty());
        assert!(previous.is_empty());

        let reappeared =
            counter_rates_by_device([("eth0".to_owned(), (500, 900))], &mut previous, Some(2.0));
        assert_eq!(reappeared.get("eth0"), Some(&(None, None)));

        let reset =
            counter_rates_by_device([("eth0".to_owned(), (5, 10))], &mut previous, Some(2.0));
        assert_eq!(reset.get("eth0"), Some(&(None, None)));
    }

    #[test]
    fn process_cpu_uses_its_ten_second_window_and_supports_multiple_cores() {
        assert_eq!(
            process_cpu(100, 11000, Some((100, 1000)), Some(10.0)),
            Some(100.0)
        );
        assert_eq!(
            process_cpu(100, 21000, Some((100, 1000)), Some(10.0)),
            Some(200.0)
        );
        assert_eq!(
            process_cpu(100, 3500, Some((100, 1000)), Some(10.0)),
            Some(25.0)
        );
    }

    #[test]
    fn process_reuse_counter_reset_and_unknown_start_discard_cpu_baseline() {
        assert_eq!(process_cpu(101, 11000, Some((100, 1000)), Some(10.0)), None);
        assert_eq!(process_cpu(100, 50, Some((100, 1000)), Some(10.0)), None);
        assert_eq!(process_cpu(0, 1000, Some((0, 0)), Some(10.0)), None);
        assert_eq!(process_cpu(100, 1000, None, Some(10.0)), None);
    }

    #[cfg(unix)]
    #[test]
    fn differing_system_and_process_intervals_match_os_accounting() {
        use std::sync::atomic::{AtomicBool, Ordering};
        fn cpu_seconds() -> f64 {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            assert_eq!(
                unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
                0
            );
            let usage = unsafe { usage.assume_init() };
            usage.ru_utime.tv_sec as f64
                + usage.ru_stime.tv_sec as f64
                + (usage.ru_utime.tv_usec + usage.ru_stime.tv_usec) as f64 / 1_000_000.0
        }
        let mut collector = Collector::new();
        let config = CollectorConfig {
            sample_interval: std::time::Duration::from_millis(250),
            process_interval: std::time::Duration::from_secs(1),
            ..CollectorConfig::default()
        };
        collector.sample(&config);
        let started = Instant::now();
        let before = cpu_seconds();
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let worker = thread::spawn(move || {
            let mut value = 1u64;
            while !worker_stop.load(Ordering::Relaxed) {
                value = value.wrapping_mul(1664525).wrapping_add(1013904223);
                std::hint::black_box(value);
            }
        });
        let mut snapshot = None;
        for _ in 0..4 {
            thread::sleep(config.sample_interval);
            snapshot = Some(collector.sample(&config));
        }
        stop.store(true, Ordering::Relaxed);
        worker.join().unwrap();
        let measured = (cpu_seconds() - before) / started.elapsed().as_secs_f64() * 100.0;
        let snapshot = snapshot.unwrap();
        let reported = snapshot
            .processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .unwrap()
            .cpu_percent
            .unwrap();
        assert!(
            (f64::from(reported) - measured).abs() < 25.0,
            "reported={reported}, OS accounting={measured}"
        );
    }

    #[test]
    fn live_sampling_keeps_process_identity_and_removes_secrets() {
        let mut collector = Collector::new();
        let config = CollectorConfig {
            process_interval: sysinfo::MINIMUM_CPU_UPDATE_INTERVAL,
            sample_interval: sysinfo::MINIMUM_CPU_UPDATE_INTERVAL,
            ..CollectorConfig::default()
        };
        let first = collector.sample(&config);
        assert_eq!(first.system.cpu_percent, None);
        assert!(
            first
                .processes
                .iter()
                .all(|process| process.cpu_percent.is_none())
        );
        thread::sleep(config.sample_interval);
        let second = collector.sample(&config);
        assert!(second.system.cpu_percent.is_some());
        let own = second
            .processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .unwrap();
        assert!(own.cpu_percent.is_some());
        assert!(own.rss_bytes > 0);
        let json = serde_json::to_value(own).unwrap();
        assert!(json.get("cmd").is_none());
        assert!(json.get("environ").is_none());
    }
}
