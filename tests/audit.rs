use bot_vm_ops::{
    files::FileService,
    history::{HistoryConfig, HistoryHandle},
};
use rusqlite::Connection;
use std::{fs, time::Duration};

fn config(temp: &tempfile::TempDir) -> HistoryConfig {
    HistoryConfig {
        path: temp.path().join("history.sqlite"),
        retention_days: 30,
    }
}

fn audit_rows(path: &std::path::Path) -> Vec<(String, String, String, String, String)> {
    let connection = Connection::open(path).unwrap();
    let mut statement = connection.prepare(
        "SELECT correlation_id, operation, path, outcome, actor FROM operation_audit ORDER BY sequence",
    ).unwrap();
    statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

#[tokio::test]
async fn audit_events_are_correlated_persisted_and_survive_worker_restart() {
    let temp = tempfile::tempdir().unwrap();
    let config = config(&temp);
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();

    files.mkdir("created").unwrap();
    let failed = files.mkdir("created").unwrap_err();
    assert_eq!(failed.code, "file_conflict");
    let denied = files.mkdir("../outside").unwrap_err();
    assert_eq!(denied.code, "invalid_path");
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    drop(files);
    history.stop().await.unwrap();

    let rows = audit_rows(&config.path);
    assert_eq!(rows.len(), 8);
    assert_eq!(
        (&rows[0].1[..], &rows[0].2[..], &rows[0].3[..]),
        ("mkdir", "created", "attempt")
    );
    assert_eq!(rows[0].4, "default");
    assert_eq!(
        (&rows[1].1[..], &rows[1].2[..], &rows[1].3[..]),
        ("mkdir", "created", "allowed")
    );
    assert_eq!(rows[1].4, "default");
    assert_eq!(
        (&rows[2].1[..], &rows[2].2[..], &rows[2].3[..]),
        ("mkdir", "created", "success")
    );
    assert_eq!(rows[2].4, "default");
    assert_eq!(
        (&rows[3].1[..], &rows[3].2[..], &rows[3].3[..]),
        ("mkdir", "created", "attempt")
    );
    assert_eq!(
        (&rows[4].1[..], &rows[4].2[..], &rows[4].3[..]),
        ("mkdir", "created", "allowed")
    );
    assert_eq!(
        (&rows[5].1[..], &rows[5].2[..], &rows[5].3[..]),
        ("mkdir", "created", "failure")
    );
    assert_eq!(rows[3].0, rows[4].0);
    assert_eq!(rows[4].0, rows[5].0);
    assert_eq!(
        (&rows[6].1[..], &rows[6].2[..], &rows[6].3[..]),
        ("mkdir", "../outside", "attempt")
    );
    assert_eq!(
        (&rows[7].1[..], &rows[7].2[..], &rows[7].3[..]),
        ("mkdir", "../outside", "denied")
    );
    assert_eq!(rows[0].0, rows[1].0);
    assert_eq!(rows[1].0, rows[2].0);
    assert_eq!(rows[6].0, rows[7].0);

    let reopened = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, reopened.service.clone(), &[]).unwrap();
    fs::write(root.join("created/data"), b"payload").unwrap();
    let (file, size) = files.download("created/data").unwrap();
    assert_eq!(size, 7);
    drop(file);
    drop(files);
    reopened.stop().await.unwrap();
    assert_eq!(audit_rows(&config.path).last().unwrap().1, "download");
}

