use std::{path::Path, sync::Arc, time::Duration};

use bot_vm_ops::{
    history::{HistoryConfig, HistoryHandle, HistoryQuery},
    model::unix_ms,
};
use rusqlite::{Connection, ErrorCode, OpenFlags, params};
use tokio::sync::Barrier;

const APPLICATION_ID: i64 = 0x42564f50;
const V1: i64 = 1;
const V4: i64 = 4;
const INTERVAL_MS: u64 = 10_000;
const HOUR_MS: u64 = 3_600_000;
const FINAL_PAGE_LIMIT: i64 = 65_536;
const LARGE_ROW_COUNT: u64 = 8_500;

fn metric(value: f64) -> serde_json::Value {
    serde_json::json!({"average": value, "peak": value, "samples": 1})
}

fn legacy_point(bucket: u64) -> String {
    serde_json::json!({
        "from_unix_ms": bucket,
        "to_unix_ms": bucket + INTERVAL_MS,
        "samples": 1,
        "cpu_percent": metric(37.5),
        "memory_percent": metric(37.5),
        "memory_used_bytes": metric(3.0),
        "memory_total_bytes": metric(8.0),
        "swap_percent": metric(50.0),
        "swap_used_bytes": metric(2.0),
        "swap_total_bytes": metric(4.0),
        "load_average": [metric(0.25), metric(0.5), metric(0.75)]
    })
    .to_string()
}

fn create_v1_database(path: &Path, rows: &[(u64, String)]) {
    let connection = Connection::open(path).expect("create v1 database");
    connection
        .execute_batch(
            "CREATE TABLE system_history (
                resolution_ms INTEGER NOT NULL,
                bucket_unix_ms INTEGER NOT NULL,
                data TEXT NOT NULL CHECK(length(data)<=16384),
                PRIMARY KEY(resolution_ms, bucket_unix_ms)
            ) WITHOUT ROWID;",
        )
        .expect("create v1 schema");
    connection
        .pragma_update(None, "application_id", APPLICATION_ID)
        .expect("set v1 application id");
    connection
        .pragma_update(None, "user_version", V1)
        .expect("set v1 user version");
    for (bucket, data) in rows {
        connection
            .execute(
                "INSERT INTO system_history VALUES (?1, ?2, ?3)",
                params![INTERVAL_MS as i64, *bucket as i64, data],
            )
            .expect("seed v1 row");
    }
    drop(connection);
    restrict_permissions(path);
}

fn padded_legacy_point(bucket: u64) -> String {
    let mut value = serde_json::json!({
        "from_unix_ms": bucket,
        "to_unix_ms": bucket + HOUR_MS,
        "samples": 1,
        "cpu_percent": metric(37.5),
        "memory_percent": metric(37.5),
        "memory_used_bytes": metric(3.0),
        "memory_total_bytes": metric(8.0),
        "swap_percent": metric(50.0),
        "swap_used_bytes": metric(2.0),
        "swap_total_bytes": metric(4.0),
        "load_average": [metric(0.25), metric(0.5), metric(0.75)],
        "padding": "x".repeat(15_000)
    })
    .to_string();
    assert!(value.len() < 16_384);
    value.push_str(&" ".repeat(16_384 - value.len()));
    assert_eq!(value.len(), 16_384);
    value
}

