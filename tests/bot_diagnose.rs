use bot_vm_ops::{
    bot::BotId,
    bot::diagnose::{
        BotDiagnosisResult, DiagnosisEvidence, DiagnosisMetric, FindingKind, MAX_DIAGNOSIS_EVENTS,
        MAX_DIAGNOSIS_FINDINGS, MAX_DIAGNOSIS_SAMPLES, MAX_RESTART_EVIDENCE, UnavailableReason,
        diagnose_bot_history,
    },
    bot::process::{
        AssociationStatus, BotAssociationEvent, BotAssociationEventKind, BotResourceSample,
        ProcessIdentity,
    },
    history::{
        BOT_HISTORY_INTERVAL_MS, BotAssociationHistoryRecord, BotHistoryRecord, BotHistoryResult,
    },
    model::{
        CgroupResourceMetrics, CgroupResourceScope, CgroupResourceUsage, CgroupUnavailableReason,
    },
};

const BOT_ID: &str = "fixture-bot";
const START: u64 = 1_000_000;
const MIB: u64 = 1024 * 1024;

fn bot_id() -> BotId {
    BotId::new(BOT_ID).unwrap()
}

fn identity(pid: u32, start_time_unix_seconds: u64) -> ProcessIdentity {
    ProcessIdentity {
        pid,
        start_time_unix_seconds,
    }
}

fn resource_sample(
    at_unix_ms: u64,
    generation: Option<ProcessIdentity>,
    memory_current_bytes: u64,
    memory_limit_bytes: Option<u64>,
    cpu_percent: Option<f64>,
) -> BotResourceSample {
    BotResourceSample {
        bot_id: bot_id(),
        sampled_at_unix_ms: at_unix_ms,
        generation,
        association: if generation.is_some() {
            AssociationStatus::Associated
        } else {
            AssociationStatus::Unavailable {
                reason: bot_vm_ops::bot::process::UnavailableReason::ProcessIdentityUnavailable,
            }
        },
        cgroup: CgroupResourceUsage::Available {
            metrics: CgroupResourceMetrics {
                sampled_at_unix_ms: at_unix_ms,
                scope: CgroupResourceScope::Current {
                    path: "/bot.slice/worker.service".into(),
                },
                cpu_usage_usec_total: 0,
                cpu_percent,
                memory_current_bytes,
                memory_limit_bytes,
            },
        },
        tree_rss_bytes: None,
        rss_accounting: None,
        tree_rss_sampled_at_unix_ms: None,
        process_count: None,
        desktop: bot_vm_ops::bot::process::DesktopStack::default(),
    }
}

fn unavailable_sample(at_unix_ms: u64, generation: ProcessIdentity) -> BotResourceSample {
    BotResourceSample {
        bot_id: bot_id(),
        sampled_at_unix_ms: at_unix_ms,
        generation: Some(generation),
        association: AssociationStatus::Associated,
        cgroup: CgroupResourceUsage::Unavailable {
            reason: CgroupUnavailableReason::PermissionDenied,
        },
        tree_rss_bytes: None,
        rss_accounting: None,
        tree_rss_sampled_at_unix_ms: None,
        process_count: None,
        desktop: bot_vm_ops::bot::process::DesktopStack::default(),
    }
}

fn restart_event(
    at_unix_ms: u64,
    previous_generation: Option<ProcessIdentity>,
    generation: Option<ProcessIdentity>,
) -> BotAssociationHistoryRecord {
    BotAssociationHistoryRecord {
        at_unix_ms,
        event: BotAssociationEvent {
            bot_id: bot_id(),
            at_unix_ms,
            kind: BotAssociationEventKind::ProcessRestarted,
            previous_generation,
            generation,
            previous_status: Some(AssociationStatus::Associated),
            status: Some(AssociationStatus::Associated),
        },
    }
}

fn history(
    samples: Vec<BotResourceSample>,
    events: Vec<BotAssociationHistoryRecord>,
    from_unix_ms: u64,
    to_unix_ms: u64,
    truncated: bool,
) -> BotHistoryResult {
    BotHistoryResult {
        bot_id: bot_id(),
        from_unix_ms,
        to_unix_ms,
        retention_days: 30,
        sample_interval_ms: BOT_HISTORY_INTERVAL_MS,
        max_samples_per_bot: 4096,
        max_events_per_bot: 128,
        dropped_samples: 0,
        truncated,
        records: samples
            .into_iter()
            .map(|sample| BotHistoryRecord {
                bucket_unix_ms: sample.sampled_at_unix_ms / BOT_HISTORY_INTERVAL_MS
                    * BOT_HISTORY_INTERVAL_MS,
                sampled_at_unix_ms: sample.sampled_at_unix_ms,
                sample,
            })
            .collect(),
        events,
    }
}

