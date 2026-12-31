use bot_vm_ops::{
    bot::process::{
        AssociationStatus, BotAssociationEventKind, BotProcessAssociation, BotResourceBatch,
        BotResourceSample, BotResourceSampler, ProcessIdentity, associate_bots,
    },
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    },
    history::{
        BOT_HISTORY_INTERVAL_MS, BOT_HISTORY_MAX_SAMPLES_PER_BOT, BotHistoryQuery, HistoryConfig,
        HistoryHandle,
    },
    model::{
        CgroupResourceMetrics, CgroupResourceScope, CgroupResourceUsage, CgroupUnavailableReason,
        ProcessMetrics, unix_ms,
    },
};
#[cfg(target_os = "linux")]
use bot_vm_ops::{collector::Collector, config::CollectorConfig};
use rusqlite::Connection;
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use std::{
    process::{Child, Command},
    sync::Arc,
};

fn bot(id: &str, process_name: &str) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).unwrap(),
        name: format!("Bot {id}"),
        adapter_kind: "generic".into(),
        working_dir: String::new(),
        log_root: None,
        match_conditions: BotMatchConditions {
            process_name: Some(process_name.into()),
            systemd_unit: None,
            cgroup: None,
            env: Default::default(),
        },
        capabilities: AdapterCapabilities {
            process_discovery: CapabilityStatus::Supported,
            resource_usage: CapabilityStatus::Supported,
            logs: CapabilityStatus::Unsupported {
                reason: "not configured".into(),
            },
            diagnostics: CapabilityStatus::Unsupported {
                reason: "not configured".into(),
            },
        },
    }
}

fn process(pid: u32, start: u64, name: &str) -> ProcessMetrics {
    serde_json::from_value(serde_json::json!({
        "pid": pid,
        "parent_pid": null,
        "start_time_unix_seconds": start,
        "name": name,
        "command_hint": null,
        "status": "running",
        "cpu_percent": null,
        "rss_bytes": 1024,
        "virtual_memory_bytes": 2048,
        "user_id": null
    }))
    .expect("process fixture matches ProcessMetrics schema")
}

fn association(
    registry: &BotRegistry,
    process: ProcessMetrics,
    sampled_at: u64,
) -> BotProcessAssociation {
    associate_bots(
        registry,
        &[process],
        1,
        sampled_at,
        &std::collections::HashMap::new(),
    )
    .into_iter()
    .next()
    .expect("one configured Bot produces one association")
}

struct ProcFixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    mount: PathBuf,
}

impl ProcFixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("temporary proc and cgroup fixture");
        let base = fs::canonicalize(temp.path()).expect("canonical fixture root");
        let root = base.join("proc");
        let mount = base.join("cgroup");
        fs::create_dir_all(root.join("self")).unwrap();
        fs::create_dir_all(&mount).unwrap();
        fs::write(
            root.join("self/cgroup"),
            "0::/system.slice/manager.service\n",
        )
        .unwrap();
        fs::write(
            root.join("self/mountinfo"),
            format!("1 0 0:1 / {} rw - cgroup2 cgroup rw\n", mount.display()),
        )
        .unwrap();
        let fixture = Self {
            _temp: temp,
            base,
            root,
            mount,
        };
        fixture.write_group("/system.slice/manager.service", 10_000, 17, "max");
        fixture
    }

    fn set_process(&self, pid: u32, path: &str, cpu_usec: u64, memory: u64) {
        let proc_entry = self.root.join(pid.to_string());
        fs::create_dir_all(&proc_entry).unwrap();
        fs::write(proc_entry.join("cgroup"), format!("0::{path}\n")).unwrap();
        self.write_process_mountinfo(pid, "/");
        self.write_group_at(
            &self.process_cgroup_mount(pid),
            path,
            cpu_usec,
            memory,
            "1048576",
        );
    }

    fn process_cgroup_mount(&self, pid: u32) -> PathBuf {
        self.base.join(format!("process-root-{pid}/sys/fs/cgroup"))
    }

    fn write_process_mountinfo(&self, pid: u32, root: &str) {
        let proc_entry = self.root.join(pid.to_string());
        let process_root = self.base.join(format!("process-root-{pid}"));
        fs::create_dir_all(self.process_cgroup_mount(pid)).unwrap();
        let root_link = proc_entry.join("root");
        let _ = fs::remove_file(&root_link);
        std::os::unix::fs::symlink(&process_root, &root_link).unwrap();
        fs::write(
            proc_entry.join("mountinfo"),
            format!("1 0 0:1 {root} /sys/fs/cgroup rw - cgroup2 cgroup rw\n"),
        )
        .unwrap();
    }

    fn write_group(&self, path: &str, cpu_usec: u64, memory: u64, max: &str) {
        self.write_group_at(&self.mount, path, cpu_usec, memory, max);
    }

    fn write_group_at(
        &self,
        mount: &std::path::Path,
        path: &str,
        cpu_usec: u64,
        memory: u64,
        max: &str,
    ) {
        let relative = path.strip_prefix('/').unwrap_or(path);
        let group = mount.join(relative);
        fs::create_dir_all(&group).unwrap();
        fs::write(group.join("cpu.stat"), format!("usage_usec {cpu_usec}\n")).unwrap();
        fs::write(group.join("memory.current"), format!("{memory}\n")).unwrap();
        fs::write(group.join("memory.max"), format!("{max}\n")).unwrap();
    }
}

