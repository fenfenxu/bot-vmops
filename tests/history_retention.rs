use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use bot_vm_ops::{
    history::{DAY_MS, HistoryConfig, HistoryHandle, HistoryPoint, HistoryQuery, MetricSummary},
    model::{SystemMetrics, unix_ms},
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::json;

const TIERS: [u64; 4] = [10_000, 60_000, 300_000, 3_600_000];
const TIER_KEEP_MS: [u64; 4] = [DAY_MS, 7 * DAY_MS, 30 * DAY_MS, 30 * DAY_MS];
const ROWS_PER_TIER: u64 = 512;

fn sample(sampled_at_unix_ms: u64) -> SystemMetrics {
    SystemMetrics {
        sampled_at_unix_ms,
        platform: std::env::consts::OS.into(),
        architecture: std::env::consts::ARCH.into(),
        scope: "visible_os".into(),
        uptime_seconds: 1,
        cpu_count: 2,
        cpu_percent: Some(10.0),
        memory_total_bytes: Some(1024),
        memory_used_bytes: Some(512),
        memory_available_bytes: Some(512),
        swap_total_bytes: Some(0),
        swap_used_bytes: Some(0),
        load_average: [0.1, 0.2, 0.3],
        disks_sampled_at_unix_ms: sampled_at_unix_ms,
        disks: Default::default(),
        networks: vec![],
    }
}

fn point(from: u64, to: u64) -> HistoryPoint {
    let metric = MetricSummary {
        average: Some(1.0),
        peak: Some(1.0),
        samples: 1,
    };
    HistoryPoint {
        from_unix_ms: from,
        to_unix_ms: to,
        samples: 1,
        cpu_percent: metric.clone(),
        memory_percent: metric.clone(),
        memory_used_bytes: metric.clone(),
        memory_total_bytes: metric.clone(),
        swap_percent: metric.clone(),
        swap_used_bytes: metric.clone(),
        swap_total_bytes: metric.clone(),
        load_average: std::array::from_fn(|_| metric.clone()),
        process_count: MetricSummary::default(),
        networks: Vec::new(),
        disks: Vec::new(),
        networks_truncated: false,
        disks_truncated: false,
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0)
}

fn database_observation(path: &Path) -> rusqlite::Result<serde_json::Value> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let page_count: i64 = connection.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let freelist_count: i64 =
        connection.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    let wal_path = PathBuf::from(format!("{}-wal", path.display()));
    Ok(json!({
        "database_bytes": file_len(path),
        "wal_bytes": file_len(&wal_path),
        "page_count": page_count,
        "freelist_count": freelist_count,
    }))
}

fn expired_rows(path: &Path, now: u64) -> rusqlite::Result<u64> {
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    TIERS
        .into_iter()
        .zip(TIER_KEEP_MS)
        .try_fold(0_u64, |total, (resolution, keep)| {
            let rows: i64 = connection.query_row(
                "SELECT count(*) FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms<?2",
                params![resolution as i64, now.saturating_sub(keep) as i64],
                |row| row.get(0),
            )?;
            Ok(total.saturating_add(rows as u64))
        })
}

