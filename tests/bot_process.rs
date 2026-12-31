use bot_vm_ops::{
    bot::process::{
        AssociationStatus, BotProcessAssociationScanner, ConflictReason, MAX_ASSOCIATION_PROCESSES,
        MIN_ASSOCIATION_INTERVAL, ProcessIdentity, UnavailableReason, associate_bots,
    },
    bot::{
        AdapterCapabilities, BotDefinition, BotId, BotMatchConditions, BotRegistry,
        CapabilityStatus,
    },
    model::ProcessMetrics,
};
#[cfg(target_os = "linux")]
use bot_vm_ops::{collector::Collector, config::CollectorConfig};
#[cfg(target_os = "linux")]
use std::process::{Child, Command};
use std::time::{Duration, Instant};

fn bot(id: &str, process_name: Option<&str>) -> BotDefinition {
    BotDefinition {
        id: BotId::new(id).unwrap(),
        name: format!("Bot {id}"),
        adapter_kind: "generic".into(),
        working_dir: "".into(),
        log_root: None,
        match_conditions: BotMatchConditions {
            process_name: process_name.map(str::to_owned),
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

fn no_env() -> bot_vm_ops::bot::process::EnvVarMap {
    std::collections::HashMap::new()
}

fn env_bot(id: &str, key: &str, value: &str) -> BotDefinition {
    let mut definition = bot(id, None);
    definition
        .match_conditions
        .env
        .insert(key.to_owned(), value.to_owned());
    definition
}

fn env_map(entries: &[(u32, u64, &str, &str)]) -> bot_vm_ops::bot::process::EnvVarMap {
    entries
        .iter()
        .map(|(pid, start, key, value)| {
            (
                ProcessIdentity {
                    pid: *pid,
                    start_time_unix_seconds: *start,
                },
                std::collections::HashMap::from([((*key).to_owned(), (*value).to_owned())]),
            )
        })
        .collect()
}

fn process(pid: u32, parent_pid: Option<u32>, start: u64, name: &str, rss: u64) -> ProcessMetrics {
    serde_json::from_value(serde_json::json!({
        "pid": pid,
        "parent_pid": parent_pid,
        "start_time_unix_seconds": start,
        "name": name,
        "command_hint": null,
        "status": "running",
        "cpu_percent": null,
        "rss_bytes": rss,
        "virtual_memory_bytes": rss * 2,
        "user_id": null
    }))
    .expect("process fixture matches ProcessMetrics schema")
}

#[test]
fn env_process_set_sums_rss_and_cpu_without_a_single_root() {
    let registry = BotRegistry::new(vec![env_bot("agent-12", "DISPLAY", ":12")]).unwrap();
    // The agent's processes share no ancestor: Xvfb, x11vnc, node and a shell
    // all carry DISPLAY=:12. An unrelated desktop (:7) must not be counted.
    let processes = vec![
        process(100, None, 1, "Xvfb", 1000),
        process(101, Some(100), 2, "x11vnc", 500),
        process(200, None, 3, "node", 3000),
        process(300, None, 4, "bash", 200),
        process(400, None, 5, "Xvfb", 9000), // DISPLAY=:7, other desktop
    ];
    let env = env_map(&[
        (100, 1, "DISPLAY", ":12"),
        (101, 2, "DISPLAY", ":12"),
        (200, 3, "DISPLAY", ":12"),
        (300, 4, "DISPLAY", ":12"),
        (400, 5, "DISPLAY", ":7"),
    ]);
    let results = associate_bots(&registry, &processes, processes.len(), 10, &env);
    associated(&results[0]);
    assert_eq!(results[0].root, None, "a process set has no single root");
    assert_eq!(results[0].processes.len(), 4);
    assert_eq!(results[0].tree_rss_bytes, Some(4700));
    assert_eq!(
        results[0].rss_accounting,
        Some(bot_vm_ops::bot::process::RssAccounting::ProcessSetSum {
            shared_memory_may_be_counted_multiple_times: true,
        })
    );
    assert!(results[0].match_evidence.iter().any(|evidence| matches!(
        evidence,
        bot_vm_ops::bot::process::MatchEvidence::EnvironmentVariable(_)
    )));
    // CPU is None because the fixture processes carry no cpu samples.
    assert_eq!(results[0].process_cpu_percent, None);
}

#[test]
fn env_match_requires_exact_value_and_fails_closed_on_conflicts() {
    let two_agents = BotRegistry::new(vec![
        env_bot("agent-a", "DISPLAY", ":12"),
        env_bot("agent-b", "DISPLAY", ":12"),
    ])
    .unwrap();
    let processes = vec![process(100, None, 1, "node", 100)];
    let env = env_map(&[(100, 1, "DISPLAY", ":12")]);
    // One PID claimed by two Bots is a conflict, never a silent split.
    let results = associate_bots(&two_agents, &processes, 1, 10, &env);
    assert!(results.iter().all(|entry| entry.status
        == AssociationStatus::Conflict {
            reason: ConflictReason::MultipleBotsForProcess,
        }));
    assert!(results.iter().all(|entry| entry.processes.is_empty()));

    // An env Bot and a name-tree Bot claiming the same process also conflict.
    let mixed = BotRegistry::new(vec![
        env_bot("agent-a", "DISPLAY", ":12"),
        bot("named", Some("node")),
    ])
    .unwrap();
    let results = associate_bots(&mixed, &processes, 1, 10, &env);
    assert!(
        results
            .iter()
            .all(|entry| matches!(entry.status, AssociationStatus::Conflict { .. }))
    );

    // Different DISPLAY values do not match; missing environ data is simply
    // "unmatched", not an error.
    let registry = BotRegistry::new(vec![env_bot("agent-a", "DISPLAY", ":12")]).unwrap();
    let other = env_map(&[(100, 1, "DISPLAY", ":13")]);
    let results = associate_bots(&registry, &processes, 1, 10, &other);
    assert_eq!(results[0].status, AssociationStatus::Unmatched);
    let results = associate_bots(&registry, &processes, 1, 10, &no_env());
    assert_eq!(results[0].status, AssociationStatus::Unmatched);

    // Exact match only: ":120" must not match ":12" and vice versa.
    let near = env_map(&[(100, 1, "DISPLAY", ":120")]);
    let results = associate_bots(&registry, &processes, 1, 10, &near);
    assert_eq!(results[0].status, AssociationStatus::Unmatched);
}

#[test]
fn env_cpu_sum_requires_every_member_sample() {
    let registry = BotRegistry::new(vec![env_bot("agent-12", "DISPLAY", ":12")]).unwrap();
    let mut processes = vec![
        process(100, None, 1, "node", 100),
        process(101, None, 2, "chrome", 200),
    ];
    let env = env_map(&[(100, 1, "DISPLAY", ":12"), (101, 2, "DISPLAY", ":12")]);
    processes[0].cpu_percent = Some(50.0);
    processes[1].cpu_percent = Some(25.0);
    let results = associate_bots(&registry, &processes, processes.len(), 10, &env);
    assert_eq!(results[0].process_cpu_percent, Some(75.0));

    // One member missing a CPU sample (warmup) makes the sum unavailable
    // rather than a misleading partial total.
    processes[1].cpu_percent = None;
    let results = associate_bots(&registry, &processes, processes.len(), 10, &env);
    assert_eq!(results[0].process_cpu_percent, None);
    assert_eq!(results[0].tree_rss_bytes, Some(300));
}

#[test]
fn scanner_reports_required_env_keys_sorted_and_deduplicated() {
    let registry = BotRegistry::new(vec![
        env_bot("agent-12", "DISPLAY", ":12"),
        env_bot("agent-13", "DISPLAY", ":13"),
    ])
    .unwrap();
    assert_eq!(
        BotProcessAssociationScanner::required_env_keys(&registry),
        vec!["DISPLAY".to_owned()]
    );
    let name_only = BotRegistry::new(vec![bot("named", Some("worker"))]).unwrap();
    assert!(BotProcessAssociationScanner::required_env_keys(&name_only).is_empty());
}

fn associated(result: &bot_vm_ops::bot::process::BotProcessAssociation) {
    assert_eq!(result.status, AssociationStatus::Associated);
}

#[test]
fn stable_bot_id_tracks_restarts_pid_reuse_and_current_children_only() {
    let before_restart = BotRegistry::new(vec![bot("stable-bot", Some("worker"))]).unwrap();
    let persisted = before_restart.to_json().unwrap();
    let after_restart = BotRegistry::from_json(&persisted).unwrap();

    let first_tree = vec![
        process(500, None, 100, "worker", 100),
        process(501, Some(500), 110, "helper", 200),
    ];
    let first = associate_bots(&after_restart, &first_tree, first_tree.len(), 10, &no_env());
    associated(&first[0]);
    assert_eq!(first[0].bot_id, BotId::new("stable-bot").unwrap());
    assert_eq!(
        first[0].root,
        Some(ProcessIdentity {
            pid: 500,
            start_time_unix_seconds: 100
        })
    );
    assert_eq!(first[0].processes.len(), 2);
    assert_eq!(first[0].tree_rss_bytes, Some(300));
    assert_eq!(
        first[0].rss_accounting,
        Some(bot_vm_ops::bot::process::RssAccounting::ProcessTreeSum {
            shared_memory_may_be_counted_multiple_times: true,
        }),
    );

    // PID 500 is reused after restart. Its new start time distinguishes it from
    // the prior Bot process; the old child is absent and cannot leak into the tree.
    let restarted_tree = vec![
        process(500, None, 200, "worker", 150),
        process(502, Some(500), 210, "new-helper", 250),
    ];
    let restarted = associate_bots(
        &after_restart,
        &restarted_tree,
        restarted_tree.len(),
        20,
        &no_env(),
    );
    associated(&restarted[0]);
    assert_eq!(restarted[0].bot_id, first[0].bot_id);
    assert_eq!(
        restarted[0].root,
        Some(ProcessIdentity {
            pid: 500,
            start_time_unix_seconds: 200
        })
    );
    assert_eq!(
        restarted[0]
            .processes
            .iter()
            .map(|entry| entry.identity)
            .collect::<Vec<_>>(),
        vec![
            ProcessIdentity {
                pid: 500,
                start_time_unix_seconds: 200
            },
            ProcessIdentity {
                pid: 502,
                start_time_unix_seconds: 210
            },
        ],
    );
    assert_eq!(restarted[0].tree_rss_bytes, Some(400));
}

#[test]
fn ambiguous_names_overlapping_ownership_and_unsupported_predicates_fail_closed() {
    let one_bot = BotRegistry::new(vec![bot("one", Some("worker"))]).unwrap();
    let duplicate_names = vec![
        process(10, None, 1, "worker", 100),
        process(11, None, 2, "worker", 100),
    ];
    assert_eq!(
        associate_bots(&one_bot, &duplicate_names, 2, 1, &no_env())[0].status,
        AssociationStatus::Conflict {
            reason: ConflictReason::MultipleMatchingProcesses
        },
    );

    let two_bots =
        BotRegistry::new(vec![bot("one", Some("worker")), bot("two", Some("worker"))]).unwrap();
    let one_process = [process(10, None, 1, "worker", 100)];
    let shared = associate_bots(&two_bots, &one_process, 1, 2, &no_env());
    assert!(shared.iter().all(|entry| entry.status
        == AssociationStatus::Conflict {
            reason: ConflictReason::MultipleBotsForProcess,
        }));
    assert!(shared.iter().all(|entry| entry.processes.is_empty()));

    let nested_bots = BotRegistry::new(vec![
        bot("parent", Some("worker")),
        bot("nested", Some("helper")),
    ])
    .unwrap();
    let nested_tree = [
        process(20, None, 1, "worker", 100),
        process(21, Some(20), 2, "helper", 50),
    ];
    let overlapping = associate_bots(&nested_bots, &nested_tree, 2, 3, &no_env());
    assert!(overlapping.iter().all(|entry| entry.status
        == AssociationStatus::Conflict {
            reason: ConflictReason::OverlappingProcessTrees,
        }));

    let mut unit_bot = bot("unit-bot", Some("worker"));
    unit_bot.match_conditions.systemd_unit = Some("worker.service".into());
    let unit_registry = BotRegistry::new(vec![unit_bot]).unwrap();
    assert_eq!(
        associate_bots(&unit_registry, &one_process, 1, 3, &no_env())[0].status,
        AssociationStatus::Unavailable {
            reason: UnavailableReason::UnsupportedMatchCondition
        },
    );
}

#[test]
fn association_count_and_scan_frequency_are_bounded() {
    let registry = BotRegistry::new(vec![bot("bounded", Some("worker"))]).unwrap();
    let too_many = (0..=MAX_ASSOCIATION_PROCESSES)
        .map(|index| process(index as u32 + 1, None, 1, "other", 1))
        .collect::<Vec<_>>();
    assert_eq!(
        associate_bots(&registry, &too_many, too_many.len(), 1, &no_env())[0].status,
        AssociationStatus::Unavailable {
            reason: UnavailableReason::ProcessLimitExceeded
        },
    );
    let cached_process = [process(1, None, 1, "worker", 1)];
    assert_eq!(
        associate_bots(&registry, &cached_process, 2, 1, &no_env())[0].status,
        AssociationStatus::Unavailable {
            reason: UnavailableReason::ProcessCacheTruncated
        },
    );

    let first_tree = [process(70, None, 700, "worker", 1)];
    let restarted_tree = [process(70, None, 701, "worker", 2)];
    let start = Instant::now();
    let mut scanner = BotProcessAssociationScanner::default();
    let first = scanner.scan(&registry, &first_tree, 1, 100, start, &no_env());
    let throttled = scanner.scan(
        &registry,
        &restarted_tree,
        1,
        200,
        start + MIN_ASSOCIATION_INTERVAL - Duration::from_millis(1),
        &no_env(),
    );
    assert_eq!(throttled[0].sampled_at_unix_ms, 100);
    assert_eq!(throttled[0].root, first[0].root);

    let refreshed = scanner.scan(
        &registry,
        &restarted_tree,
        1,
        200,
        start + MIN_ASSOCIATION_INTERVAL,
        &no_env(),
    );
    assert_eq!(refreshed[0].sampled_at_unix_ms, 200);
    assert_eq!(
        refreshed[0].root,
        Some(ProcessIdentity {
            pid: 70,
            start_time_unix_seconds: 701
        })
    );

    let changed_registry = BotRegistry::new(vec![bot("other", Some("worker"))]).unwrap();
    let limited = scanner.scan(
        &changed_registry,
        &restarted_tree,
        1,
        300,
        start + MIN_ASSOCIATION_INTERVAL + Duration::from_secs(1),
        &no_env(),
    );
    assert_eq!(
        limited[0].status,
        AssociationStatus::Unavailable {
            reason: UnavailableReason::RegistryChangedBeforeRescan
        },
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

// This exercises real process tree discovery against the host /proc.
// Other Unix hosts can report duplicate exact names for the test binary;
// the association contract correctly fails those as ambiguous.
#[cfg(target_os = "linux")]
#[test]
fn temporary_real_child_is_associated_under_its_process_parent() {
    let child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let child_pid = child.id();
    let _child = ChildGuard(child);

    let mut collector = Collector::new();
    let snapshot = collector.sample(&CollectorConfig {
        max_cached_processes: MAX_ASSOCIATION_PROCESSES,
        ..CollectorConfig::default()
    });
    let own = snapshot
        .processes
        .iter()
        .find(|entry| entry.pid == std::process::id())
        .unwrap();
    let child_process = snapshot
        .processes
        .iter()
        .find(|entry| entry.pid == child_pid)
        .unwrap();
    assert_eq!(child_process.parent_pid, Some(std::process::id()));

    let registry = BotRegistry::new(vec![bot("test-parent", Some(&own.name))]).unwrap();
    let associations = collector.bot_process_associations(&registry).unwrap();
    associated(&associations[0]);
    assert!(
        associations[0]
            .processes
            .iter()
            .any(|entry| entry.identity.pid == std::process::id())
    );
    assert!(
        associations[0]
            .processes
            .iter()
            .any(|entry| entry.identity.pid == child_pid)
    );
}