fn sample_times(count: usize) -> impl Iterator<Item = u64> {
    (0..count).map(|index| START + index as u64 * BOT_HISTORY_INTERVAL_MS)
}

fn find(result: &BotDiagnosisResult, kind: FindingKind) -> bool {
    result.findings.iter().any(|finding| finding.kind == kind)
}

#[test]
fn fixed_clock_reports_sustained_memory_growth_with_evidence_and_stable_order() {
    let process = identity(120, 10);
    let samples = sample_times(5)
        .zip([100, 120, 130, 145, 160])
        .map(|(at, memory)| {
            resource_sample(
                at,
                Some(process),
                memory * MIB,
                Some(1024 * MIB),
                Some(12.0),
            )
        })
        .collect::<Vec<_>>();
    let events = vec![restart_event(
        START + 3 * BOT_HISTORY_INTERVAL_MS,
        Some(identity(120, 10)),
        Some(identity(121, 20)),
    )];
    let first = history(
        samples.clone(),
        events.clone(),
        START,
        START + 150_000,
        false,
    );
    let mut reversed_samples = samples;
    reversed_samples.reverse();
    let mut reversed_events = events;
    reversed_events.reverse();
    let second = history(
        reversed_samples,
        reversed_events,
        START,
        START + 150_000,
        false,
    );

    let result = diagnose_bot_history(&first, START + 150_000);
    assert_eq!(result, diagnose_bot_history(&second, START + 150_000));
    assert!(find(&result, FindingKind::SustainedMemoryGrowth));
    assert!(find(&result, FindingKind::ProcessRestarted));
    assert_eq!(result.rules.len(), 4);
    assert!(
        result
            .findings
            .iter()
            .all(|finding| !finding.evidence.is_empty())
    );
    let growth = result
        .findings
        .iter()
        .find(|finding| finding.kind == FindingKind::SustainedMemoryGrowth)
        .unwrap();
    assert_eq!(
        growth.window,
        Some(bot_vm_ops::bot::diagnose::DiagnosisWindow {
            from_unix_ms: START,
            to_unix_ms: START + 120_000,
        })
    );
    assert!(matches!(
        growth.evidence[0],
        DiagnosisEvidence::MemoryGrowth {
            baseline_bytes,
            latest_bytes,
            increase_bytes,
            sample_count: 5,
            ..
        } if baseline_bytes == 100 * MIB
            && latest_bytes == 160 * MIB
            && increase_bytes == 60 * MIB
    ));
}

#[test]
fn fixed_clock_does_not_report_growth_or_peaks_below_thresholds() {
    let process = identity(220, 20);
    let samples = sample_times(5)
        .map(|at| resource_sample(at, Some(process), 200 * MIB, Some(1024 * MIB), Some(45.0)))
        .collect();
    let input = history(samples, Vec::new(), START, START + 150_000, false);

    let result = diagnose_bot_history(&input, START + 150_000);
    assert!(result.findings.is_empty());
    assert!(result.unavailable_metrics.is_empty());
    assert!(!result.input_truncated);
    assert!(!result.output_truncated);
}

#[test]
fn resource_peaks_require_enough_samples_and_report_the_threshold_basis() {
    let process = identity(320, 30);
    let samples = sample_times(3)
        .zip([800, 930, 910])
        .map(|(at, memory)| {
            resource_sample(
                at,
                Some(process),
                memory * MIB,
                Some(1024 * MIB),
                Some(95.0),
            )
        })
        .collect();
    let input = history(samples, Vec::new(), START, START + 90_000, false);

    let result = diagnose_bot_history(&input, START + 90_000);
    assert!(find(&result, FindingKind::MemoryLimitPressure));
    assert!(find(&result, FindingKind::CpuPeak));
    assert!(find(&result, FindingKind::InsufficientEvidence));
    assert!(matches!(
        result
            .findings
            .iter()
            .find(|finding| finding.kind == FindingKind::MemoryLimitPressure)
            .unwrap()
            .evidence[0],
        DiagnosisEvidence::MemoryLimitPeak {
            memory_current_bytes,
            memory_limit_bytes,
            utilization_basis_points,
            ..
        } if memory_current_bytes == 930 * MIB
            && memory_limit_bytes == 1024 * MIB
            && utilization_basis_points >= 9_000
    ));
}

