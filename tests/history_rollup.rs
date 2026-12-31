use std::time::Duration;

use bot_vm_ops::{
    history::{HistoryConfig, HistoryHandle, HistoryQuery, HistoryResult},
    model::{DiskMetrics, NetworkMetrics, Snapshot, SystemMetrics, unix_ms},
};
use std::{collections::HashMap, sync::Arc, time::Instant};

const INTERVAL_MS: u64 = 10_000;
const ROLLUP_INTERVAL_MS: u64 = 60_000;

fn sample(sampled_at_unix_ms: u64, cpu_percent: Option<f32>) -> SystemMetrics {
    SystemMetrics {
        sampled_at_unix_ms,
        platform: "test".into(),
        architecture: "test".into(),
        scope: "visible_os".into(),
        uptime_seconds: 1,
        cpu_count: 4,
        cpu_percent,
        memory_total_bytes: Some(1000),
        memory_used_bytes: Some(500),
        memory_available_bytes: Some(500),
        swap_total_bytes: Some(0),
        swap_used_bytes: Some(0),
        load_average: [0.25, 0.5, 0.75],
        disks_sampled_at_unix_ms: sampled_at_unix_ms,
        disks: Default::default(),
        networks: vec![],
    }
}

fn query(from: u64, to: u64) -> HistoryQuery {
    HistoryQuery {
        from,
        to,
        limit: 100,
    }
}

async fn read_history(handle: &HistoryHandle, from: u64, to: u64) -> HistoryResult {
    tokio::time::timeout(
        Duration::from_secs(5),
        handle.service.query(query(from, to)),
    )
    .await
    .expect("history query exceeded five seconds")
    .expect("history query failed")
}

fn monitored_snapshot(
    time: u64,
    process_count: usize,
    network_rate: f64,
    disk_rate: f64,
) -> Snapshot {
    let mut system = sample(time, Some(20.0));
    system.networks.push(NetworkMetrics {
        name: "eth0".into(),
        received_bytes: 1000,
        transmitted_bytes: 2000,
        received_bytes_per_second: Some(network_rate),
        transmitted_bytes_per_second: Some(network_rate * 2.0),
    });
    system.disks = Arc::new(vec![DiskMetrics {
        name: "nvme0n1".into(),
        mount_point: "/".into(),
        total_bytes: Some(4096),
        available_bytes: Some(2048),
        total_read_bytes: Some(8192),
        total_written_bytes: Some(16384),
        read_bytes_per_second: Some(disk_rate),
        written_bytes_per_second: Some(disk_rate * 2.0),
    }]);
    Snapshot {
        collected_at: Instant::now(),
        processes_sampled_at_unix_ms: time,
        processes_total: process_count,
        system,
        processes: Arc::new(Vec::new()),
        process_threads: Arc::new(HashMap::new()),
        bot_samples: Arc::new(Vec::new()),
        main_desktop: None,
    }
}

#[tokio::test]
async fn history_persists_process_network_and_disk_metrics_through_rollups() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let config = HistoryConfig {
        path,
        retention_days: 30,
    };
    let now = unix_ms();
    let base = now.saturating_sub(2 * 86_400_000) / ROLLUP_INTERVAL_MS * ROLLUP_INTERVAL_MS;
    let handle = HistoryHandle::start(config)
        .await
        .expect("history worker starts");

    handle
        .service
        .record_snapshot(&monitored_snapshot(base, 8, 1024.0, 4096.0));
    handle
        .service
        .record_snapshot(&monitored_snapshot(base + INTERVAL_MS, 12, 3072.0, 8192.0));

    let result = read_history(&handle, base, base + ROLLUP_INTERVAL_MS).await;
    assert_eq!(result.resolution_ms, ROLLUP_INTERVAL_MS);
    assert_eq!(result.points.len(), 1);
    let point = &result.points[0];
    assert_eq!(point.process_count.average, Some(10.0));
    assert_eq!(point.process_count.peak, Some(12.0));
    assert_eq!(point.process_count.samples, 2);
    assert_eq!(point.networks.len(), 1);
    assert_eq!(
        point.networks[0].received_bytes_per_second.average,
        Some(2048.0)
    );
    assert_eq!(
        point.networks[0].transmitted_bytes_per_second.average,
        Some(4096.0)
    );
    assert_eq!(point.disks.len(), 1);
    assert_eq!(point.disks[0].read_bytes_per_second.average, Some(6144.0));
    assert_eq!(
        point.disks[0].written_bytes_per_second.average,
        Some(12288.0)
    );
    handle.stop().await.expect("history worker stops");
}

#[tokio::test]
async fn repeated_out_of_order_and_clock_rollback_samples_do_not_duplicate_history() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let config = HistoryConfig {
        path,
        retention_days: 30,
    };
    let base = unix_ms().saturating_sub(5 * 60_000) / INTERVAL_MS * INTERVAL_MS;
    let from = base;
    let to = base + 60_000;
    let first = tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config.clone()))
        .await
        .expect("history worker startup exceeded five seconds")
        .expect("history worker startup failed");

    for (offset, cpu) in [
        (20_000, 10.0),
        (29_999, 99.0), // duplicate ten-second bucket: first sample wins
        (10_000, 5.0),  // late sample behind the high-water mark
        (30_000, 30.0),
        (0, 1.0), // simulated wall-clock rollback
        (40_000, 40.0),
    ] {
        first.service.record(&sample(base + offset, Some(cpu)));
    }

    let initial = read_history(&first, from, to).await;
    assert_eq!(
        initial
            .points
            .iter()
            .map(|point| point.from_unix_ms)
            .collect::<Vec<_>>(),
        vec![base + 20_000, base + 30_000, base + 40_000]
    );
    assert_eq!(
        initial
            .points
            .iter()
            .map(|point| point.samples)
            .sum::<u32>(),
        3
    );
    assert_eq!(
        initial
            .points
            .iter()
            .map(|point| point.cpu_percent.average)
            .collect::<Vec<_>>(),
        vec![Some(10.0), Some(30.0), Some(40.0)]
    );
    assert_eq!(
        initial
            .points
            .iter()
            .map(|point| point.cpu_percent.peak)
            .collect::<Vec<_>>(),
        vec![Some(10.0), Some(30.0), Some(40.0)]
    );
    let refreshed = read_history(&first, from, to).await;
    assert_eq!(
        serde_json::to_value(&refreshed).unwrap(),
        serde_json::to_value(&initial).unwrap(),
        "reading an unchanged range must not create or mutate buckets"
    );
    tokio::time::timeout(Duration::from_secs(5), first.stop())
        .await
        .expect("history worker shutdown exceeded five seconds")
        .expect("history worker shutdown failed");

    let reopened = tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config))
        .await
        .expect("reopened history worker startup exceeded five seconds")
        .expect("reopened history worker startup failed");
    reopened.service.record(&sample(base + 20_000, Some(999.0)));
    let restored = read_history(&reopened, from, to).await;
    assert_eq!(
        serde_json::to_value(&restored).unwrap(),
        serde_json::to_value(&initial).unwrap(),
        "replaying an existing source bucket after restart must be idempotent"
    );
    tokio::time::timeout(Duration::from_secs(5), reopened.stop())
        .await
        .expect("reopened history worker shutdown exceeded five seconds")
        .expect("reopened history worker shutdown failed");
}
