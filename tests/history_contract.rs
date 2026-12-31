use std::time::Duration;

use bot_vm_ops::{
    history::{HistoryConfig, HistoryHandle, HistoryQuery},
    model::{SystemMetrics, unix_ms},
};
use rusqlite::{Connection, OpenFlags};

const INTERVAL_MS: u64 = 10_000;
const APPLICATION_ID: i64 = 0x42564f50;
const GIB: u64 = 1024 * 1024 * 1024;

fn sample(sampled_at_unix_ms: u64) -> SystemMetrics {
    SystemMetrics {
        sampled_at_unix_ms,
        platform: "test".into(),
        architecture: "test".into(),
        scope: "visible_os".into(),
        uptime_seconds: 1,
        cpu_count: 4,
        cpu_percent: Some(37.5),
        memory_total_bytes: Some(8 * GIB),
        memory_used_bytes: Some(3 * GIB),
        memory_available_bytes: Some(5 * GIB),
        swap_total_bytes: Some(4 * GIB),
        swap_used_bytes: Some(2 * GIB),
        load_average: [0.25, 0.5, 0.75],
        disks_sampled_at_unix_ms: sampled_at_unix_ms,
        disks: Default::default(),
        networks: vec![],
    }
}

async fn query_with_timeout(
    handle: &HistoryHandle,
    query: HistoryQuery,
) -> bot_vm_ops::history::HistoryResult {
    tokio::time::timeout(Duration::from_secs(5), handle.service.query(query))
        .await
        .expect("history query exceeded 5 seconds")
        .expect("history query failed")
}

fn assert_metrics(point: &bot_vm_ops::history::HistoryPoint) {
    assert_eq!(point.samples, 1);
    assert_eq!(point.cpu_percent.average, Some(37.5));
    assert_eq!(point.cpu_percent.peak, Some(37.5));
    assert_eq!(point.memory_percent.average, Some(37.5));
    assert_eq!(point.memory_used_bytes.average, Some((3 * GIB) as f64));
    assert_eq!(point.memory_total_bytes.average, Some((8 * GIB) as f64));
    assert_eq!(point.swap_percent.average, Some(50.0));
    assert_eq!(point.swap_used_bytes.average, Some((2 * GIB) as f64));
    assert_eq!(point.swap_total_bytes.average, Some((4 * GIB) as f64));
    assert_eq!(
        [
            point.load_average[0].average,
            point.load_average[1].average,
            point.load_average[2].average,
        ],
        [Some(0.25), Some(0.5), Some(0.75)]
    );
}

#[tokio::test]
async fn schema_and_system_metric_contract_survive_refresh_and_service_restart() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let temp = tempfile::tempdir().expect("temporary history directory");
        let path = temp.path().join("history.sqlite");
        let config = HistoryConfig {
            path: path.clone(),
            retention_days: 30,
        };
        let sampled_at = unix_ms().saturating_sub(30_000);
        let sample = sample(sampled_at);
        let query = HistoryQuery {
            from: sampled_at.saturating_sub(INTERVAL_MS),
            to: unix_ms(),
            limit: 100,
        };

        let first =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config.clone()))
                .await
                .expect("history worker startup exceeded 5 seconds")
                .expect("history worker startup failed");
        first.service.record(&sample);
        first.service.record(&sample);

        let initial = query_with_timeout(&first, query.clone()).await;
        assert_eq!(initial.points.len(), 1);
        assert_metrics(&initial.points[0]);
        let refreshed = query_with_timeout(&first, query.clone()).await;
        assert_eq!(
            serde_json::to_value(&refreshed).unwrap(),
            serde_json::to_value(&initial).unwrap(),
            "refreshing a fixed range must not duplicate or change samples"
        );

        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open temporary history database read-only");
        let application_id: i64 = connection
            .query_row("PRAGMA application_id", [], |row| row.get(0))
            .unwrap();
        let user_version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        let table: String = connection
            .query_row(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='system_history'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(application_id, APPLICATION_ID);
        assert_eq!(user_version, 4);
        assert_eq!(table, "system_history");
        let schema: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='system_history'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(schema.contains("json_valid(data)"));
        drop(connection);

        tokio::time::timeout(Duration::from_secs(5), first.stop())
            .await
            .expect("history worker shutdown exceeded 5 seconds")
            .expect("history worker shutdown failed");

        let reopened = tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config))
            .await
            .expect("reopened history worker startup exceeded 5 seconds")
            .expect("reopened history worker startup failed");
        reopened.service.record(&sample);
        let restored = query_with_timeout(&reopened, query).await;
        assert_eq!(restored.points.len(), 1);
        assert_metrics(&restored.points[0]);
        assert_eq!(restored.points[0].samples, initial.points[0].samples);
        tokio::time::timeout(Duration::from_secs(5), reopened.stop())
            .await
            .expect("reopened history worker shutdown exceeded 5 seconds")
            .expect("reopened history worker shutdown failed");

        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open restarted history database read-only");
        let user_version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        assert_eq!(user_version, 4);
    })
    .await
    .expect("history contract exceeded 20 seconds");
}