fn create_large_v1_database(path: &Path) -> (u64, i64) {
    let mut connection = Connection::open(path).expect("create large v1 database");
    connection
        .execute_batch(
            "PRAGMA page_size=4096;
            PRAGMA auto_vacuum=INCREMENTAL;
            CREATE TABLE system_history (
                resolution_ms INTEGER NOT NULL,
                bucket_unix_ms INTEGER NOT NULL,
                data TEXT NOT NULL CHECK(length(data)<=16384),
                PRIMARY KEY(resolution_ms, bucket_unix_ms)
            ) WITHOUT ROWID;",
        )
        .expect("create large v1 schema");
    connection
        .pragma_update(None, "application_id", APPLICATION_ID)
        .expect("set v1 application id");
    connection
        .pragma_update(None, "user_version", V1)
        .expect("set v1 user version");

    let base = (unix_ms().saturating_sub(364 * bot_vm_ops::history::DAY_MS) / HOUR_MS) * HOUR_MS;
    let transaction = connection.transaction().expect("begin fixture insert");
    {
        let mut statement = transaction
            .prepare("INSERT INTO system_history VALUES (?1, ?2, ?3)")
            .expect("prepare fixture insert");
        for index in 0..LARGE_ROW_COUNT {
            let bucket = base + index * HOUR_MS;
            statement
                .execute(params![
                    HOUR_MS as i64,
                    bucket as i64,
                    padded_legacy_point(bucket)
                ])
                .expect("insert large v1 row");
        }
    }
    transaction.commit().expect("commit large v1 rows");
    connection
        .pragma_update(None, "max_page_count", FINAL_PAGE_LIMIT)
        .expect("set v1 permanent page cap");
    let page_count: i64 = connection
        .query_row("PRAGMA page_count", [], |row| row.get(0))
        .expect("read large v1 page count");
    let auto_vacuum: i64 = connection
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .expect("read large v1 auto-vacuum mode");
    assert!(page_count > FINAL_PAGE_LIMIT / 2, "{page_count} pages");
    assert!(page_count <= FINAL_PAGE_LIMIT, "{page_count} pages");
    assert_eq!(auto_vacuum, 2);
    drop(connection);
    restrict_permissions(path);
    (base, page_count)
}

fn restrict_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .expect("restrict temporary SQLite file permissions");
}

fn config(path: &Path) -> HistoryConfig {
    HistoryConfig {
        path: path.to_path_buf(),
        retention_days: 30,
    }
}

fn query(bucket: u64) -> HistoryQuery {
    HistoryQuery {
        from: bucket,
        to: bucket + INTERVAL_MS,
        limit: 10,
    }
}

async fn assert_legacy_point(handle: &HistoryHandle, bucket: u64) {
    let result = tokio::time::timeout(Duration::from_secs(5), handle.service.query(query(bucket)))
        .await
        .expect("migration query exceeded 5 seconds")
        .expect("migrated v1 row must remain queryable");
    assert_eq!(result.points.len(), 1);
    let point = &result.points[0];
    assert_eq!(point.from_unix_ms, bucket);
    assert_eq!(point.samples, 1);
    assert_eq!(point.cpu_percent.average, Some(37.5));
    assert_eq!(point.memory_used_bytes.average, Some(3.0));
    assert_eq!(point.swap_percent.average, Some(50.0));
    assert_eq!(point.load_average[2].average, Some(0.75));
}

fn schema_version(path: &Path) -> (i64, i64) {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .expect("open migration database read-only");
    let application_id = connection
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .expect("read application id");
    let user_version = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user version");
    (application_id, user_version)
}

#[tokio::test]
async fn upgrades_v1_rows_and_reopening_v3_is_idempotent() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let temp = tempfile::tempdir().expect("temporary database directory");
        let path = temp.path().join("history.sqlite");
        let bucket = unix_ms().saturating_sub(30_000) / INTERVAL_MS * INTERVAL_MS;
        create_v1_database(&path, &[(bucket, legacy_point(bucket))]);

        let first =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config(&path)))
                .await
                .expect("first database open exceeded 5 seconds")
                .expect("v1 database should migrate");
        assert_eq!(schema_version(&path), (APPLICATION_ID, V4));
        assert_legacy_point(&first, bucket).await;
        first.stop().await.expect("stop first worker");

        let reopened =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config(&path)))
                .await
                .expect("reopen exceeded 5 seconds")
                .expect("v2 database should open without a second migration");
        assert_eq!(schema_version(&path), (APPLICATION_ID, V4));
        assert_legacy_point(&reopened, bucket).await;
        reopened.stop().await.expect("stop reopened worker");

        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open migrated database read-only");
        let rows: i64 = connection
            .query_row("SELECT count(*) FROM system_history", [], |row| row.get(0))
            .expect("count migrated rows");
        let temporary_tables: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='system_history_v2'",
                [],
                |row| row.get(0),
            )
            .expect("check migration scratch table");
        assert_eq!(rows, 1);
        assert_eq!(temporary_tables, 0);
    })
    .await
    .expect("v1 upgrade and reopen exceeded 20 seconds");
}