fn available_metrics(usage: CgroupResourceUsage) -> CgroupResourceMetrics {
    match usage {
        CgroupResourceUsage::Available { metrics } => metrics,
        CgroupResourceUsage::Unavailable { reason } => {
            panic!("expected cgroup metrics to be available, got {reason:?}")
        }
    }
}

fn assert_no_rss(sample: &BotResourceSample) {
    let json = serde_json::to_value(sample).unwrap();
    for field in [
        "tree_rss_bytes",
        "rss_accounting",
        "tree_rss_sampled_at_unix_ms",
    ] {
        assert_eq!(json.get(field), Some(&serde_json::Value::Null), "{field}");
    }
}

#[test]
fn rss_provenance_uses_the_association_snapshot_time_and_accounting() {
    let fixture = ProcFixture::new();
    fixture.set_process(420, "/bot.slice/worker.service", 100_000, 4096);
    let registry = BotRegistry::new(vec![bot("stable-bot", "worker")]).unwrap();
    let association = association(&registry, process(420, 100, "worker"), 1000);
    let mut sampler = BotResourceSampler::default();
    let batch = sampler
        .sample_from_proc_root(
            &[association],
            Instant::now(),
            100_000,
            &fixture.root,
            |identities| identities.iter().copied().collect(),
        )
        .unwrap();
    let json = serde_json::to_value(&batch.samples[0]).unwrap();
    assert_eq!(json["bot_id"], "stable-bot");
    assert_eq!(json["generation"]["pid"], 420);
    assert_eq!(json["generation"]["start_time_unix_seconds"], 100);
    assert_eq!(json["tree_rss_bytes"], 1024);
    assert_eq!(
        json.get("rss_accounting"),
        Some(&serde_json::json!({
            "process_tree_sum": { "shared_memory_may_be_counted_multiple_times": true }
        }))
    );
    assert_eq!(json["tree_rss_sampled_at_unix_ms"], 1000);
    assert_eq!(json["sampled_at_unix_ms"], 100_000);
    assert_eq!(json["cgroup"]["metrics"]["sampled_at_unix_ms"], 100_000);
}

