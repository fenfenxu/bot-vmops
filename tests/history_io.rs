use std::{collections::HashMap, sync::Arc, time::Instant};

use bot_vm_ops::{
    history::{HistoryConfig, HistoryHandle, HistoryQuery, HistoryResult},
    model::{DiskMetrics, NetworkMetrics, Snapshot, SystemMetrics, unix_ms},
};

const INTERVAL_MS: u64 = 10_000;

fn system(time: u64, networks: Vec<NetworkMetrics>, disks: Vec<DiskMetrics>) -> SystemMetrics {
    SystemMetrics {
        sampled_at_unix_ms: time,
        platform: "test".into(),
        architecture: "test".into(),
        scope: "visible_os".into(),
        uptime_seconds: 1,
        cpu_count: 4,
        cpu_percent: Some(20.0),
        memory_total_bytes: Some(1000),
        memory_used_bytes: Some(500),
        memory_available_bytes: Some(500),
        swap_total_bytes: Some(0),
        swap_used_bytes: Some(0),
        load_average: [0.25, 0.5, 0.75],
        disks_sampled_at_unix_ms: time,
        disks: Arc::new(disks),
        networks,
    }
}

fn snapshot(time: u64, networks: Vec<NetworkMetrics>, disks: Vec<DiskMetrics>) -> Snapshot {
    Snapshot {
        collected_at: Instant::now(),
        system: system(time, networks, disks),
        processes_sampled_at_unix_ms: time,
        processes_total: 3,
        processes: Arc::new(Vec::new()),
        process_threads: Arc::new(HashMap::new()),
        bot_samples: Arc::new(Vec::new()),
        main_desktop: None,
    }
}

fn network(name: &str, received: Option<f64>, transmitted: Option<f64>) -> NetworkMetrics {
    NetworkMetrics {
        name: name.into(),
        received_bytes: 64 * 1024,
        transmitted_bytes: 128 * 1024,
        received_bytes_per_second: received,
        transmitted_bytes_per_second: transmitted,
    }
}

fn disk(
    name: &str,
    mount_point: &str,
    read_rate: Option<f64>,
    write_rate: Option<f64>,
    total_bytes: Option<u64>,
    available_bytes: Option<u64>,
) -> DiskMetrics {
    DiskMetrics {
        name: name.into(),
        mount_point: mount_point.into(),
        total_bytes,
        available_bytes,
        total_read_bytes: Some(1024 * 1024),
        total_written_bytes: Some(2 * 1024 * 1024),
        read_bytes_per_second: read_rate,
        written_bytes_per_second: write_rate,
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
        std::time::Duration::from_secs(5),
        handle.service.query(query(from, to)),
    )
    .await
    .expect("history query exceeded five seconds")
    .expect("history query failed")
}

