use bot_vm_ops::files::{
    FileService,
    logs::{self, LogReadOptions, MAX_OUTPUT_BYTES, MAX_SCAN_BYTES},
};
use std::{fs, io::Write, path::PathBuf};

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    files: FileService,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    fs::create_dir(&root).unwrap();
    fs::create_dir(root.join("logs")).unwrap();
    let token = root.join("service-token");
    fs::write(&token, "not a log").unwrap();
    let files = FileService::open(&root, &temp.path().join("audit"), &[token]).unwrap();
    Fixture {
        _temp: temp,
        root,
        files,
    }
}

fn options(tail_lines: usize, max_bytes: usize) -> LogReadOptions {
    LogReadOptions {
        tail_lines,
        max_bytes,
        since_unix_ms: None,
        until_unix_ms: None,
    }
}

#[tokio::test]
async fn tail_time_filter_and_truncation_respect_line_and_byte_limits() {
    let f = fixture();
    fs::write(
        f.root.join("logs/app.log"),
        "1700000000 first\n1700000001 second\n1700000002 third\n",
    )
    .unwrap();

    let tail = logs::read_log(&f.files, "logs", "app.log", options(2, 128))
        .await
        .unwrap();
    assert_eq!(
        tail.lines
            .iter()
            .map(|line| line.text.as_str())
            .collect::<Vec<_>>(),
        ["1700000001 second", "1700000002 third"]
    );
    assert!(tail.truncated);
    assert_eq!(
        tail.returned_bytes,
        "1700000001 second".len() + "1700000002 third".len()
    );

    let filtered = logs::read_log(
        &f.files,
        "logs",
        "app.log",
        LogReadOptions {
            since_unix_ms: Some(1_700_000_001_000),
            until_unix_ms: Some(1_700_000_001_000),
            ..options(10, 128)
        },
    )
    .await
    .unwrap();
    assert_eq!(filtered.lines.len(), 1);
    assert_eq!(filtered.lines[0].text, "1700000001 second");
    assert_eq!(filtered.lines[0].timestamp_unix_ms, Some(1_700_000_001_000));

    let byte_limited = logs::read_log(&f.files, "logs", "app.log", options(10, 20))
        .await
        .unwrap();
    assert!(byte_limited.returned_bytes <= 20);
    assert!(byte_limited.truncated);
}

#[tokio::test]
async fn large_files_and_overlong_lines_have_fixed_scan_and_output_caps() {
    let f = fixture();
    let mut file = fs::File::create(f.root.join("logs/large.log")).unwrap();
    let old_line = b"1700000000 prior record\n";
    for _ in 0..(5 * 1024 * 1024 / old_line.len()) {
        file.write_all(old_line).unwrap();
    }
    file.write_all(&vec![b'x'; 80 * 1024]).unwrap();
    file.write_all(b"\n1700000001 newest\n").unwrap();
    drop(file);

    let result = logs::read_log(&f.files, "logs", "large.log", options(100, 128))
        .await
        .unwrap();
    assert!(result.source_file_bytes > MAX_SCAN_BYTES);
    assert!(result.scanned_bytes <= MAX_SCAN_BYTES);
    assert!(result.returned_bytes <= 128);
    assert!(result.truncated);
    assert_eq!(result.omitted_long_lines, 1);
    assert!(
        result
            .lines
            .iter()
            .any(|line| line.text == "1700000001 newest")
    );
    assert!(result.lines.iter().all(|line| !line.text.contains('x')));
    assert!(MAX_OUTPUT_BYTES >= result.returned_bytes);
}

#[tokio::test]
async fn capability_rejects_parent_symlink_and_protected_paths() {
    use std::os::unix::fs::symlink;

    let f = fixture();
    let outside = f._temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.log"), "1700000000 secret\n").unwrap();
    symlink(&outside, f.root.join("logs/external")).unwrap();
    fs::write(f.root.join("logs/inside.log"), "1700000000 inside\n").unwrap();

    for path in [
        "../outside/secret.log",
        "external/secret.log",
        "logs/../../outside/secret.log",
        "../token",
    ] {
        assert!(
            logs::read_log(&f.files, "logs", path, options(10, 1024))
                .await
                .is_err(),
            "unauthorized path must be rejected: {path}"
        );
    }
    assert_eq!(
        logs::read_log(&f.files, "logs", "inside.log", options(10, 1024))
            .await
            .unwrap()
            .lines[0]
            .text,
        "1700000000 inside"
    );
    assert!(
        logs::read_log(&f.files, "", "service-token", options(10, 1024))
            .await
            .is_err(),
        "registered credentials stay denied even when the authorized log root is the file root"
    );
}

#[tokio::test]
async fn invalid_query_and_symlink_file_are_rejected() {
    use std::os::unix::fs::symlink;

    let f = fixture();
    let outside = f._temp.path().join("secret.log");
    fs::write(&outside, "1700000000 secret\n").unwrap();
    symlink(&outside, f.root.join("logs/link.log")).unwrap();
    assert!(
        logs::read_log(&f.files, "logs", "link.log", options(10, 1024))
            .await
            .is_err()
    );
    assert!(
        logs::read_log(&f.files, "logs", "missing.log", options(10, 1024))
            .await
            .is_err()
    );
    assert!(
        logs::read_log(&f.files, "logs", "link.log", options(0, 1024))
            .await
            .is_err()
    );
    assert!(
        logs::read_log(&f.files, "logs", "link.log", options(10, 0))
            .await
            .is_err()
    );
    assert!(
        logs::read_log(
            &f.files,
            "logs",
            "link.log",
            LogReadOptions {
                since_unix_ms: Some(2),
                until_unix_ms: Some(1),
                ..options(10, 1024)
            }
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn log_reads_fail_fast_when_shared_file_operation_capacity_is_full() {
    let f = fixture();
    let _permits = (0..4)
        .map(|_| f.files.permit().unwrap())
        .collect::<Vec<_>>();
    let error = logs::read_log(&f.files, "logs", "app.log", options(10, 1024))
        .await
        .unwrap_err();
    assert_eq!(error.code, "file_busy");
}
