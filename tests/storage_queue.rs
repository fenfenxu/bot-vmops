use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use bot_vm_ops::{
    history::{HistoryConfig, HistoryError, HistoryHandle, HistoryQuery},
    model::{SystemMetrics, unix_ms},
};
use rusqlite::Connection;

const INTERVAL_MS: u64 = 10_000;

fn config(path: &std::path::Path) -> HistoryConfig {
    HistoryConfig {
        path: path.to_path_buf(),
        retention_days: 30,
    }
}

fn sample(sampled_at_unix_ms: u64) -> SystemMetrics {
    SystemMetrics {
        sampled_at_unix_ms,
        platform: "test".into(),
        architecture: "test".into(),
        scope: "visible_os".into(),
        uptime_seconds: 1,
        cpu_count: 2,
        cpu_percent: Some(25.0),
        memory_total_bytes: Some(1_000),
        memory_used_bytes: Some(250),
        memory_available_bytes: Some(750),
        swap_total_bytes: Some(0),
        swap_used_bytes: Some(0),
        load_average: [0.1, 0.2, 0.3],
        disks_sampled_at_unix_ms: sampled_at_unix_ms,
        disks: Arc::new(vec![]),
        networks: vec![],
    }
}

fn query(now: u64) -> HistoryQuery {
    HistoryQuery {
        from: now.saturating_sub(60_000),
        to: now,
        limit: 100,
    }
}

fn lock_writer(path: &std::path::Path) -> Connection {
    let connection = Connection::open(path).expect("open temporary database lock fixture");
    connection
        .execute_batch("BEGIN IMMEDIATE")
        .expect("hold a temporary SQLite writer lock");
    connection
}

#[tokio::test]
async fn slow_sqlite_writer_bounds_queue_and_exposes_drop_and_query_rejection_counts() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.sqlite");
    let handle = HistoryHandle::start(config(&path)).await.unwrap();
    let service = handle.service.clone();
    let blocker = lock_writer(&path);
    let now = unix_ms();
    let base = now.saturating_sub(300 * INTERVAL_MS);

    for index in 0..256_u64 {
        service.record(&sample(base + index * INTERVAL_MS));
    }
    let dropped_while_locked = service.dropped_samples();
    assert!(
        dropped_while_locked > 0,
        "a writer locked for the SQLite busy timeout must fill the fixed-capacity queue"
    );

    let request = query(now);
    let responses = tokio::join!(
        service.query(request.clone()),
        service.query(request.clone()),
        service.query(request.clone()),
        service.query(request.clone()),
        service.query(request),
    );
    for result in [
        responses.0,
        responses.1,
        responses.2,
        responses.3,
        responses.4,
    ] {
        assert!(matches!(result, Err(HistoryError::Busy)));
    }
    assert_eq!(service.rejected_queries(), 5);

    blocker.execute_batch("ROLLBACK").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let recovered = loop {
        match service.query(query(unix_ms())).await {
            Ok(result) => break result,
            Err(HistoryError::Busy | HistoryError::Unavailable) => {
                assert!(
                    Instant::now() < deadline,
                    "history query did not recover after unlock"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    };
    assert!(recovered.dropped_samples >= dropped_while_locked);
    handle.stop().await.unwrap();
}

#[tokio::test]
async fn failed_sqlite_write_makes_queued_query_unavailable_instead_of_empty() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.sqlite");
    let handle = HistoryHandle::start(config(&path)).await.unwrap();
    let service = handle.service.clone();
    let injector = Connection::open(&path).unwrap();
    injector
        .execute_batch(
            "CREATE TRIGGER reject_history_insert BEFORE INSERT ON system_history
             BEGIN SELECT RAISE(ABORT, 'injected storage failure'); END;",
        )
        .unwrap();

    let now = unix_ms();
    service.record(&sample(now.saturating_sub(20_000)));
    let result = tokio::time::timeout(Duration::from_secs(2), service.query(query(now)))
        .await
        .expect("query must complete within its response budget");
    assert!(
        matches!(result, Err(HistoryError::Unavailable)),
        "a failed write must not be reported as a successful empty result: {result:?}"
    );
    assert_eq!(service.dropped_samples(), 1);
    assert_eq!(service.rejected_queries(), 1);

    drop(injector);
    handle.stop().await.unwrap();
}

#[tokio::test]
async fn stop_bounds_shutdown_and_reports_accepted_samples_that_cannot_be_drained() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history.sqlite");
    let handle = HistoryHandle::start(config(&path)).await.unwrap();
    let service = handle.service.clone();
    let blocker = lock_writer(&path);
    let now = unix_ms();
    let base = now.saturating_sub(200 * INTERVAL_MS);
    for index in 0..256_u64 {
        service.record(&sample(base + index * INTERVAL_MS));
    }
    let rejected_before_stop = service.dropped_samples();
    assert!(rejected_before_stop > 0);

    let started = Instant::now();
    let result = tokio::time::timeout(Duration::from_secs(5), handle.stop())
        .await
        .expect("stop must respect its declared three-second upper bound");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert!(
        result.is_err(),
        "shutdown must report accepted samples that hit the drain deadline"
    );
    assert!(
        service.dropped_samples() > rejected_before_stop,
        "unwritten accepted samples must be included in the loss counter"
    );

    assert!(matches!(
        service.query(query(unix_ms())).await,
        Err(HistoryError::Unavailable)
    ));
    assert_eq!(service.rejected_queries(), 1);
    drop(blocker);
}