#[test]
fn rss_is_cleared_when_identity_verification_fails_before_or_after_sampling() {
    let fixture = ProcFixture::new();
    fixture.set_process(420, "/bot.slice/worker.service", 100_000, 4096);
    let registry = BotRegistry::new(vec![bot("stable-bot", "worker")]).unwrap();
    let association = association(&registry, process(420, 100, "worker"), 1000);
    for failed_call in [2, 1] {
        let mut sampler = BotResourceSampler::default();
        let mut calls = 0;
        let batch = sampler
            .sample_from_proc_root(
                std::slice::from_ref(&association),
                Instant::now(),
                100_000,
                &fixture.root,
                |identities| {
                    calls += 1;
                    if calls == failed_call {
                        HashSet::new()
                    } else {
                        identities.iter().copied().collect()
                    }
                },
            )
            .unwrap();
        assert_eq!(batch.samples[0].generation, None);
        assert_eq!(
            batch.samples[0].association,
            AssociationStatus::Unavailable {
                reason: bot_vm_ops::bot::process::UnavailableReason::ProcessIdentityUnavailable,
            }
        );
        // Check the existing RSS value first to expose the post-read identity bug.
        assert_eq!(batch.samples[0].tree_rss_bytes, None, "call {failed_call}");
        assert_no_rss(&batch.samples[0]);
    }
}

#[test]
fn lost_or_unavailable_associations_clear_stale_rss_metadata() {
    use bot_vm_ops::bot::process::{ConflictReason, UnavailableReason};
    let fixture = ProcFixture::new();
    let registry = BotRegistry::new(vec![bot("stable-bot", "worker")]).unwrap();
    let associated = association(&registry, process(420, 100, "worker"), 1000);
    for status in [
        AssociationStatus::Unmatched,
        AssociationStatus::Conflict {
            reason: ConflictReason::MultipleMatchingProcesses,
        },
        AssociationStatus::Unavailable {
            reason: UnavailableReason::ProcessCacheTruncated,
        },
        AssociationStatus::Associated,
    ] {
        let mut sampler = BotResourceSampler::default();
        let start = Instant::now();
        let first = sampler
            .sample_from_proc_root(
                std::slice::from_ref(&associated),
                start,
                100_000,
                &fixture.root,
                |identities| identities.iter().copied().collect(),
            )
            .unwrap();
        assert_eq!(first.samples[0].tree_rss_bytes, Some(1024));
        let mut stale = associated.clone();
        stale.status = status;
        // Even a missing root with a stale Associated status must fail closed.
        stale.root = None;
        let next = sampler
            .sample_from_proc_root(
                &[stale],
                start + Duration::from_secs(4),
                104_000,
                &fixture.root,
                |identities| identities.iter().copied().collect(),
            )
            .unwrap();
        assert_eq!(next.samples[0].generation, None);
        assert_no_rss(&next.samples[0]);
    }

    let mut no_rss = associated;
    no_rss.tree_rss_bytes = None;
    let batch = BotResourceSampler::default()
        .sample_from_proc_root(
            &[no_rss],
            Instant::now(),
            100_000,
            &fixture.root,
            |identities| identities.iter().copied().collect(),
        )
        .unwrap();
    assert_eq!(batch.samples[0].association, AssociationStatus::Associated);
    assert_no_rss(&batch.samples[0]);
}