#[tokio::test]
async fn invalid_v1_payload_rolls_back_schema_copy_and_version() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let temp = tempfile::tempdir().expect("temporary database directory");
        let path = temp.path().join("history.sqlite");
        let bucket = unix_ms().saturating_sub(30_000) / INTERVAL_MS * INTERVAL_MS;
        create_v1_database(&path, &[(bucket, "not-json".to_owned())]);

        let error =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config(&path)))
                .await
                .expect("failed migration exceeded 5 seconds")
                .err()
                .expect("malformed v1 JSON must fail the v2 constraint");
        assert!(
            error.to_string().contains("CHECK constraint failed"),
            "{error:#}"
        );

        assert_eq!(schema_version(&path), (APPLICATION_ID, V1));
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open rolled-back database read-only");
        let original_row: String = connection
            .query_row(
                "SELECT data FROM system_history WHERE resolution_ms=?1 AND bucket_unix_ms=?2",
                params![INTERVAL_MS as i64, bucket as i64],
                |row| row.get(0),
            )
            .expect("original v1 row remains");
        let scratch_table: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='system_history_v2'",
                [],
                |row| row.get(0),
            )
            .expect("check rolled-back scratch table");
        let schema: String = connection
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type='table' AND name='system_history'",
                [],
                |row| row.get(0),
            )
            .expect("original v1 table remains");
        assert_eq!(original_row, "not-json");
        assert_eq!(scratch_table, 0);
        assert!(!schema.contains("json_valid"));
    })
    .await
    .expect("migration rollback check exceeded 10 seconds");
}

#[tokio::test]
async fn large_v1_copy_uses_bounded_headroom_and_restores_page_cap() {
    tokio::time::timeout(Duration::from_secs(90), async {
        let temp = tempfile::tempdir().expect("temporary database directory");
        let path = temp.path().join("history.sqlite");
        let (base, source_pages) = create_large_v1_database(&path);

        // Characterize the old 65,536-page limit: the same table rebuild cannot
        // coexist with a valid v1 database that already uses more than half that cap.
        let mut connection = Connection::open(&path).expect("open large v1 fixture");
        connection
            .execute_batch("PRAGMA journal_mode=WAL;")
            .expect("enable WAL as the service does");
        connection
            .pragma_update(None, "max_page_count", FINAL_PAGE_LIMIT)
            .expect("apply the old permanent cap");
        let transaction = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .expect("begin old-cap migration attempt");
        let old_attempt = transaction.execute_batch(
            "CREATE TABLE system_history_v2 (
                resolution_ms INTEGER NOT NULL,
                bucket_unix_ms INTEGER NOT NULL,
                data TEXT NOT NULL CHECK(length(data)<=16384 AND json_valid(data)),
                PRIMARY KEY(resolution_ms, bucket_unix_ms)
            ) WITHOUT ROWID;
            INSERT INTO system_history_v2 (resolution_ms, bucket_unix_ms, data)
                SELECT resolution_ms, bucket_unix_ms, data FROM system_history;",
        );
        assert!(
            matches!(
                old_attempt,
                Err(rusqlite::Error::SqliteFailure(ref failure, _))
                    if failure.code == ErrorCode::DiskFull
            ),
            "old permanent cap should fail while the v1 and replacement tables coexist: {old_attempt:?}"
        );
        drop(transaction);
        drop(connection);

        assert_eq!(schema_version(&path), (APPLICATION_ID, V1));
        let handle = tokio::time::timeout(
            Duration::from_secs(60),
            HistoryHandle::start(HistoryConfig {
                path: path.clone(),
                retention_days: 365,
            }),
        )
        .await
        .expect("large v1 migration exceeded 60 seconds")
        .expect("bounded migration headroom should upgrade the large v1 database");
        handle.stop().await.expect("stop large migration worker");

        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open large v3 database read-only");
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("read migrated version");
        let page_count: i64 = connection
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .expect("read compacted page count");
        let rows: i64 = connection
            .query_row("SELECT count(*) FROM system_history", [], |row| row.get(0))
            .expect("count migrated history rows");
        assert_eq!(version, V4);
        assert_eq!(rows, LARGE_ROW_COUNT as i64);
        assert!(source_pages > FINAL_PAGE_LIMIT / 2);
        assert!(page_count <= FINAL_PAGE_LIMIT);
        assert_eq!(schema_version(&path), (APPLICATION_ID, V4));
        let _ = base;
    })
    .await
    .expect("large v1 migration regression exceeded 90 seconds");
}

