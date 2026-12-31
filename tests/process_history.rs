use std::{collections::HashMap, sync::Arc, time::Instant};

use bot_vm_ops::{
    history::{
        HistoryConfig, HistoryError, HistoryHandle, PROCESS_HISTORY_INTERVAL_MS,
        PROCESS_HISTORY_RETENTION_DAYS, PROCESS_HISTORY_TOP_N, ProcessHistoryQuery,
    },
    model::{ProcessIdentity, ProcessMetrics, Snapshot, SystemMetrics, unix_ms},
};

fn process(pid: u32, start_time_unix_seconds: u64, rss_bytes: u64) -> ProcessMetrics {
    ProcessMetrics {
        pid,
        parent_pid: Some(1),
        start_time_unix_seconds,
        name: format!("worker-{pid}"),
        command_hint: None,
        exe_path: None,
        cwd: None,
        status: "sleeping".into(),
        cpu_percent: Some(2.5),
        rss_bytes,
        virtual_memory_bytes: rss_bytes.saturating_mul(2),
        user_id: Some("1000".into()),
    }
}

fn ranked(mut processes: Vec<ProcessMetrics>) -> Vec<ProcessMetrics> {
    processes.sort_unstable_by(|left, right| {
        right
            .rss_bytes
            .cmp(&left.rss_bytes)
            .then(left.pid.cmp(&right.pid))
    });
    processes
}

fn snapshot(sampled_at_unix_ms: u64, processes: Vec<ProcessMetrics>) -> Snapshot {
    Snapshot {
        collected_at: Instant::now(),
        system: SystemMetrics {
            sampled_at_unix_ms,
            platform: "test".into(),
            architecture: "test".into(),
            scope: "visible_os".into(),
            uptime_seconds: 1,
            cpu_count: 4,
            cpu_percent: Some(5.0),
            memory_total_bytes: Some(1024),
            memory_used_bytes: Some(512),
            memory_available_bytes: Some(512),
            swap_total_bytes: Some(0),
            swap_used_bytes: Some(0),
            load_average: [0.25, 0.5, 0.75],
            disks_sampled_at_unix_ms: sampled_at_unix_ms,
            disks: Arc::new(Vec::new()),
            networks: Vec::new(),
        },
        processes_sampled_at_unix_ms: sampled_at_unix_ms,
        processes_total: processes.len(),
        processes: Arc::new(processes),
        process_threads: Arc::new(HashMap::new()),
        bot_samples: Arc::new(Vec::new()),
        main_desktop: None,
    }
}

fn query(
    from: u64,
    to: u64,
    identity: Option<ProcessIdentity>,
    limit: usize,
) -> ProcessHistoryQuery {
    ProcessHistoryQuery {
        from,
        to,
        limit,
        identity,
    }
}

fn aligned_base() -> u64 {
    unix_ms().saturating_sub(180_000) / PROCESS_HISTORY_INTERVAL_MS * PROCESS_HISTORY_INTERVAL_MS
}

#[tokio::test]
async fn pid_reuse_and_top_n_batches_are_isolated_and_bounded() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let handle = HistoryHandle::start(HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    })
    .await
    .expect("temporary history worker starts");
    let base = aligned_base();

    let first = ranked(
        (1..=11)
            .map(|pid| process(pid, 1000 + u64::from(pid), 20_000 - u64::from(pid)))
            .chain([process(77, 7000, 30_000)])
            .collect(),
    );
    let first_snapshot = snapshot(base + 1_000, first);
    for _ in 0..4 {
        handle.service.record_snapshot(&first_snapshot);
    }

    let second = ranked(
        (1..=11)
            .map(|pid| process(pid, 1000 + u64::from(pid), 20_000 - u64::from(pid)))
            .chain([process(77, 8000, 40_000)])
            .collect(),
    );
    handle
        .service
        .record_snapshot(&snapshot(base + 31_000, second));

    let all = handle
        .service
        .query_processes(query(base, base + 70_000, None, 100))
        .await
        .expect("read process history");
    assert_eq!(all.top_n, PROCESS_HISTORY_TOP_N);
    assert_eq!(all.sample_interval_ms, PROCESS_HISTORY_INTERVAL_MS);
    assert_eq!(all.retention_days, PROCESS_HISTORY_RETENTION_DAYS);
    assert_eq!(all.records.len(), PROCESS_HISTORY_TOP_N * 2);
    assert!(
        all.records
            .iter()
            .all(|record| record.process.rss_bytes > 0)
    );
    for bucket in [base, base + PROCESS_HISTORY_INTERVAL_MS] {
        assert_eq!(
            all.records
                .iter()
                .filter(|record| record.bucket_unix_ms == bucket)
                .count(),
            PROCESS_HISTORY_TOP_N,
            "each admitted bucket must contain at most Top N rows"
        );
    }

    let reused_pid = all
        .records
        .iter()
        .filter(|record| record.process.pid == 77)
        .map(|record| record.process.identity())
        .collect::<Vec<_>>();
    assert_eq!(reused_pid.len(), 2);
    assert_ne!(reused_pid[0], reused_pid[1]);
    assert_eq!(reused_pid[0].pid, reused_pid[1].pid);
    let first_process = all
        .records
        .iter()
        .find(|record| record.process.pid == 77 && record.process.start_time_unix_seconds == 7000)
        .expect("first process instance is retained");
    assert_eq!(first_process.process.name, "worker-77");
    assert_eq!(first_process.process.parent_pid, Some(1));
    assert_eq!(first_process.process.status, "sleeping");
    assert_eq!(first_process.process.cpu_percent, Some(2.5));
    assert_eq!(first_process.process.rss_bytes, 30_000);
    assert_eq!(first_process.process.virtual_memory_bytes, 60_000);
    assert_eq!(first_process.process.user_id.as_deref(), Some("1000"));

    let oversized = handle
        .service
        .query_processes(query(base, base + 70_000, None, 10))
        .await;
    assert!(matches!(oversized, Err(HistoryError::Unavailable)));

    let filtered = handle
        .service
        .query_processes(query(
            base,
            base + 70_000,
            Some(ProcessIdentity {
                pid: 77,
                start_time_unix_seconds: 7000,
            }),
            10,
        ))
        .await
        .expect("filter by process identity");
    assert_eq!(filtered.records.len(), 1);
    assert_eq!(filtered.records[0].process.rss_bytes, 30_000);
    handle.stop().await.expect("history worker stops cleanly");

    let restarted = HistoryHandle::start(HistoryConfig {
        path,
        retention_days: 30,
    })
    .await
    .expect("history worker restarts");
    let replacement = ranked(
        (201..=212)
            .map(|pid| process(pid, 20_000 + u64::from(pid), 50_000 - u64::from(pid)))
            .collect(),
    );
    restarted
        .service
        .record_snapshot(&snapshot(base + 33_000, replacement));
    let after_restart = restarted
        .service
        .query_processes(query(base, base + 70_000, None, 100))
        .await
        .expect("read restarted process history");
    assert_eq!(after_restart.records.len(), PROCESS_HISTORY_TOP_N * 2);
    let replacement_bucket = after_restart
        .records
        .iter()
        .filter(|record| record.bucket_unix_ms == base + PROCESS_HISTORY_INTERVAL_MS)
        .collect::<Vec<_>>();
    assert_eq!(replacement_bucket.len(), PROCESS_HISTORY_TOP_N);
    assert!(
        replacement_bucket
            .iter()
            .all(|record| record.process.pid >= 201)
    );
    restarted
        .stop()
        .await
        .expect("restarted history worker stops cleanly");
}