#[tokio::test]
async fn legacy_bot_history_json_is_read_without_inventing_rss_provenance() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("legacy.sqlite");
    let config = HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    };
    let handle = HistoryHandle::start(config.clone()).await.unwrap();
    handle.stop().await.unwrap();
    let connection = Connection::open(&path).unwrap();
    let at = unix_ms().saturating_sub(120_000);
    for (index, rss) in [Some(1024), None].into_iter().enumerate() {
        let sampled_at = at + index as u64 * BOT_HISTORY_INTERVAL_MS;
        let mut old = serde_json::json!({
            "bot_id": "legacy-bot",
            "sampled_at_unix_ms": sampled_at,
            "generation": { "pid": 420, "start_time_unix_seconds": 100 },
            "association": { "status": "associated" },
            "cgroup": { "status": "unavailable", "reason": "missing_data" }
        });
        if let Some(rss) = rss {
            old["tree_rss_bytes"] = rss.into();
        }
        connection.execute(
            "INSERT INTO bot_resource_history (bot_id, bucket_unix_ms, sampled_at_unix_ms, data) VALUES (?1, ?2, ?3, ?4)",
            rusqlite::params![
                "legacy-bot",
                i64::try_from(sampled_at / BOT_HISTORY_INTERVAL_MS * BOT_HISTORY_INTERVAL_MS).unwrap(),
                i64::try_from(sampled_at).unwrap(),
                old.to_string(),
            ],
        ).unwrap();
    }
    drop(connection);
    let reopened = HistoryHandle::start(config).await.unwrap();
    let restored = reopened
        .service
        .query_bots(BotHistoryQuery {
            bot_id: BotId::new("legacy-bot").unwrap(),
            from: at - 1,
            to: at + 60_000,
            limit: 10,
        })
        .await
        .unwrap();
    assert_eq!(restored.records.len(), 2);
    assert_eq!(restored.records[0].sample.tree_rss_bytes, Some(1024));
    for record in &restored.records {
        let json = serde_json::to_value(&record.sample).unwrap();
        assert_eq!(json.get("rss_accounting"), Some(&serde_json::Value::Null));
        assert_eq!(
            json.get("tree_rss_sampled_at_unix_ms"),
            Some(&serde_json::Value::Null)
        );
    }
    assert_no_rss(&restored.records[1].sample);
    reopened.stop().await.unwrap();
}

#[test]
fn process_sampling_reads_its_cgroup_instead_of_the_collectors_self_membership() {
    let fixture = ProcFixture::new();
    fixture.set_process(4812, "/bot.slice/worker.service", 100_000, 987_654);
    let mut sampler = bot_vm_ops::model::cgroup::CgroupV2Sampler::default();
    let sampled_at = Instant::now();

    let metrics = available_metrics(sampler.sample_process_from_proc_root(
        &fixture.root,
        4812,
        "fixture-bot",
        sampled_at,
        12_345,
    ));

    assert_eq!(metrics.sampled_at_unix_ms, 12_345);
    assert_eq!(metrics.memory_current_bytes, 987_654);
    assert_eq!(
        metrics.scope,
        CgroupResourceScope::Current {
            path: "/bot.slice/worker.service".into(),
        }
    );
    assert_eq!(
        metrics.cpu_percent, None,
        "the first cgroup read establishes a baseline"
    );
}

#[test]
fn process_sampling_resolves_mountinfo_from_the_target_process_namespace() {
    let fixture = ProcFixture::new();
    let target_mount = fixture.process_cgroup_mount(4814);
    fixture.write_group_at(
        &target_mount,
        "/bot.slice/worker.service",
        100_000,
        765_432,
        "1048576",
    );
    let proc_entry = fixture.root.join("4814");
    fs::create_dir_all(&proc_entry).unwrap();
    fs::write(proc_entry.join("cgroup"), "0::/bot.slice/worker.service\n").unwrap();
    fixture.write_process_mountinfo(4814, "/");
    let mut sampler = bot_vm_ops::model::cgroup::CgroupV2Sampler::default();

    let metrics = available_metrics(sampler.sample_process_from_proc_root(
        &fixture.root,
        4814,
        "namespace-bot",
        Instant::now(),
        12_346,
    ));

    assert_eq!(metrics.memory_current_bytes, 765_432);
    assert_eq!(
        metrics.scope,
        CgroupResourceScope::Current {
            path: "/bot.slice/worker.service".into(),
        }
    );
}

#[cfg(unix)]
#[test]
fn process_mountpoint_symlink_components_are_not_followed() {
    let fixture = ProcFixture::new();
    fixture.set_process(4815, "/bot.slice/worker.service", 100_000, 987_654);
    let process_root = fixture.base.join("process-root-4815");
    let outside_root = fixture.base.join("outside-process-root");
    let outside_mount = outside_root.join("sys/fs/cgroup");
    fixture.write_group_at(
        &outside_mount,
        "/bot.slice/worker.service",
        200_000,
        765_432,
        "1048576",
    );
    fs::remove_dir_all(process_root.join("sys")).unwrap();
    std::os::unix::fs::symlink(outside_root.join("sys"), process_root.join("sys")).unwrap();
    let mut sampler = bot_vm_ops::model::cgroup::CgroupV2Sampler::default();

    assert_eq!(
        sampler.sample_process_from_proc_root(
            &fixture.root,
            4815,
            "symlinked-mount-bot",
            Instant::now(),
            12_347,
        ),
        CgroupResourceUsage::Unavailable {
            reason: CgroupUnavailableReason::UnsafePath,
        }
    );
}