#[tokio::test]
async fn future_schema_version_is_rejected_without_changes() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let temp = tempfile::tempdir().expect("temporary database directory");
        let path = temp.path().join("history.sqlite");
        let connection = Connection::open(&path).expect("create future database");
        connection
            .execute_batch("CREATE TABLE future_feature (value TEXT NOT NULL);")
            .expect("create future feature table");
        connection
            .execute("INSERT INTO future_feature VALUES ('preserve-me')", [])
            .expect("seed future feature");
        connection
            .pragma_update(None, "application_id", APPLICATION_ID)
            .expect("set application id");
        connection
            .pragma_update(None, "user_version", 99)
            .expect("set future version");
        drop(connection);
        restrict_permissions(&path);

        let error =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config(&path)))
                .await
                .expect("future version check exceeded 5 seconds")
                .err()
                .expect("future schema must be rejected");
        assert!(
            error
                .to_string()
                .contains("unsupported history database schema")
        );
        assert_eq!(schema_version(&path), (APPLICATION_ID, 99));
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open rejected database read-only");
        let value: String = connection
            .query_row("SELECT value FROM future_feature", [], |row| row.get(0))
            .expect("future schema data remains untouched");
        assert_eq!(value, "preserve-me");
    })
    .await
    .expect("future schema check exceeded 10 seconds");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_v1_opens_leave_one_complete_migration() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let temp = tempfile::tempdir().expect("temporary database directory");
        let path = temp.path().join("history.sqlite");
        let bucket = unix_ms().saturating_sub(30_000) / INTERVAL_MS * INTERVAL_MS;
        create_v1_database(&path, &[(bucket, legacy_point(bucket))]);

        let barrier = Arc::new(Barrier::new(3));
        let left_barrier = barrier.clone();
        let left_path = path.clone();
        let left = tokio::spawn(async move {
            left_barrier.wait().await;
            HistoryHandle::start(config(&left_path)).await
        });
        let right_barrier = barrier.clone();
        let right_path = path.clone();
        let right = tokio::spawn(async move {
            right_barrier.wait().await;
            HistoryHandle::start(config(&right_path)).await
        });
        barrier.wait().await;
        let left = left.await.expect("left opener task");
        let right = right.await.expect("right opener task");
        assert_ne!(
            left.is_ok(),
            right.is_ok(),
            "exactly one writer owns the database"
        );
        let (handle, rejected) = match (left, right) {
            (Ok(handle), Err(error)) | (Err(error), Ok(handle)) => (handle, error),
            _ => unreachable!("the exclusive database lock permits only one opener"),
        };
        assert!(
            rejected.to_string().contains("already used"),
            "{rejected:#}"
        );
        assert_eq!(schema_version(&path), (APPLICATION_ID, V4));
        assert_legacy_point(&handle, bucket).await;
        handle.stop().await.expect("stop winning worker");

        let reopened =
            tokio::time::timeout(Duration::from_secs(5), HistoryHandle::start(config(&path)))
                .await
                .expect("post-race reopen exceeded 5 seconds")
                .expect("completed migration should reopen");
        assert_legacy_point(&reopened, bucket).await;
        reopened.stop().await.expect("stop post-race worker");
        assert_eq!(schema_version(&path), (APPLICATION_ID, V4));
    })
    .await
    .expect("concurrent migration test exceeded 20 seconds");
}