#[tokio::test]
async fn growing_process_enters_top_n_after_low_frequency_discovery() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let handle = HistoryHandle::start(HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    })
    .await
    .expect("temporary history worker starts");
    let base = aligned_base();

    for (index, target_rss) in [500, 6000, 15_000].into_iter().enumerate() {
        let sampled_at = base + 1_000 + index as u64 * PROCESS_HISTORY_INTERVAL_MS;
        let processes = (1..=10)
            .map(|pid| process(pid, 1000 + u64::from(pid), 1000 * u64::from(pid)))
            .chain([process(99, 9000, target_rss)])
            .collect();
        handle
            .service
            .record_snapshot(&snapshot(sampled_at, ranked(processes)));
    }

    let result = handle
        .service
        .query_processes(query(base, base + 110_000, None, 100))
        .await
        .expect("read process history");
    let target = result
        .records
        .iter()
        .filter(|record| record.process.pid == 99)
        .collect::<Vec<_>>();
    assert_eq!(target.len(), 2);
    assert!(target.iter().all(|record| record.bucket_unix_ms > base));
    assert_eq!(target[0].process.rss_bytes, 6000);
    assert_eq!(target[1].process.rss_bytes, 15_000);
    handle.stop().await.expect("history worker stops cleanly");
}

#[tokio::test]
async fn process_history_retention_cleans_expired_rows_in_bounded_batches() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let config = HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    };
    HistoryHandle::start(config.clone())
        .await
        .expect("initialize temporary database")
        .stop()
        .await
        .expect("close initialized history worker");

    let now = unix_ms();
    let expired_bucket = now
        .saturating_sub(u64::from(PROCESS_HISTORY_RETENTION_DAYS + 1) * 86_400_000)
        / PROCESS_HISTORY_INTERVAL_MS
        * PROCESS_HISTORY_INTERVAL_MS;
    let connection = rusqlite::Connection::open(&path).expect("open temporary history database");
    connection
        .execute(
            "INSERT INTO process_history (
                bucket_unix_ms, sampled_at_unix_ms, pid, start_time_unix_seconds,
                parent_pid, name, status, cpu_percent, rss_bytes, virtual_memory_bytes, user_id
            ) VALUES (?1, ?1, 77, 7000, NULL, 'expired', 'sleeping', NULL, 1, 2, NULL)",
            [expired_bucket as i64],
        )
        .expect("insert expired fixture row");
    drop(connection);

    let handle = HistoryHandle::start(config)
        .await
        .expect("reopen temporary history worker");
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    handle.stop().await.expect("history cleanup worker stops");

    let connection = rusqlite::Connection::open(&path).expect("reopen temporary database");
    let remaining: i64 = connection
        .query_row(
            "SELECT count(*) FROM process_history WHERE bucket_unix_ms=?1",
            [expired_bucket as i64],
            |row| row.get(0),
        )
        .expect("count expired process rows");
    assert_eq!(remaining, 0);

    let mut too_many = query(now.saturating_sub(1000), now, None, 2001);
    assert_eq!(
        too_many.validate(now),
        Err("limit must be between 1 and 2000")
    );
    too_many.limit = 2000;
    assert!(too_many.validate(now).is_ok());
}