#[test]
fn diagnostic_current_baseline_does_not_alias_a_bot_id_named_current() {
    let fixture = ProcFixture::new();
    fixture.set_process(4813, "/bot.slice/worker.service", 20_000, 4096);
    let mut sampler = bot_vm_ops::model::cgroup::CgroupV2Sampler::default();
    let start = Instant::now();

    let diagnostic = sampler.sample_from_proc_root(&fixture.root, start, 10_000);
    let bot_sample =
        sampler.sample_process_from_proc_root(&fixture.root, 4813, "current", start, 10_000);
    assert_eq!(available_metrics(diagnostic).cpu_percent, None);
    assert_eq!(available_metrics(bot_sample).cpu_percent, None);

    fixture.write_group("/system.slice/manager.service", 410_000, 17, "max");
    fixture.set_process(4813, "/bot.slice/worker.service", 220_000, 8192);
    let diagnostic =
        sampler.sample_from_proc_root(&fixture.root, start + Duration::from_secs(4), 14_000);
    let bot_sample = sampler.sample_process_from_proc_root(
        &fixture.root,
        4813,
        "current",
        start + Duration::from_secs(4),
        14_000,
    );
    assert_eq!(available_metrics(diagnostic).cpu_percent, Some(10.0));
    assert_eq!(available_metrics(bot_sample).cpu_percent, Some(5.0));
}

#[test]
fn one_bot_sampler_obeys_four_second_cadence_and_separates_restart_generations() {
    let fixture = ProcFixture::new();
    fixture.set_process(420, "/bot.slice/worker.service", 100_000, 4096);
    let registry = BotRegistry::new(vec![bot("stable-bot", "worker")]).unwrap();
    let initial_association = association(&registry, process(420, 100, "worker"), 1000);
    let start = Instant::now();
    let mut sampler = BotResourceSampler::default();
    let verify_calls = std::cell::Cell::new(0);
    let invalidate = std::cell::Cell::new(false);
    let mut verify = |identities: &[ProcessIdentity]| {
        verify_calls.set(verify_calls.get() + 1);
        if invalidate.get() {
            HashSet::new()
        } else {
            identities.iter().copied().collect::<HashSet<_>>()
        }
    };

    let first = sampler
        .sample_from_proc_root(
            std::slice::from_ref(&initial_association),
            start,
            100_000,
            &fixture.root,
            &mut verify,
        )
        .unwrap();
    assert_eq!(first.samples[0].bot_id, BotId::new("stable-bot").unwrap());
    assert_eq!(
        first.samples[0].generation.unwrap().start_time_unix_seconds,
        100
    );
    assert_eq!(first.events[0].kind, BotAssociationEventKind::Registered);
    assert!(
        sampler
            .sample_from_proc_root(
                std::slice::from_ref(&initial_association),
                start + Duration::from_secs(3),
                103_000,
                &fixture.root,
                &mut verify,
            )
            .is_none()
    );
    assert_eq!(
        verify_calls.get(),
        2,
        "the throttled call must not revalidate or sample"
    );

    fixture.set_process(420, "/bot.slice/worker.service", 300_000, 8192);
    let second = sampler
        .sample_from_proc_root(
            &[initial_association],
            start + Duration::from_secs(4),
            104_000,
            &fixture.root,
            &mut verify,
        )
        .unwrap();
    let second_metrics = available_metrics(second.samples[0].cgroup.clone());
    assert_eq!(second_metrics.cpu_percent, Some(5.0));
    assert_eq!(
        second.samples[0]
            .generation
            .unwrap()
            .start_time_unix_seconds,
        100
    );
    assert!(second.events.is_empty());

    // The association scanner can briefly retain the old PID generation after
    // it exits. Preserve the last known generation across that unavailable
    // sample so the next discovered process is still recorded as a restart.
    invalidate.set(true);
    let unavailable = sampler
        .sample_from_proc_root(
            &[association(&registry, process(420, 100, "worker"), 108_000)],
            start + Duration::from_secs(8),
            108_000,
            &fixture.root,
            &mut verify,
        )
        .unwrap();
    assert_eq!(unavailable.samples[0].generation, None);
    assert_eq!(
        unavailable.events[0].kind,
        BotAssociationEventKind::AssociationLost
    );
    invalidate.set(false);

    // PID 420 is reused by a new process generation with a reset cgroup CPU
    // counter. The stable Bot ID remains the same and no CPU delta crosses it.
    fixture.set_process(420, "/bot.slice/worker.service", 50, 16_384);
    let restarted_association = association(&registry, process(420, 200, "worker"), 40_000);
    let restarted = sampler
        .sample_from_proc_root(
            &[restarted_association],
            start + Duration::from_secs(12),
            112_000,
            &fixture.root,
            &mut verify,
        )
        .unwrap();
    let restarted_metrics = available_metrics(restarted.samples[0].cgroup.clone());
    assert_eq!(
        restarted.samples[0].bot_id,
        BotId::new("stable-bot").unwrap()
    );
    assert_eq!(
        restarted.samples[0]
            .generation
            .unwrap()
            .start_time_unix_seconds,
        200
    );
    assert_eq!(restarted_metrics.cpu_percent, None);
    assert_eq!(restarted.events.len(), 1);
    assert_eq!(
        restarted.events[0].kind,
        BotAssociationEventKind::ProcessRestarted
    );
    assert_eq!(
        restarted.events[0]
            .previous_generation
            .unwrap()
            .start_time_unix_seconds,
        100
    );
    assert_eq!(
        restarted.events[0]
            .generation
            .unwrap()
            .start_time_unix_seconds,
        200
    );
}