#[tokio::test]
async fn device_history_keeps_units_missing_samples_and_capacity_across_restart() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let config = HistoryConfig {
        path,
        retention_days: 30,
    };
    let now = unix_ms();
    let base = now.saturating_sub(120_000) / INTERVAL_MS * INTERVAL_MS;
    let first_capacity_at = base + 1_000;
    let second_capacity_at = base + 31_000;
    let handle = HistoryHandle::start(config.clone())
        .await
        .expect("history worker starts");

    let mut crowded_networks = vec![network("eth0", None, None)];
    crowded_networks
        .extend((0..17).map(|index| network(&format!("net-{index}"), Some(1.0), Some(2.0))));
    let mut crowded_disks = vec![disk("nvme0n1", "/", None, None, Some(4096), Some(2048))];
    crowded_disks.extend((0..17).map(|index| {
        disk(
            &format!("disk-{index}"),
            &format!("/mnt/{index}"),
            Some(1.0),
            Some(2.0),
            Some(4096),
            Some(2048),
        )
    }));
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(base + 1_000, crowded_networks, crowded_disks),
        first_capacity_at,
    );
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(
            base + 11_000,
            vec![network("eth0", Some(1024.0), Some(2048.0))],
            vec![disk(
                "nvme0n1",
                "/",
                Some(4096.0),
                Some(8192.0),
                Some(4096),
                Some(2048),
            )],
        ),
        first_capacity_at,
    );
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(base + 21_000, Vec::new(), Vec::new()),
        first_capacity_at,
    );
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(
            base + 31_000,
            vec![network("eth0", None, None)],
            vec![disk("nvme0n1", "/", None, None, Some(8192), Some(4096))],
        ),
        second_capacity_at,
    );

    let initial = read_history(&handle, base, base + 40_000).await;
    assert_eq!(initial.resolution_ms, INTERVAL_MS);
    assert_eq!(initial.points.len(), 4);

    let first = &initial.points[0];
    let first_network = first
        .networks
        .iter()
        .find(|item| item.name == "eth0")
        .unwrap();
    assert_eq!(first_network.observations, 1);
    assert_eq!(first_network.received_bytes_per_second.samples, 0);
    assert_eq!(first_network.received_bytes_per_second.average, None);
    let first_disk = first
        .disks
        .iter()
        .find(|item| item.name == "nvme0n1")
        .unwrap();
    assert_eq!(first_disk.observations, 1);
    assert_eq!(first_disk.read_bytes_per_second.samples, 0);
    assert_eq!(first_disk.read_bytes_per_second.average, None);
    assert_eq!(
        first_disk.capacity_sampled_at_unix_ms,
        Some(first_capacity_at)
    );
    assert_eq!(first_disk.total_bytes.average, Some(4096.0));
    assert_eq!(first_disk.available_bytes.average, Some(2048.0));
    assert!(first.networks_truncated);
    assert!(first.disks_truncated);
    assert!(first.networks.len() <= 16);
    assert!(first.disks.len() <= 16);

    let second = &initial.points[1];
    let second_network = second
        .networks
        .iter()
        .find(|item| item.name == "eth0")
        .unwrap();
    let second_disk = second
        .disks
        .iter()
        .find(|item| item.name == "nvme0n1")
        .unwrap();
    assert_eq!(
        second_network.received_bytes_per_second.average,
        Some(1024.0)
    );
    assert_eq!(
        second_network.transmitted_bytes_per_second.average,
        Some(2048.0)
    );
    assert_eq!(second_disk.read_bytes_per_second.average, Some(4096.0));
    assert_eq!(second_disk.written_bytes_per_second.average, Some(8192.0));
    assert_eq!(second_disk.capacity_sampled_at_unix_ms, None);
    assert_eq!(second_disk.total_bytes.samples, 0);

    assert!(initial.points[2].networks.is_empty());
    assert!(initial.points[2].disks.is_empty());
    let reappeared = &initial.points[3];
    let reappeared_network = reappeared
        .networks
        .iter()
        .find(|item| item.name == "eth0")
        .unwrap();
    let reappeared_disk = reappeared
        .disks
        .iter()
        .find(|item| item.name == "nvme0n1")
        .unwrap();
    assert_eq!(reappeared_network.id, first_network.id);
    assert_eq!(reappeared_network.observations, 1);
    assert_eq!(reappeared_network.received_bytes_per_second.samples, 0);
    assert_eq!(reappeared_disk.observations, 1);
    assert_eq!(reappeared_disk.read_bytes_per_second.samples, 0);
    assert_eq!(
        reappeared_disk.capacity_sampled_at_unix_ms,
        Some(second_capacity_at)
    );
    assert_eq!(reappeared_disk.total_bytes.average, Some(8192.0));
    handle.stop().await.expect("history worker stops");

    let reopened = HistoryHandle::start(config)
        .await
        .expect("history worker reopens persisted database");
    let restored = read_history(&reopened, base, base + 40_000).await;
    assert_eq!(
        serde_json::to_value(&restored).unwrap(),
        serde_json::to_value(&initial).unwrap(),
        "device identities, timestamps, units and missing values survive restart"
    );
    reopened
        .stop()
        .await
        .expect("reopened history worker stops");

    assert!(
        HistoryQuery {
            from: base,
            to: base + 60_000,
            limit: 2001,
        }
        .validate(unix_ms())
        .is_err()
    );
}

#[tokio::test]
async fn capacity_refresh_in_a_duplicate_bucket_is_saved_in_the_next_bucket() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let handle = HistoryHandle::start(HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    })
    .await
    .expect("history worker starts");
    let base = unix_ms().saturating_sub(60_000) / INTERVAL_MS * INTERVAL_MS;
    let capacity_at = base + 3_000;

    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(
            base + 1_000,
            Vec::new(),
            vec![disk("sda", "/", None, None, None, None)],
        ),
        0,
    );
    // This sample is a duplicate of the first ten-second bucket and is dropped.
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(
            capacity_at,
            Vec::new(),
            vec![disk("sda", "/", None, None, Some(12_000), Some(4_000))],
        ),
        capacity_at,
    );
    handle.service.record_snapshot_with_disk_capacity_for_test(
        &snapshot(
            base + INTERVAL_MS,
            Vec::new(),
            vec![disk("sda", "/", None, None, Some(12_000), Some(4_000))],
        ),
        capacity_at,
    );

    let result = read_history(&handle, base, base + 2 * INTERVAL_MS).await;
    assert_eq!(result.points.len(), 2);
    assert_eq!(result.points[0].disks[0].capacity_sampled_at_unix_ms, None);
    assert_eq!(
        result.points[1].disks[0].capacity_sampled_at_unix_ms,
        Some(capacity_at)
    );
    assert_eq!(
        result.points[1].disks[0].total_bytes.average,
        Some(12_000.0)
    );
    handle.stop().await.expect("history worker stops");
}