#[tokio::test]
async fn audit_database_failure_blocks_file_mutation_and_returns_error() {
    let temp = tempfile::tempdir().unwrap();
    let config = config(&temp);
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    Connection::open(&config.path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER reject_audit BEFORE INSERT ON operation_audit
         BEGIN SELECT RAISE(FAIL, 'injected audit failure'); END;",
        )
        .unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();

    let error = files.mkdir("must-not-exist").unwrap_err();
    assert_eq!(error.code, "audit_unavailable");
    assert_eq!(error.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert!(!root.join("must-not-exist").exists());

    drop(files);
    history.stop().await.unwrap();
}

#[tokio::test]
async fn audit_worker_queue_rejects_without_running_operation() {
    let temp = tempfile::tempdir().unwrap();
    let config = config(&temp);
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();
    let writer = Connection::open(&config.path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let service = history.service.clone();
    let writer_thread = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        writer.execute_batch("ROLLBACK;").unwrap();
    });
    let mut calls = Vec::new();
    for index in 0..80 {
        let service = service.clone();
        calls.push(std::thread::spawn(move || {
            service.record_audit(bot_vm_ops::audit::AuditEvent {
                at_unix_ms: 1,
                correlation_id: format!("parallel-{index}"),
                operation: "test".into(),
                path: "".into(),
                destination: None,
                outcome: "allowed".into(),
                actor: "default".into(),
            })
        }));
    }
    std::thread::sleep(Duration::from_millis(30));
    let operation = files.mkdir("bounded");
    let error = operation.unwrap_err();
    assert_eq!(error.code, "audit_unavailable");
    assert_eq!(error.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    assert!(!root.join("bounded").exists());
    let outcomes = calls
        .into_iter()
        .map(|call| call.join().unwrap())
        .collect::<Vec<_>>();
    writer_thread.join().unwrap();
    assert!(outcomes.iter().any(|outcome| outcome.is_err()));
    drop(files);
    tokio::time::timeout(Duration::from_secs(5), history.stop())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn readonly_root_edit_records_correlated_attempt_before_allowed_and_failure() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let config = config(&temp);
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("editable.txt"), "before").unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();
    let revision = files.read("editable.txt").unwrap().revision;

    fs::set_permissions(&root, fs::Permissions::from_mode(0o500)).unwrap();
    let result = files.save("editable.txt", &revision, "after");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    let error = match result {
        Err(error) => error,
        Ok(_) => panic!("edit should fail in a read-only directory"),
    };
    assert_eq!(error.code, "file_permission_denied");
    assert_eq!(
        fs::read_to_string(root.join("editable.txt")).unwrap(),
        "before"
    );

    drop(files);
    history.stop().await.unwrap();
    let rows = audit_rows(&config.path);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .map(|row| (row.1.as_str(), row.2.as_str(), row.3.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("edit", "editable.txt", "attempt"),
            ("edit", "editable.txt", "allowed"),
            ("edit", "editable.txt", "failure"),
        ]
    );
    assert!(rows.iter().all(|row| row.0 == rows[0].0));
    assert!(rows.iter().all(|row| row.4 == "default"));
}

#[tokio::test]
async fn oversized_edit_records_correlated_attempt_before_denial() {
    let temp = tempfile::tempdir().unwrap();
    let config = config(&temp);
    let root = temp.path().join("files");
    fs::create_dir(&root).unwrap();
    let history = HistoryHandle::start(config.clone()).await.unwrap();
    let files = FileService::open_with_history(&root, history.service.clone(), &[]).unwrap();

    let error = match files.save(
        "oversized.txt",
        "unused",
        &"x".repeat(bot_vm_ops::files::TEXT_LIMIT as usize + 1),
    ) {
        Err(error) => error,
        Ok(_) => panic!("oversized edit should be denied"),
    };
    assert_eq!(error.code, "file_too_large");
    assert!(!root.join("oversized.txt").exists());

    drop(files);
    history.stop().await.unwrap();
    let rows = audit_rows(&config.path);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .map(|row| (row.1.as_str(), row.2.as_str(), row.3.as_str()))
            .collect::<Vec<_>>(),
        vec![
            ("edit", "oversized.txt", "attempt"),
            ("edit", "oversized.txt", "denied"),
        ]
    );
    assert!(rows.iter().all(|row| row.0 == rows[0].0));
    assert!(rows.iter().all(|row| row.4 == "default"));
}