#[cfg(target_os = "linux")]
struct ChildGuard(Child);

#[cfg(target_os = "linux")]
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// This exercises real process discovery against a Linux proc/cgroup fixture.
// Other Unix hosts can report duplicate exact names for the copied fixture
// executable; the association contract correctly fails those as ambiguous.
#[cfg(target_os = "linux")]
#[test]
fn collector_targets_a_temporary_bot_process_without_refreshing_the_full_process_list() {
    let temp = tempfile::tempdir().unwrap();
    let executable = temp.path().join("bot-b04-worker");
    fs::copy("/bin/sleep", &executable).expect("copy a temporary process fixture");
    let child = Command::new(&executable)
        .arg("60")
        .spawn()
        .expect("start temporary Bot process");
    let pid = child.id();
    let _child = ChildGuard(child);

    let config = CollectorConfig {
        process_interval: Duration::from_secs(600),
        max_cached_processes: 16_384,
        ..CollectorConfig::default()
    };
    let mut collector = Collector::new();
    let before = collector.sample(&config);
    let process = before
        .processes
        .iter()
        .find(|process| process.pid == pid)
        .expect("temporary process is present in the collector snapshot");
    let registry = BotRegistry::new(vec![bot("temp-bot", &process.name)]).unwrap();
    let fixture = ProcFixture::new();
    fixture.set_process(pid, "/bot.slice/temp-worker.service", 250_000, 2_000_000);
    let sampled_at = unix_ms().saturating_sub(60_000);

    let batch = collector
        .sample_registered_bots_from_proc_root(&registry, Instant::now(), sampled_at, &fixture.root)
        .expect("registered Bot is sampled");

    assert_eq!(batch.samples.len(), 1);
    assert_eq!(
        batch.samples[0].association,
        AssociationStatus::Associated,
        "the Linux fixture process must have a unique exact-name association"
    );
    assert_eq!(batch.samples[0].generation.unwrap().pid, pid);
    assert_eq!(
        available_metrics(batch.samples[0].cgroup.clone()).memory_current_bytes,
        2_000_000
    );
    assert!(Arc::ptr_eq(
        &before.processes,
        &collector.sample(&config).processes
    ));
}

