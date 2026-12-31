//! Deterministic, bounded Bot-history diagnostics.
//!
//! This module only interprets persisted resource samples and association
//! events. It does not read files, run commands, or take corrective action.

use crate::{
    bot::BotId,
    bot::process::{AssociationStatus, BotAssociationEventKind, ProcessIdentity},
    history::{BOT_HISTORY_INTERVAL_MS, BotHistoryResult},
    model::CgroupResourceUsage,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A query result is already limited to 2,000 samples; enforce the same limit
/// here so direct callers cannot make diagnostic work depend on an unbounded
/// vector.
pub const MAX_DIAGNOSIS_SAMPLES: usize = 2_000;
/// Persisted Bot association history is queried with a bounded 512-event cap.
pub const MAX_DIAGNOSIS_EVENTS: usize = 512;
/// One result contains at most one finding for each rule and one insufficiency
/// summary. This remains a hard cap if more rules are added later.
pub const MAX_DIAGNOSIS_FINDINGS: usize = 5;
/// Restart evidence is summarized instead of returning an unbounded event list.
pub const MAX_RESTART_EVIDENCE: usize = 4;
/// The set of diagnostic metrics is finite; retain a defensive output cap.
pub const MAX_UNAVAILABLE_METRICS: usize = 16;

const GROWTH_MIN_SAMPLES: usize = 4;
const GROWTH_MIN_WINDOW_MS: u64 = BOT_HISTORY_INTERVAL_MS * 3;
const MAX_CONTIGUOUS_GAP_MS: u64 = BOT_HISTORY_INTERVAL_MS * 2;
const GROWTH_MIN_ABSOLUTE_BYTES: u64 = 16 * 1024 * 1024;
const GROWTH_MIN_PERCENT_BASIS_POINTS: u64 = 1_000;
const GROWTH_MIN_RISING_INTERVAL_RATIO_NUMERATOR: u64 = 2;
const GROWTH_MIN_RISING_INTERVAL_RATIO_DENOMINATOR: u64 = 3;
const PEAK_MIN_SAMPLES: usize = 2;
const PEAK_MIN_WINDOW_MS: u64 = BOT_HISTORY_INTERVAL_MS;
const RESOURCE_PEAK_BASIS_POINTS: u64 = 9_000;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    SustainedMemoryGrowth,
    MemoryLimitPressure,
    CpuPeak,
    ProcessRestarted,
    InsufficientEvidence,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingSeverity {
    Info,
    Warning,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosisMetric {
    ResourceHistory,
    ProcessGeneration,
    CgroupMemoryCurrent,
    FiniteMemoryLimit,
    CgroupCpuPercent,
    MemoryGrowthWindow,
    MemoryPeakWindow,
    CpuPeakWindow,
    AssociationEvents,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    NoSamples,
    MissingOrUnavailable,
    NoProcessIdentity,
    UnboundedLimit,
    TooFewSamples,
    WindowTooShort,
    HistoryTruncated,
    InputLimitReached,
    InvalidHistoryRecord,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct UnavailableMetric {
    pub metric: DiagnosisMetric,
    pub reason: UnavailableReason,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DiagnosisWindow {
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MetricSemantics {
    CgroupAggregateNotProcessRss,
    PercentOfOneLogicalCpu,
    FiniteCgroupMemoryLimit,
    PidAndStartTimeGeneration,
    PersistedAssociationEvent,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosisThreshold {
    MemoryGrowth {
        minimum_samples: usize,
        minimum_window_ms: u64,
        minimum_increase_bytes: u64,
        minimum_increase_basis_points: u64,
        minimum_rising_interval_numerator: u64,
        minimum_rising_interval_denominator: u64,
    },
    ResourcePeak {
        minimum_samples: usize,
        minimum_window_ms: u64,
        minimum_utilization_basis_points: u64,
    },
    AssociationTransition,
}

/// Rule definitions are returned even when no finding is present, so consumers
/// can explain the unit, accounting basis, and threshold used for each rule.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DiagnosisRule {
    pub finding: FindingKind,
    pub metric: DiagnosisMetric,
    pub semantics: MetricSemantics,
    pub threshold: DiagnosisThreshold,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiagnosisEvidence {
    MemoryGrowth {
        generation: ProcessIdentity,
        sample_count: usize,
        rising_intervals: usize,
        interval_count: usize,
        baseline_bytes: u64,
        latest_bytes: u64,
        increase_bytes: u64,
    },
    MemoryLimitPeak {
        generation: ProcessIdentity,
        sample_count: usize,
        memory_current_bytes: u64,
        memory_limit_bytes: u64,
        utilization_basis_points: u64,
    },
    CpuPeak {
        generation: ProcessIdentity,
        sample_count: usize,
        utilization_basis_points: u64,
    },
    ProcessRestart {
        at_unix_ms: u64,
        previous_generation: Option<ProcessIdentity>,
        generation: Option<ProcessIdentity>,
        source: RestartEvidenceSource,
    },
    Insufficient {
        metrics: Vec<UnavailableMetric>,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartEvidenceSource {
    AssociationEvent,
    GenerationChanged,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct DiagnosisFinding {
    pub kind: FindingKind,
    pub severity: FindingSeverity,
    pub window: Option<DiagnosisWindow>,
    pub threshold: Option<DiagnosisThreshold>,
    pub evidence: Vec<DiagnosisEvidence>,
    /// Evidence omitted by the per-finding output cap.
    pub omitted_evidence: usize,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct BotDiagnosisResult {
    pub bot_id: BotId,
    pub analyzed_at_unix_ms: u64,
    /// Query interval clipped to the supplied fixed clock.
    pub analysis_window: DiagnosisWindow,
    /// Time span covered by valid, associated samples; absent when none qualify.
    pub observed_window: Option<DiagnosisWindow>,
    pub sample_interval_ms: u64,
    pub input_truncated: bool,
    pub output_truncated: bool,
    pub rules: Vec<DiagnosisRule>,
    pub findings: Vec<DiagnosisFinding>,
    pub unavailable_metrics: Vec<UnavailableMetric>,
}

#[derive(Clone, Copy, Debug)]
struct SampleView {
    at_unix_ms: u64,
    generation: ProcessIdentity,
    memory_current_bytes: u64,
    memory_limit_bytes: Option<u64>,
    cpu_basis_points: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RestartKey {
    at_unix_ms: u64,
    previous: Option<(u32, u64)>,
    current: Option<(u32, u64)>,
    source: RestartEvidenceSource,
}

#[derive(Clone, Copy, Debug)]
struct GrowthCandidate {
    generation: ProcessIdentity,
    from_unix_ms: u64,
    to_unix_ms: u64,
    sample_count: usize,
    rising_intervals: usize,
    interval_count: usize,
    baseline_bytes: u64,
    latest_bytes: u64,
    increase_bytes: u64,
}

#[derive(Clone, Copy, Debug)]
struct MemoryPeakCandidate {
    generation: ProcessIdentity,
    from_unix_ms: u64,
    to_unix_ms: u64,
    sample_count: usize,
    memory_current_bytes: u64,
    memory_limit_bytes: u64,
    utilization_basis_points: u64,
}

#[derive(Clone, Copy, Debug)]
struct CpuPeakCandidate {
    generation: ProcessIdentity,
    from_unix_ms: u64,
    to_unix_ms: u64,
    sample_count: usize,
    utilization_basis_points: u64,
}

/// Interpret one bounded Bot history result using a caller-supplied clock.
/// Sorting and tie-breaking make the result independent of database row order.
pub fn diagnose_bot_history(history: &BotHistoryResult, now_unix_ms: u64) -> BotDiagnosisResult {
    let analysis_to = history
        .to_unix_ms
        .min(now_unix_ms)
        .max(history.from_unix_ms);
    let analysis_window = DiagnosisWindow {
        from_unix_ms: history.from_unix_ms,
        to_unix_ms: analysis_to,
    };
    let mut unavailable = BTreeSet::new();
    let mut input_truncated = history.truncated;
    let mut output_truncated = false;

    if history.truncated {
        unavailable.insert((
            DiagnosisMetric::ResourceHistory,
            UnavailableReason::HistoryTruncated,
        ));
        unavailable.insert((
            DiagnosisMetric::AssociationEvents,
            UnavailableReason::HistoryTruncated,
        ));
    }

    if history.records.len() > MAX_DIAGNOSIS_SAMPLES {
        input_truncated = true;
        unavailable.insert((
            DiagnosisMetric::ResourceHistory,
            UnavailableReason::InputLimitReached,
        ));
    }
    if history.events.len() > MAX_DIAGNOSIS_EVENTS {
        input_truncated = true;
        unavailable.insert((
            DiagnosisMetric::AssociationEvents,
            UnavailableReason::InputLimitReached,
        ));
    }

    let mut samples_by_time_and_generation = BTreeMap::<(u64, u32, u64), SampleView>::new();
    let mut invalid_record = false;
    let mut saw_sample_in_window = false;
    let mut saw_process_identity = false;
    let mut saw_memory_unavailable = false;
    let mut saw_limit_unavailable = false;
    let mut saw_unbounded_limit = false;
    let mut saw_cpu_unavailable = false;

    for record in history.records.iter().take(MAX_DIAGNOSIS_SAMPLES) {
        let sample = &record.sample;
        if sample.bot_id != history.bot_id || sample.sampled_at_unix_ms != record.sampled_at_unix_ms
        {
            invalid_record = true;
            continue;
        }
        let at = sample.sampled_at_unix_ms;
        if at < analysis_window.from_unix_ms || at >= analysis_window.to_unix_ms {
            continue;
        }
        saw_sample_in_window = true;

        if sample.association != AssociationStatus::Associated {
            unavailable.insert((
                DiagnosisMetric::ProcessGeneration,
                UnavailableReason::NoProcessIdentity,
            ));
            saw_memory_unavailable = true;
            saw_limit_unavailable = true;
            saw_cpu_unavailable = true;
            continue;
        }
        saw_process_identity = true;
        // Environment process sets have no single generation. Use the zero
        // identity as their grouping key: the Bot ID is fixed per query, and
        // membership changes are already visible via process_count.
        let generation = sample.generation.unwrap_or(ProcessIdentity {
            pid: 0,
            start_time_unix_seconds: 0,
        });

        let CgroupResourceUsage::Available { metrics } = &sample.cgroup else {
            saw_memory_unavailable = true;
            saw_limit_unavailable = true;
            saw_cpu_unavailable = true;
            continue;
        };
        if metrics
            .cpu_percent
            .is_none_or(|value| !value.is_finite() || value < 0.0)
        {
            saw_cpu_unavailable = true;
        }
        if metrics.memory_limit_bytes.is_none() {
            saw_unbounded_limit = true;
            saw_limit_unavailable = true;
        }
        let view = SampleView {
            at_unix_ms: at,
            generation,
            memory_current_bytes: metrics.memory_current_bytes,
            memory_limit_bytes: metrics.memory_limit_bytes,
            cpu_basis_points: metrics
                .cpu_percent
                .filter(|value| value.is_finite() && *value >= 0.0)
                .map(percent_to_basis_points),
        };
        let key = (at, generation.pid, generation.start_time_unix_seconds);
        match samples_by_time_and_generation.entry(key) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(view);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                // Conflicting duplicate bucket rows are malformed. Keep the
                // deterministic per-metric maximum while marking coverage.
                invalid_record = true;
                let current = entry.get_mut();
                current.memory_current_bytes =
                    current.memory_current_bytes.max(view.memory_current_bytes);
                current.memory_limit_bytes =
                    match (current.memory_limit_bytes, view.memory_limit_bytes) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (Some(a), None) => Some(a),
                        (None, value) => value,
                    };
                current.cpu_basis_points = match (current.cpu_basis_points, view.cpu_basis_points) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, value) => value,
                };
            }
        }
    }

    if invalid_record {
        unavailable.insert((
            DiagnosisMetric::ResourceHistory,
            UnavailableReason::InvalidHistoryRecord,
        ));
    }
    if !saw_sample_in_window {
        unavailable.insert((
            DiagnosisMetric::ResourceHistory,
            UnavailableReason::NoSamples,
        ));
    }
    if !saw_process_identity {
        unavailable.insert((
            DiagnosisMetric::ProcessGeneration,
            UnavailableReason::NoProcessIdentity,
        ));
    }
    if saw_memory_unavailable || samples_by_time_and_generation.is_empty() {
        unavailable.insert((
            DiagnosisMetric::CgroupMemoryCurrent,
            if samples_by_time_and_generation.is_empty() {
                UnavailableReason::NoSamples
            } else {
                UnavailableReason::MissingOrUnavailable
            },
        ));
    }
    if saw_limit_unavailable || samples_by_time_and_generation.is_empty() {
        unavailable.insert((
            DiagnosisMetric::FiniteMemoryLimit,
            if saw_unbounded_limit {
                UnavailableReason::UnboundedLimit
            } else if samples_by_time_and_generation.is_empty() {
                UnavailableReason::NoSamples
            } else {
                UnavailableReason::MissingOrUnavailable
            },
        ));
    }
    if saw_cpu_unavailable || samples_by_time_and_generation.is_empty() {
        unavailable.insert((
            DiagnosisMetric::CgroupCpuPercent,
            if samples_by_time_and_generation.is_empty() {
                UnavailableReason::NoSamples
            } else {
                UnavailableReason::MissingOrUnavailable
            },
        ));
    }

    let samples = samples_by_time_and_generation
        .into_values()
        .collect::<Vec<_>>();
    let observed_window =
        samples
            .first()
            .zip(samples.last())
            .map(|(first, last)| DiagnosisWindow {
                from_unix_ms: first.at_unix_ms,
                to_unix_ms: last.at_unix_ms,
            });
    let by_generation = group_by_generation(&samples);

    let (growth_candidate, growth_evaluable) = find_memory_growth(&by_generation);
    if !growth_evaluable {
        unavailable.insert((
            DiagnosisMetric::MemoryGrowthWindow,
            if samples.len() < GROWTH_MIN_SAMPLES {
                UnavailableReason::TooFewSamples
            } else {
                UnavailableReason::WindowTooShort
            },
        ));
    }

    let (memory_peak, memory_peak_evaluable) = find_memory_peak(&by_generation);
    if !memory_peak_evaluable {
        unavailable.insert((
            DiagnosisMetric::MemoryPeakWindow,
            if samples.len() < PEAK_MIN_SAMPLES {
                UnavailableReason::TooFewSamples
            } else {
                UnavailableReason::WindowTooShort
            },
        ));
    }

    let (cpu_peak, cpu_peak_evaluable) = find_cpu_peak(&by_generation);
    if !cpu_peak_evaluable {
        unavailable.insert((
            DiagnosisMetric::CpuPeakWindow,
            if samples.len() < PEAK_MIN_SAMPLES {
                UnavailableReason::TooFewSamples
            } else {
                UnavailableReason::WindowTooShort
            },
        ));
    }

    let restarts = collect_restarts(
        history,
        &samples,
        analysis_window,
        &mut unavailable,
        &mut input_truncated,
    );

    let mut unavailable_metrics = unavailable
        .into_iter()
        .map(|(metric, reason)| UnavailableMetric { metric, reason })
        .collect::<Vec<_>>();
    if unavailable_metrics.len() > MAX_UNAVAILABLE_METRICS {
        unavailable_metrics.truncate(MAX_UNAVAILABLE_METRICS);
        output_truncated = true;
    }

    let rules = diagnosis_rules();
    let mut findings = Vec::with_capacity(MAX_DIAGNOSIS_FINDINGS);
    if let Some(candidate) = growth_candidate {
        findings.push(DiagnosisFinding {
            kind: FindingKind::SustainedMemoryGrowth,
            severity: FindingSeverity::Warning,
            window: Some(DiagnosisWindow {
                from_unix_ms: candidate.from_unix_ms,
                to_unix_ms: candidate.to_unix_ms,
            }),
            threshold: Some(growth_threshold()),
            evidence: vec![DiagnosisEvidence::MemoryGrowth {
                generation: candidate.generation,
                sample_count: candidate.sample_count,
                rising_intervals: candidate.rising_intervals,
                interval_count: candidate.interval_count,
                baseline_bytes: candidate.baseline_bytes,
                latest_bytes: candidate.latest_bytes,
                increase_bytes: candidate.increase_bytes,
            }],
            omitted_evidence: 0,
        });
    }
    if let Some(candidate) =
        memory_peak.filter(|value| value.utilization_basis_points >= RESOURCE_PEAK_BASIS_POINTS)
    {
        findings.push(DiagnosisFinding {
            kind: FindingKind::MemoryLimitPressure,
            severity: FindingSeverity::Warning,
            window: Some(DiagnosisWindow {
                from_unix_ms: candidate.from_unix_ms,
                to_unix_ms: candidate.to_unix_ms,
            }),
            threshold: Some(peak_threshold()),
            evidence: vec![DiagnosisEvidence::MemoryLimitPeak {
                generation: candidate.generation,
                sample_count: candidate.sample_count,
                memory_current_bytes: candidate.memory_current_bytes,
                memory_limit_bytes: candidate.memory_limit_bytes,
                utilization_basis_points: candidate.utilization_basis_points,
            }],
            omitted_evidence: 0,
        });
    }
    if let Some(candidate) =
        cpu_peak.filter(|value| value.utilization_basis_points >= RESOURCE_PEAK_BASIS_POINTS)
    {
        findings.push(DiagnosisFinding {
            kind: FindingKind::CpuPeak,
            severity: FindingSeverity::Warning,
            window: Some(DiagnosisWindow {
                from_unix_ms: candidate.from_unix_ms,
                to_unix_ms: candidate.to_unix_ms,
            }),
            threshold: Some(peak_threshold()),
            evidence: vec![DiagnosisEvidence::CpuPeak {
                generation: candidate.generation,
                sample_count: candidate.sample_count,
                utilization_basis_points: candidate.utilization_basis_points,
            }],
            omitted_evidence: 0,
        });
    }
    if !restarts.is_empty() {
        let omitted = restarts.len().saturating_sub(MAX_RESTART_EVIDENCE);
        output_truncated |= omitted > 0;
        let evidence = restarts
            .iter()
            .take(MAX_RESTART_EVIDENCE)
            .map(|restart| DiagnosisEvidence::ProcessRestart {
                at_unix_ms: restart.at_unix_ms,
                previous_generation: restart.previous.map(identity_from_key),
                generation: restart.current.map(identity_from_key),
                source: restart.source,
            })
            .collect::<Vec<_>>();
        findings.push(DiagnosisFinding {
            kind: FindingKind::ProcessRestarted,
            severity: FindingSeverity::Info,
            window: Some(DiagnosisWindow {
                from_unix_ms: restarts.first().expect("non-empty restart list").at_unix_ms,
                to_unix_ms: restarts.last().expect("non-empty restart list").at_unix_ms,
            }),
            threshold: Some(DiagnosisThreshold::AssociationTransition),
            evidence,
            omitted_evidence: omitted,
        });
    }
    if !unavailable_metrics.is_empty() {
        findings.push(DiagnosisFinding {
            kind: FindingKind::InsufficientEvidence,
            severity: FindingSeverity::Info,
            window: Some(analysis_window),
            threshold: None,
            evidence: vec![DiagnosisEvidence::Insufficient {
                metrics: unavailable_metrics.clone(),
            }],
            omitted_evidence: 0,
        });
    }
    if findings.len() > MAX_DIAGNOSIS_FINDINGS {
        findings.truncate(MAX_DIAGNOSIS_FINDINGS);
        output_truncated = true;
    }

    BotDiagnosisResult {
        bot_id: history.bot_id.clone(),
        analyzed_at_unix_ms: now_unix_ms,
        analysis_window,
        observed_window,
        sample_interval_ms: BOT_HISTORY_INTERVAL_MS,
        input_truncated,
        output_truncated,
        rules,
        findings,
        unavailable_metrics,
    }
}

fn diagnosis_rules() -> Vec<DiagnosisRule> {
    vec![
        DiagnosisRule {
            finding: FindingKind::SustainedMemoryGrowth,
            metric: DiagnosisMetric::CgroupMemoryCurrent,
            semantics: MetricSemantics::CgroupAggregateNotProcessRss,
            threshold: growth_threshold(),
        },
        DiagnosisRule {
            finding: FindingKind::MemoryLimitPressure,
            metric: DiagnosisMetric::CgroupMemoryCurrent,
            semantics: MetricSemantics::CgroupAggregateNotProcessRss,
            threshold: peak_threshold(),
        },
        DiagnosisRule {
            finding: FindingKind::CpuPeak,
            metric: DiagnosisMetric::CgroupCpuPercent,
            semantics: MetricSemantics::PercentOfOneLogicalCpu,
            threshold: peak_threshold(),
        },
        DiagnosisRule {
            finding: FindingKind::ProcessRestarted,
            metric: DiagnosisMetric::AssociationEvents,
            semantics: MetricSemantics::PidAndStartTimeGeneration,
            threshold: DiagnosisThreshold::AssociationTransition,
        },
    ]
}

fn growth_threshold() -> DiagnosisThreshold {
    DiagnosisThreshold::MemoryGrowth {
        minimum_samples: GROWTH_MIN_SAMPLES,
        minimum_window_ms: GROWTH_MIN_WINDOW_MS,
        minimum_increase_bytes: GROWTH_MIN_ABSOLUTE_BYTES,
        minimum_increase_basis_points: GROWTH_MIN_PERCENT_BASIS_POINTS,
        minimum_rising_interval_numerator: GROWTH_MIN_RISING_INTERVAL_RATIO_NUMERATOR,
        minimum_rising_interval_denominator: GROWTH_MIN_RISING_INTERVAL_RATIO_DENOMINATOR,
    }
}

fn peak_threshold() -> DiagnosisThreshold {
    DiagnosisThreshold::ResourcePeak {
        minimum_samples: PEAK_MIN_SAMPLES,
        minimum_window_ms: PEAK_MIN_WINDOW_MS,
        minimum_utilization_basis_points: RESOURCE_PEAK_BASIS_POINTS,
    }
}

fn percent_to_basis_points(value: f64) -> u64 {
    if !value.is_finite() || value <= 0.0 {
        0
    } else if value >= (u64::MAX as f64 / 100.0) {
        u64::MAX
    } else {
        (value * 100.0).round() as u64
    }
}

fn group_by_generation(samples: &[SampleView]) -> BTreeMap<(u32, u64), Vec<SampleView>> {
    let mut grouped = BTreeMap::new();
    for sample in samples {
        grouped
            .entry((
                sample.generation.pid,
                sample.generation.start_time_unix_seconds,
            ))
            .or_insert_with(Vec::new)
            .push(*sample);
    }
    grouped
}

fn find_memory_growth(
    by_generation: &BTreeMap<(u32, u64), Vec<SampleView>>,
) -> (Option<GrowthCandidate>, bool) {
    let mut best = None;
    let mut evaluable = false;
    for (&(pid, start_time), series) in by_generation {
        let mut run = Vec::with_capacity(series.len().min(MAX_DIAGNOSIS_SAMPLES));
        for sample in series {
            let gap = run
                .last()
                .map(|previous: &SampleView| sample.at_unix_ms.saturating_sub(previous.at_unix_ms));
            if gap.is_some_and(|value| value > MAX_CONTIGUOUS_GAP_MS) {
                consider_growth_run(
                    &run,
                    ProcessIdentity {
                        pid,
                        start_time_unix_seconds: start_time,
                    },
                    &mut best,
                    &mut evaluable,
                );
                run.clear();
            }
            run.push(*sample);
        }
        consider_growth_run(
            &run,
            ProcessIdentity {
                pid,
                start_time_unix_seconds: start_time,
            },
            &mut best,
            &mut evaluable,
        );
    }
    (best, evaluable)
}

fn consider_growth_run(
    run: &[SampleView],
    generation: ProcessIdentity,
    best: &mut Option<GrowthCandidate>,
    evaluable: &mut bool,
) {
    if run.len() < GROWTH_MIN_SAMPLES {
        return;
    }
    let first = run[0];
    let last = *run.last().expect("non-empty run");
    if last.at_unix_ms.saturating_sub(first.at_unix_ms) < GROWTH_MIN_WINDOW_MS {
        return;
    }
    *evaluable = true;
    let interval_count = run.len().saturating_sub(1);
    let rising_intervals = run
        .windows(2)
        .filter(|pair| pair[1].memory_current_bytes > pair[0].memory_current_bytes)
        .count();
    let increase_bytes = last
        .memory_current_bytes
        .saturating_sub(first.memory_current_bytes);
    let percent_threshold = ((u128::from(first.memory_current_bytes)
        * u128::from(GROWTH_MIN_PERCENT_BASIS_POINTS))
    .div_ceil(10_000))
    .min(u128::from(u64::MAX)) as u64;
    let minimum_increase = GROWTH_MIN_ABSOLUTE_BYTES.max(percent_threshold);
    let enough_rising_intervals = (rising_intervals as u64)
        * GROWTH_MIN_RISING_INTERVAL_RATIO_DENOMINATOR
        >= (interval_count as u64) * GROWTH_MIN_RISING_INTERVAL_RATIO_NUMERATOR;
    if increase_bytes < minimum_increase || !enough_rising_intervals {
        return;
    }
    let candidate = GrowthCandidate {
        generation,
        from_unix_ms: first.at_unix_ms,
        to_unix_ms: last.at_unix_ms,
        sample_count: run.len(),
        rising_intervals,
        interval_count,
        baseline_bytes: first.memory_current_bytes,
        latest_bytes: last.memory_current_bytes,
        increase_bytes,
    };
    if best.is_none_or(|current: GrowthCandidate| {
        candidate.increase_bytes > current.increase_bytes
            || (candidate.increase_bytes == current.increase_bytes
                && (
                    candidate.from_unix_ms,
                    candidate.generation.pid,
                    candidate.generation.start_time_unix_seconds,
                ) < (
                    current.from_unix_ms,
                    current.generation.pid,
                    current.generation.start_time_unix_seconds,
                ))
    }) {
        *best = Some(candidate);
    }
}

fn find_memory_peak(
    by_generation: &BTreeMap<(u32, u64), Vec<SampleView>>,
) -> (Option<MemoryPeakCandidate>, bool) {
    let mut best = None;
    let mut evaluable = false;
    for (&(pid, start_time), series) in by_generation {
        let eligible = series
            .iter()
            .filter(|sample| sample.memory_limit_bytes.is_some())
            .copied()
            .collect::<Vec<_>>();
        if !has_minimum_peak_window(&eligible) {
            continue;
        }
        evaluable = true;
        let generation = ProcessIdentity {
            pid,
            start_time_unix_seconds: start_time,
        };
        for sample in &eligible {
            let limit = sample
                .memory_limit_bytes
                .expect("eligible sample has limit");
            let utilization = ratio_basis_points(sample.memory_current_bytes, limit);
            let candidate = MemoryPeakCandidate {
                generation,
                from_unix_ms: eligible[0].at_unix_ms,
                to_unix_ms: eligible.last().expect("eligible is non-empty").at_unix_ms,
                sample_count: eligible.len(),
                memory_current_bytes: sample.memory_current_bytes,
                memory_limit_bytes: limit,
                utilization_basis_points: utilization,
            };
            if best.is_none_or(|current: MemoryPeakCandidate| {
                candidate.utilization_basis_points > current.utilization_basis_points
                    || (candidate.utilization_basis_points == current.utilization_basis_points
                        && (
                            candidate.from_unix_ms,
                            candidate.generation.pid,
                            candidate.generation.start_time_unix_seconds,
                        ) < (
                            current.from_unix_ms,
                            current.generation.pid,
                            current.generation.start_time_unix_seconds,
                        ))
            }) {
                best = Some(candidate);
            }
        }
    }
    (best, evaluable)
}

fn find_cpu_peak(
    by_generation: &BTreeMap<(u32, u64), Vec<SampleView>>,
) -> (Option<CpuPeakCandidate>, bool) {
    let mut best = None;
    let mut evaluable = false;
    for (&(pid, start_time), series) in by_generation {
        let eligible = series
            .iter()
            .filter(|sample| sample.cpu_basis_points.is_some())
            .copied()
            .collect::<Vec<_>>();
        if !has_minimum_peak_window(&eligible) {
            continue;
        }
        evaluable = true;
        let generation = ProcessIdentity {
            pid,
            start_time_unix_seconds: start_time,
        };
        for sample in &eligible {
            let utilization = sample.cpu_basis_points.expect("eligible sample has CPU");
            let candidate = CpuPeakCandidate {
                generation,
                from_unix_ms: eligible[0].at_unix_ms,
                to_unix_ms: eligible.last().expect("eligible is non-empty").at_unix_ms,
                sample_count: eligible.len(),
                utilization_basis_points: utilization,
            };
            if best.is_none_or(|current: CpuPeakCandidate| {
                candidate.utilization_basis_points > current.utilization_basis_points
                    || (candidate.utilization_basis_points == current.utilization_basis_points
                        && (
                            candidate.from_unix_ms,
                            candidate.generation.pid,
                            candidate.generation.start_time_unix_seconds,
                        ) < (
                            current.from_unix_ms,
                            current.generation.pid,
                            current.generation.start_time_unix_seconds,
                        ))
            }) {
                best = Some(candidate);
            }
        }
    }
    (best, evaluable)
}

fn has_minimum_peak_window(samples: &[SampleView]) -> bool {
    samples.len() >= PEAK_MIN_SAMPLES
        && samples
            .last()
            .zip(samples.first())
            .is_some_and(|(last, first)| {
                last.at_unix_ms.saturating_sub(first.at_unix_ms) >= PEAK_MIN_WINDOW_MS
            })
}

fn ratio_basis_points(numerator: u64, denominator: u64) -> u64 {
    if denominator == 0 {
        return u64::MAX;
    }
    (u128::from(numerator) * 10_000 / u128::from(denominator)).min(u128::from(u64::MAX)) as u64
}

fn collect_restarts(
    history: &BotHistoryResult,
    samples: &[SampleView],
    window: DiagnosisWindow,
    unavailable: &mut BTreeSet<(DiagnosisMetric, UnavailableReason)>,
    input_truncated: &mut bool,
) -> Vec<RestartKey> {
    let mut restarts = BTreeSet::new();
    for record in history.events.iter().take(MAX_DIAGNOSIS_EVENTS) {
        if record.event.bot_id != history.bot_id || record.event.at_unix_ms != record.at_unix_ms {
            unavailable.insert((
                DiagnosisMetric::AssociationEvents,
                UnavailableReason::InvalidHistoryRecord,
            ));
            continue;
        }
        if record.event.kind != BotAssociationEventKind::ProcessRestarted
            || record.at_unix_ms < window.from_unix_ms
            || record.at_unix_ms >= window.to_unix_ms
        {
            continue;
        }
        restarts.insert(RestartKey {
            at_unix_ms: record.at_unix_ms,
            previous: record.event.previous_generation.map(identity_key),
            current: record.event.generation.map(identity_key),
            source: RestartEvidenceSource::AssociationEvent,
        });
    }
    for pair in samples.windows(2) {
        let previous = pair[0].generation;
        let current = pair[1].generation;
        if previous != current {
            restarts.insert(RestartKey {
                at_unix_ms: pair[1].at_unix_ms,
                previous: Some(identity_key(previous)),
                current: Some(identity_key(current)),
                source: RestartEvidenceSource::GenerationChanged,
            });
        }
    }
    if history.events.is_empty() && history.truncated {
        unavailable.insert((
            DiagnosisMetric::AssociationEvents,
            UnavailableReason::HistoryTruncated,
        ));
    }
    if history.events.len() > MAX_DIAGNOSIS_EVENTS {
        *input_truncated = true;
        unavailable.insert((
            DiagnosisMetric::AssociationEvents,
            UnavailableReason::InputLimitReached,
        ));
    }
    let mut values = restarts.into_iter().collect::<Vec<_>>();
    values.sort_by_key(|restart| {
        (
            restart.at_unix_ms,
            restart.source,
            restart.previous,
            restart.current,
        )
    });
    values.dedup_by_key(|restart| (restart.at_unix_ms, restart.previous, restart.current));
    values
}

fn identity_key(identity: ProcessIdentity) -> (u32, u64) {
    (identity.pid, identity.start_time_unix_seconds)
}

fn identity_from_key(identity: (u32, u64)) -> ProcessIdentity {
    ProcessIdentity {
        pid: identity.0,
        start_time_unix_seconds: identity.1,
    }
}