#[test]
fn one_high_sample_or_unavailable_metrics_never_becomes_a_positive_peak() {
    let process = identity(420, 40);
    let high = resource_sample(
        START,
        Some(process),
        990 * MIB,
        Some(1024 * MIB),
        Some(250.0),
    );
    let too_few = history(vec![high], Vec::new(), START, START + 60_000, false);
    let result = diagnose_bot_history(&too_few, START + 60_000);
    assert!(!find(&result, FindingKind::MemoryLimitPressure));
    assert!(!find(&result, FindingKind::CpuPeak));
    assert!(find(&result, FindingKind::InsufficientEvidence));
    assert!(result.unavailable_metrics.iter().any(|item| {
        item.metric == DiagnosisMetric::MemoryPeakWindow
            && item.reason == UnavailableReason::TooFewSamples
    }));

    let inaccessible = history(
        sample_times(5)
            .map(|at| unavailable_sample(at, process))
            .collect(),
        Vec::new(),
        START,
        START + 150_000,
        false,
    );
    let missing = diagnose_bot_history(&inaccessible, START + 150_000);
    assert!(!find(&missing, FindingKind::SustainedMemoryGrowth));
    assert!(!find(&missing, FindingKind::MemoryLimitPressure));
    assert!(!find(&missing, FindingKind::CpuPeak));
    assert!(find(&missing, FindingKind::InsufficientEvidence));
    assert!(
        missing
            .unavailable_metrics
            .iter()
            .any(|item| item.metric == DiagnosisMetric::CgroupMemoryCurrent)
    );
}

#[test]
fn restart_generations_are_never_combined_into_a_false_growth_trend() {
    let old = identity(520, 50);
    let new = identity(520, 60);
    let values = [
        (START, old, 100),
        (START + 30_000, old, 200),
        (START + 60_000, old, 300),
        (START + 90_000, new, 310),
        (START + 120_000, new, 320),
    ];
    let samples = values
        .into_iter()
        .map(|(at, generation, memory)| {
            resource_sample(
                at,
                Some(generation),
                memory * MIB,
                Some(1024 * MIB),
                Some(5.0),
            )
        })
        .collect();
    let input = history(samples, Vec::new(), START, START + 150_000, false);

    let result = diagnose_bot_history(&input, START + 150_000);
    assert!(!find(&result, FindingKind::SustainedMemoryGrowth));
    assert!(find(&result, FindingKind::ProcessRestarted));
    assert!(find(&result, FindingKind::InsufficientEvidence));
}

#[test]
fn unbounded_memory_and_missing_cpu_are_listed_without_positive_findings() {
    let process = identity(620, 70);
    let samples = sample_times(5)
        .map(|at| resource_sample(at, Some(process), 990 * MIB, None, None))
        .collect();
    let input = history(samples, Vec::new(), START, START + 150_000, false);

    let result = diagnose_bot_history(&input, START + 150_000);
    assert!(!find(&result, FindingKind::MemoryLimitPressure));
    assert!(!find(&result, FindingKind::CpuPeak));
    assert!(result.unavailable_metrics.iter().any(|item| {
        item.metric == DiagnosisMetric::FiniteMemoryLimit
            && item.reason == UnavailableReason::UnboundedLimit
    }));
    assert!(
        result
            .unavailable_metrics
            .iter()
            .any(|item| item.metric == DiagnosisMetric::CgroupCpuPercent)
    );
}

#[test]
fn sample_event_and_output_limits_are_reported_and_enforced() {
    let process = identity(720, 80);
    let samples = (0..=MAX_DIAGNOSIS_SAMPLES)
        .map(|index| {
            let at = START + index as u64 * BOT_HISTORY_INTERVAL_MS;
            resource_sample(
                at,
                Some(process),
                (100 + index as u64) * MIB,
                Some(4096 * MIB),
                Some(10.0),
            )
        })
        .collect();
    let events = (0..=MAX_DIAGNOSIS_EVENTS)
        .map(|index| {
            let at = START + (index as u64 + 1) * BOT_HISTORY_INTERVAL_MS;
            restart_event(at, Some(process), Some(identity(721, 81 + index as u64)))
        })
        .collect();
    let input = history(
        samples,
        events,
        START,
        START + (MAX_DIAGNOSIS_SAMPLES as u64 + 4) * BOT_HISTORY_INTERVAL_MS,
        false,
    );

    let result = diagnose_bot_history(&input, input.to_unix_ms);
    assert!(result.input_truncated);
    assert!(result.output_truncated);
    assert!(result.findings.len() <= MAX_DIAGNOSIS_FINDINGS);
    assert!(
        result
            .findings
            .iter()
            .all(|finding| finding.evidence.len() <= MAX_RESTART_EVIDENCE)
    );
    let restart = result
        .findings
        .iter()
        .find(|finding| finding.kind == FindingKind::ProcessRestarted)
        .unwrap();
    assert_eq!(restart.evidence.len(), MAX_RESTART_EVIDENCE);
    assert!(restart.omitted_evidence > 0);
    assert!(result.unavailable_metrics.iter().any(|item| {
        item.metric == DiagnosisMetric::ResourceHistory
            && item.reason == UnavailableReason::InputLimitReached
    }));
}