#[tokio::test]
async fn temporary_history_service_persists_stable_bot_ids_generations_events_and_timestamps() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.sqlite");
    let handle = HistoryHandle::start(HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    })
    .await
    .unwrap();
    let fixture = ProcFixture::new();
    fixture.set_process(420, "/bot.slice/worker.service", 100_000, 4096);
    let registry = BotRegistry::new(vec![bot("stable-bot", "worker")]).unwrap();
    let start = Instant::now();
    let sampled_at = unix_ms().saturating_sub(120_000);
    let first_association =
        association(&registry, process(420, 100, "worker"), sampled_at - 10_000);
    let mut sampler = BotResourceSampler::default();
    let first = sampler
        .sample_from_proc_root(
            &[first_association],
            start,
            sampled_at,
            &fixture.root,
            |identities| identities.iter().copied().collect(),
        )
        .unwrap();
    handle.service.record_bot_batch(&first);
    let duplicate = BotResourceBatch {
        sampled_at_unix_ms: first.sampled_at_unix_ms,
        samples: first.samples.clone(),
        events: Vec::new(),
    };
    handle.service.record_bot_batch(&duplicate);

    fixture.set_process(420, "/bot.slice/worker.service", 50, 8192);
    let restarted_association =
        association(&registry, process(420, 200, "worker"), sampled_at + 30_000);
    let restarted = sampler
        .sample_from_proc_root(
            &[restarted_association],
            start + Duration::from_secs(30),
            sampled_at + 30_000,
            &fixture.root,
            |identities| identities.iter().copied().collect(),
        )
        .unwrap();
    handle.service.record_bot_batch(&restarted);

    let query = BotHistoryQuery {
        bot_id: BotId::new("stable-bot").unwrap(),
        from: sampled_at.saturating_sub(1),
        to: sampled_at + 60_000,
        limit: 100,
    };
    let result = handle.service.query_bots(query.clone()).await.unwrap();
    assert_eq!(result.bot_id, BotId::new("stable-bot").unwrap());
    assert_eq!(result.sample_interval_ms, BOT_HISTORY_INTERVAL_MS);
    assert_eq!(
        result.records.len(),
        2,
        "duplicate sample time is deduplicated"
    );
    assert_eq!(result.records[0].sampled_at_unix_ms, sampled_at);
    assert_eq!(result.records[1].sampled_at_unix_ms, sampled_at + 30_000);
    assert_eq!(
        result.records[0]
            .sample
            .generation
            .unwrap()
            .start_time_unix_seconds,
        100
    );
    assert_eq!(
        result.records[1]
            .sample
            .generation
            .unwrap()
            .start_time_unix_seconds,
        200
    );
    assert_eq!(result.events.len(), 2);
    assert_eq!(
        result.events[1].event.kind,
        BotAssociationEventKind::ProcessRestarted
    );
    handle.stop().await.unwrap();

    let reopened = HistoryHandle::start(HistoryConfig {
        path,
        retention_days: 30,
    })
    .await
    .unwrap();
    let restored = reopened.service.query_bots(query).await.unwrap();
    assert_eq!(restored.records.len(), 2);
    assert_eq!(restored.events.len(), 2);
    assert_eq!(restored.records[1].sampled_at_unix_ms, sampled_at + 30_000);
    assert_eq!(restored.records[0].sample, first.samples[0]);
    assert_eq!(restored.records[1].sample, restarted.samples[0]);
    assert_eq!(
        restored.records[0].sample.tree_rss_sampled_at_unix_ms,
        Some(sampled_at - 10_000)
    );
    reopened.stop().await.unwrap();
}