#[tokio::test]
async fn cleanup_batches_yield_to_queries_and_writes_and_report_database_growth() {
    let temp = tempfile::tempdir().expect("temporary history directory");
    let path = temp.path().join("history.sqlite");
    let config = HistoryConfig {
        path: path.clone(),
        retention_days: 30,
    };

    // Initialize the schema through the service, then seed a bounded expired
    // fixture directly so the worker starts with a realistic cleanup backlog.
    HistoryHandle::start(config.clone())
        .await
        .expect("initialize history database")
        .stop()
        .await
        .expect("stop initializer");
    let fixed_now = unix_ms();
    let connection = Connection::open(&path).expect("open temporary history database");
    let transaction = connection
        .unchecked_transaction()
        .expect("begin seed transaction");
    let mut seeded_rows = 0_u64;
    for ((resolution, keep), tier_index) in TIERS.into_iter().zip(TIER_KEEP_MS).zip(0_u64..) {
        let oldest = fixed_now.saturating_sub(keep + 60 * DAY_MS);
        let base = oldest / resolution * resolution;
        for index in 0..ROWS_PER_TIER {
            let bucket = base + index * resolution;
            let value = point(bucket, bucket + resolution);
            transaction
                .execute(
                    "INSERT INTO system_history VALUES (?1,?2,?3)",
                    params![
                        resolution as i64,
                        bucket as i64,
                        serde_json::to_string(&value).unwrap()
                    ],
                )
                .unwrap_or_else(|error| panic!("seed tier {tier_index} row {index}: {error}"));
            seeded_rows += 1;
        }
    }
    transaction
        .commit()
        .expect("commit expired history fixture");
    drop(connection);
    let before = database_observation(&path).expect("measure seeded database");

    let handle = HistoryHandle::start(config)
        .await
        .expect("start bounded history worker");
    let service = handle.service.clone();
    let mut query_latencies_ms = Vec::new();
    let mut queries_completed = 0_u64;
    let mut observed_deleted_during_queries = 0_u64;
    let query_from = fixed_now.saturating_sub(60 * 60_000);

    for index in 0..32_u64 {
        let sample_time = fixed_now.saturating_sub((32 - index) * 10_000);
        service.record(&sample(sample_time));
        if index % 4 == 0 {
            let started = Instant::now();
            let result = service
                .query(HistoryQuery {
                    from: query_from,
                    to: fixed_now,
                    limit: 200,
                })
                .await
                .expect("query should progress while retention is pending");
            query_latencies_ms.push(started.elapsed().as_millis() as u64);
            queries_completed += 1;
            assert!(result.points.len() <= 200);
            let remaining = expired_rows(&path, fixed_now).expect("observe cleanup progress");
            observed_deleted_during_queries =
                observed_deleted_during_queries.max(seeded_rows.saturating_sub(remaining));
        }
    }

    let wait_deadline = Instant::now() + Duration::from_secs(10);
    let mut remaining_expired = expired_rows(&path, fixed_now).expect("count pending fixture rows");
    loop {
        if remaining_expired == 0 {
            break;
        }
        assert!(
            Instant::now() < wait_deadline,
            "bounded cleanup left {remaining_expired} expired rows"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
        remaining_expired = expired_rows(&path, fixed_now).expect("observe cleanup progress");
    }

    let persisted = service
        .query(HistoryQuery {
            from: fixed_now.saturating_sub(10 * 60_000),
            to: fixed_now,
            limit: 100,
        })
        .await
        .expect("query must remain available after cleanup");
    let persisted_samples = persisted
        .points
        .iter()
        .map(|value| value.samples)
        .sum::<u32>();
    let after = database_observation(&path).expect("measure cleaned database");
    let remaining_expired = expired_rows(&path, fixed_now).expect("verify expired rows removed");
    assert!(queries_completed >= 8);
    assert!(observed_deleted_during_queries > 0);
    assert_eq!(remaining_expired, 0);
    assert_eq!(persisted_samples, 32, "all collector writes must persist");
    assert!(
        query_latencies_ms.iter().copied().max().unwrap_or(0) < 1_500,
        "query exceeded the 1.5 second responsiveness bound: {query_latencies_ms:?}"
    );

    let report = json!({
        "platform": std::env::consts::OS,
        "architecture": std::env::consts::ARCH,
        "fixed_now_unix_ms": fixed_now,
        "seeded_expired_rows": seeded_rows,
        "batch_row_cap": 256,
        "expired_rows_deleted": seeded_rows.saturating_sub(remaining_expired),
        "remaining_expired_rows": remaining_expired,
        "max_progress_observed_during_queries": observed_deleted_during_queries,
        "queries_completed": queries_completed,
        "persisted_collector_samples": persisted_samples,
        "query_latencies_ms": query_latencies_ms,
        "max_query_latency_ms": query_latencies_ms.iter().copied().max().unwrap_or(0),
        "database_before": before,
        "database_after": after,
        "limits": {
            "cleanup_round_rows": "at most 64 rows per tier, 256 total",
            "vacuum_pages_per_round": 64,
            "sqlite_busy_wait_ms": 100,
            "sql_operation_budget_ms": 200,
            "query_acceptance_bound_ms": 1500,
            "wal_autocheckpoint_pages": 256,
            "journal_size_limit_bytes": 4194304,
        },
        "database_settings_note": "SQLite journal_size_limit and wal_autocheckpoint are connection-local PRAGMAs; their effective worker values are the configured limits above. File and page counts were measured from a read-only observer connection.",
        "scope_note": "Temporary SQLite workload on the current host; this is not Linux or 24-hour stability evidence.",
    });
    println!(
        "H05_RETENTION_OBSERVATION={}",
        serde_json::to_string(&report).unwrap()
    );
    if let Some(report_path) = std::env::var_os("BOT_VM_OPS_H05_REPORT") {
        let report_path = PathBuf::from(report_path);
        fs::create_dir_all(report_path.parent().unwrap_or(Path::new(".")))
            .expect("create report directory");
        fs::write(
            report_path,
            serde_json::to_vec_pretty(&report).expect("serialize observation report"),
        )
        .expect("write observation report");
    }

    handle.stop().await.expect("stop history worker");
}