#[tokio::test]
async fn bot_and_history_caps_bound_the_maximum_registration_and_saved_rows() {
    let registered = (0..bot_vm_ops::bot::config::MAX_BOTS)
        .map(|index| bot(&format!("bot-{index}"), &format!("worker-{index}")))
        .collect::<Vec<_>>();
    let registry = BotRegistry::new(registered).unwrap();
    let processes = (0..bot_vm_ops::bot::config::MAX_BOTS)
        .map(|index| {
            process(
                index as u32 + 100,
                index as u64 + 1000,
                &format!("worker-{index}"),
            )
        })
        .collect::<Vec<_>>();
    let associations = associate_bots(
        &registry,
        &processes,
        processes.len(),
        10_000,
        &std::collections::HashMap::new(),
    );
    let fixture = ProcFixture::new();
    let mut sampler = BotResourceSampler::default();
    let batch = sampler
        .sample_from_proc_root(
            &associations,
            Instant::now(),
            10_000,
            &fixture.root,
            |identities| identities.iter().copied().collect(),
        )
        .unwrap();
    assert_eq!(batch.samples.len(), bot_vm_ops::bot::config::MAX_BOTS);
    assert_eq!(batch.events.len(), bot_vm_ops::bot::config::MAX_BOTS);
    assert!(serde_json::to_vec(&batch.samples).unwrap().len() < 64 * 1024);

    let too_many = (0..=bot_vm_ops::bot::config::MAX_BOTS)
        .map(|index| bot(&format!("over-{index}"), &format!("worker-{index}")))
        .collect::<Vec<_>>();
    assert!(BotRegistry::new(too_many).is_err());

    // Fill more than the per-Bot retained history cap in 33 bounded batches.
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("bounded.sqlite");
    let handle = HistoryHandle::start(HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    })
    .await
    .unwrap();
    let history_bot = BotId::new("bounded-bot").unwrap();
    let base = unix_ms().saturating_sub(2 * 86_400_000);
    let batch_size = bot_vm_ops::bot::config::MAX_BOTS;
    for batch_index in 0..33 {
        let samples = (0..batch_size)
            .map(|offset| {
                let serial = batch_index * batch_size + offset;
                let at = base + serial as u64 * BOT_HISTORY_INTERVAL_MS;
                BotResourceSample {
                    bot_id: history_bot.clone(),
                    sampled_at_unix_ms: at,
                    generation: Some(ProcessIdentity {
                        pid: 77,
                        start_time_unix_seconds: 10,
                    }),
                    association: AssociationStatus::Associated,
                    cgroup: CgroupResourceUsage::Unavailable {
                        reason: CgroupUnavailableReason::MissingData,
                    },
                    tree_rss_bytes: Some(1024),
                    rss_accounting: Some(bot_vm_ops::bot::process::RssAccounting::ProcessTreeSum {
                        shared_memory_may_be_counted_multiple_times: true,
                    }),
                    tree_rss_sampled_at_unix_ms: Some(at),
                    process_count: Some(1),
                    desktop: bot_vm_ops::bot::process::DesktopStack::default(),
                }
            })
            .collect();
        let sampled_at =
            base + ((batch_index + 1) * batch_size - 1) as u64 * BOT_HISTORY_INTERVAL_MS;
        handle.service.record_bot_batch(&BotResourceBatch {
            sampled_at_unix_ms: sampled_at,
            samples,
            events: Vec::new(),
        });
    }
    let query = BotHistoryQuery {
        bot_id: history_bot,
        from: base.saturating_sub(1),
        to: base + 33 * batch_size as u64 * BOT_HISTORY_INTERVAL_MS,
        limit: 2000,
    };
    let result = handle.service.query_bots(query).await.unwrap();
    assert_eq!(
        result.records.len(),
        2000,
        "history query limit is enforced"
    );
    assert!(result.truncated);
    assert_eq!(result.max_samples_per_bot, BOT_HISTORY_MAX_SAMPLES_PER_BOT);
    handle.stop().await.unwrap();

    let connection = Connection::open(path).unwrap();
    let rows: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM bot_resource_history WHERE bot_id='bounded-bot'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, BOT_HISTORY_MAX_SAMPLES_PER_BOT as i64);
}
