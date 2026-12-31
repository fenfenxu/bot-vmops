//! Bounded, read-only log access through the existing directory capability.

use super::FileService;
use crate::files::{FileError, FileResult};
use axum::http::StatusCode;
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::time::Duration;
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio::sync::OwnedSemaphorePermit;

pub const MAX_TAIL_LINES: usize = 1_000;
pub const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
pub const MAX_SCAN_BYTES: u64 = 4 * 1024 * 1024;
const CHUNK_BYTES: usize = 16 * 1024;
const MAX_LINE_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogReadOptions {
    /// Number of newest matching lines to return. Must be 1..=MAX_TAIL_LINES.
    pub tail_lines: usize,
    /// Maximum UTF-8 bytes in returned line text. Must be 1..=MAX_OUTPUT_BYTES.
    pub max_bytes: usize,
    /// Inclusive lower timestamp boundary, in Unix milliseconds. Log prefixes
    /// may use RFC3339 or integer Unix seconds/milliseconds; JSON `time` and
    /// `timestamp` fields are also recognized.
    #[serde(default)]
    pub since_unix_ms: Option<u64>,
    /// Inclusive upper timestamp boundary, in Unix milliseconds.
    #[serde(default)]
    pub until_unix_ms: Option<u64>,
}

impl Default for LogReadOptions {
    fn default() -> Self {
        Self {
            tail_lines: 200,
            max_bytes: 256 * 1024,
            since_unix_ms: None,
            until_unix_ms: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogLine {
    pub timestamp_unix_ms: Option<u64>,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogReadResult {
    /// Lines are returned oldest-to-newest, even though the file is scanned backwards.
    pub lines: Vec<LogLine>,
    /// UTF-8 bytes in `lines[].text`; newline separators are not included.
    pub returned_bytes: usize,
    /// Bytes read from the opened file handle, bounded by MAX_SCAN_BYTES.
    pub scanned_bytes: u64,
    /// File size captured from the opened handle before scanning.
    pub source_file_bytes: u64,
    /// True when a result, line, or scan limit omitted potentially matching data.
    pub truncated: bool,
    /// True if the pathname no longer names the opened file after reading.
    pub rotated: bool,
    /// True if the opened file grew after its initial size snapshot.
    pub appended_during_read: bool,
    /// Number of overlong lines omitted from the bounded result.
    pub omitted_long_lines: usize,
    /// Number of lines without a recognized timestamp skipped by a time filter.
    pub skipped_without_timestamp: usize,
}

/// Read a bounded tail without running filesystem I/O on a Tokio worker.
/// The operation fails fast when the shared file-operation limit is full.
pub async fn read_log(
    files: &FileService,
    log_root: &str,
    path: &str,
    options: LogReadOptions,
) -> FileResult<LogReadResult> {
    read_log_impl(
        files,
        log_root,
        path,
        options,
        #[cfg(test)]
        Duration::ZERO,
    )
    .await
}

async fn read_log_impl(
    files: &FileService,
    log_root: &str,
    path: &str,
    options: LogReadOptions,
    #[cfg(test)] delay_per_chunk: Duration,
) -> FileResult<LogReadResult> {
    validate_options(&options)?;
    let permit = files.permit()?;
    let files = files.clone();
    let log_root = log_root.to_owned();
    let path = path.to_owned();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancellation_guard = CancellationGuard(cancelled.clone());
    let worker_cancelled = cancelled;
    let worker = tokio::task::spawn_blocking(move || {
        let _permit: OwnedSemaphorePermit = permit;
        read_log_sync(
            &files,
            &log_root,
            &path,
            options,
            &worker_cancelled,
            #[cfg(test)]
            delay_per_chunk,
        )
    });
    let result = worker.await.map_err(|_| {
        FileError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "log_worker_failed",
            "日志读取任务异常结束",
        )
    })?;
    drop(cancellation_guard);
    result
}

#[cfg(test)]
async fn read_log_impl_for_test(
    files: &FileService,
    log_root: &str,
    path: &str,
    options: LogReadOptions,
    delay_per_chunk: Duration,
) -> FileResult<LogReadResult> {
    read_log_impl(files, log_root, path, options, delay_per_chunk).await
}

struct CancellationGuard(Arc<AtomicBool>);

impl Drop for CancellationGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

fn validate_options(options: &LogReadOptions) -> FileResult<()> {
    if !(1..=MAX_TAIL_LINES).contains(&options.tail_lines)
        || !(1..=MAX_OUTPUT_BYTES).contains(&options.max_bytes)
        || matches!((options.since_unix_ms, options.until_unix_ms), (Some(a), Some(b)) if a > b)
    {
        return Err(FileError::invalid("日志行数、字节数或时间范围无效"));
    }
    Ok(())
}

fn read_log_sync(
    files: &FileService,
    log_root: &str,
    value: &str,
    options: LogReadOptions,
    cancelled: &AtomicBool,
    #[cfg(test)] delay_per_chunk: Duration,
) -> FileResult<LogReadResult> {
    let scope = files.checked(log_root, true)?;
    let scope_dir = files.directory(&scope)?;
    let path = files.checked(value, false)?;
    let full_path = scope.join(&path);
    let full_value = full_path
        .to_str()
        .ok_or_else(|| FileError::invalid("日志路径必须是 UTF-8"))?;
    files.checked(full_value, false)?;
    let (parent, name) = open_parent(&scope_dir, &path)?;
    let mut file = FileService::regular(&parent, &name)?;
    use std::os::unix::fs::MetadataExt;
    let opened_metadata = file.metadata()?;
    let source_file_bytes = opened_metadata.len();
    let scan_start = source_file_bytes.saturating_sub(MAX_SCAN_BYTES);
    let mut cursor = source_file_bytes;
    let mut reverse_line = Vec::with_capacity(1024);
    let mut line_bytes = 0usize;
    let mut overlong_line = false;
    let mut lines_newest_first = Vec::with_capacity(options.tail_lines.min(128));
    let mut returned_bytes = 0usize;
    let mut scanned_bytes = 0u64;
    let mut omitted_long_lines = 0usize;
    let mut skipped_without_timestamp = 0usize;
    let mut truncated = scan_start > 0;
    let time_filter = options.since_unix_ms.is_some() || options.until_unix_ms.is_some();
    let mut stop_scanning = false;

    while cursor > scan_start {
        if cancelled.load(Ordering::Acquire) {
            return Err(FileError::new(
                StatusCode::REQUEST_TIMEOUT,
                "log_read_cancelled",
                "日志读取已取消",
            ));
        }
        let chunk_len = (cursor - scan_start).min(CHUNK_BYTES as u64) as usize;
        cursor -= chunk_len as u64;
        file.seek(SeekFrom::Start(cursor))?;
        let mut chunk = [0u8; CHUNK_BYTES];
        file.read_exact(&mut chunk[..chunk_len]).map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                FileError::new(
                    StatusCode::CONFLICT,
                    "log_changed_during_read",
                    "日志文件在读取期间被截断",
                )
            } else {
                error.into()
            }
        })?;
        scanned_bytes += chunk_len as u64;
        for byte in chunk[..chunk_len].iter().rev().copied() {
            if byte == b'\n' {
                if !reverse_line.is_empty() || overlong_line {
                    let decision = add_line(
                        &mut reverse_line,
                        overlong_line,
                        &options,
                        time_filter,
                        &mut lines_newest_first,
                        &mut returned_bytes,
                        &mut omitted_long_lines,
                        &mut skipped_without_timestamp,
                    );
                    truncated |= decision.omitted;
                    if decision.stop {
                        truncated = true;
                        stop_scanning = true;
                        break;
                    }
                }
                reverse_line.clear();
                line_bytes = 0;
                overlong_line = false;
            } else {
                line_bytes = line_bytes.saturating_add(1);
                if line_bytes > MAX_LINE_BYTES {
                    overlong_line = true;
                    reverse_line.clear();
                } else if !overlong_line {
                    reverse_line.push(byte);
                }
            }
        }
        #[cfg(test)]
        if !delay_per_chunk.is_zero() {
            std::thread::sleep(delay_per_chunk);
        }
        if stop_scanning {
            break;
        }
    }

    // A partially scanned first line is intentionally omitted. At offset zero it
    // is a complete first line even when the log has no final newline.
    if !stop_scanning && cursor == 0 && (!reverse_line.is_empty() || overlong_line) {
        let decision = add_line(
            &mut reverse_line,
            overlong_line,
            &options,
            time_filter,
            &mut lines_newest_first,
            &mut returned_bytes,
            &mut omitted_long_lines,
            &mut skipped_without_timestamp,
        );
        truncated |= decision.omitted || decision.stop;
    }

    let current_path = FileService::regular(&parent, &name);
    let rotated = match current_path {
        Ok(current) => {
            let current_metadata = current.metadata()?;
            current_metadata.dev() != opened_metadata.dev()
                || current_metadata.ino() != opened_metadata.ino()
        }
        Err(error) if error.code == "file_not_found" || error.code == "invalid_path" => true,
        Err(error) => return Err(error),
    };
    let appended_during_read = file.metadata()?.len() > source_file_bytes;
    if omitted_long_lines > 0 {
        truncated = true;
    }
    lines_newest_first.reverse();
    files.record("read_log", full_value, None, "success")?;
    Ok(LogReadResult {
        lines: lines_newest_first,
        returned_bytes,
        scanned_bytes,
        source_file_bytes,
        truncated,
        rotated,
        appended_during_read,
        omitted_long_lines,
        skipped_without_timestamp,
    })
}

fn open_parent(root: &Dir, path: &Path) -> FileResult<(Dir, String)> {
    let mut parent = root.try_clone()?;
    for component in path.parent().unwrap_or(Path::new("")).components() {
        if let std::path::Component::Normal(name) = component {
            parent = parent.open_dir_nofollow(name)?;
        }
    }
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .ok_or_else(|| FileError::invalid("日志文件名必须是 UTF-8"))?
        .to_owned();
    Ok((parent, name))
}

struct LineDecision {
    stop: bool,
    omitted: bool,
}

#[allow(clippy::too_many_arguments)]
fn add_line(
    reverse_line: &mut Vec<u8>,
    overlong: bool,
    options: &LogReadOptions,
    time_filter: bool,
    selected: &mut Vec<LogLine>,
    returned_bytes: &mut usize,
    omitted_long_lines: &mut usize,
    skipped_without_timestamp: &mut usize,
) -> LineDecision {
    if overlong {
        *omitted_long_lines += 1;
        return LineDecision {
            stop: false,
            omitted: true,
        };
    }
    if reverse_line.first() == Some(&b'\r') {
        reverse_line.remove(0);
    }
    reverse_line.reverse();
    let text = String::from_utf8_lossy(reverse_line).into_owned();
    if text.is_empty() {
        return LineDecision {
            stop: false,
            omitted: false,
        };
    }
    let timestamp = parse_timestamp(&text);
    if time_filter && timestamp.is_none() {
        *skipped_without_timestamp += 1;
        return LineDecision {
            stop: false,
            omitted: false,
        };
    }
    if let Some(timestamp) = timestamp
        && (options.since_unix_ms.is_some_and(|since| timestamp < since)
            || options.until_unix_ms.is_some_and(|until| timestamp > until))
    {
        return LineDecision {
            stop: false,
            omitted: false,
        };
    }
    if selected.len() >= options.tail_lines {
        return LineDecision {
            stop: true,
            omitted: true,
        };
    }
    if text.len() > options.max_bytes.saturating_sub(*returned_bytes) {
        return LineDecision {
            stop: true,
            omitted: true,
        };
    }
    *returned_bytes += text.len();
    selected.push(LogLine {
        timestamp_unix_ms: timestamp,
        text,
    });
    LineDecision {
        stop: false,
        omitted: false,
    }
}

fn parse_timestamp(line: &str) -> Option<u64> {
    let line = line.trim_start();
    if line.starts_with('{') {
        for key in ["\"timestamp\"", "\"time\""] {
            if let Some(index) = line.find(key) {
                let value = line[index + key.len()..]
                    .trim_start()
                    .strip_prefix(':')?
                    .trim_start();
                if let Some(value) = value.strip_prefix('"') {
                    return parse_timestamp_value(value.split('"').next()?);
                }
                let token = value
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .filter(|part| !part.is_empty())?;
                return parse_timestamp_value(token);
            }
        }
        return None;
    }
    parse_timestamp_value(line.trim_start_matches('['))
}

fn parse_timestamp_value(value: &str) -> Option<u64> {
    let token = value
        .trim()
        .split(|character: char| character.is_whitespace() || matches!(character, ']' | ','))
        .next()?;
    if !token.is_empty() && token.bytes().all(|byte| byte.is_ascii_digit()) {
        let number = token.parse::<u64>().ok()?;
        return if number >= 100_000_000_000 {
            Some(number)
        } else {
            number.checked_mul(1000)
        };
    }
    parse_rfc3339_millis(token)
}

fn parse_rfc3339_millis(value: &str) -> Option<u64> {
    let bytes = value.as_bytes();
    if bytes.len() < 20
        || bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let year = digits(bytes, 0, 4)? as i64;
    let month = digits(bytes, 5, 7)? as i64;
    let day = digits(bytes, 8, 10)? as i64;
    let hour = digits(bytes, 11, 13)? as i64;
    let minute = digits(bytes, 14, 16)? as i64;
    let second = digits(bytes, 17, 19)? as i64;
    if year < 1
        || !(1..=12).contains(&month)
        || day < 1
        || day > days_in_month(year, month)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    let mut index = 19;
    let mut fraction_ms = 0i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if start == index {
            return None;
        }
        let fraction = std::str::from_utf8(&bytes[start..index]).ok()?;
        let first_three = &fraction[..fraction.len().min(3)];
        fraction_ms = first_three.parse::<i64>().ok()?;
        for _ in first_three.len()..3 {
            fraction_ms *= 10;
        }
    }
    let offset_minutes = match bytes.get(index) {
        Some(b'Z' | b'z') if index + 1 == bytes.len() => 0i64,
        Some(sign @ (b'+' | b'-'))
            if bytes.len() == index + 6 && bytes.get(index + 3) == Some(&b':') =>
        {
            let offset_hour = digits(bytes, index + 1, index + 3)? as i64;
            let offset_minute = digits(bytes, index + 4, index + 6)? as i64;
            if offset_hour > 23 || offset_minute > 59 {
                return None;
            }
            let magnitude = offset_hour * 60 + offset_minute;
            if *sign == b'+' { magnitude } else { -magnitude }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day)?;
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_minutes * 60)?;
    u64::try_from(seconds.checked_mul(1000)?.checked_add(fraction_ms)?).ok()
}

fn digits(bytes: &[u8], start: usize, end: usize) -> Option<u32> {
    let slice = bytes.get(start..end)?;
    if slice.is_empty() || !slice.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(slice).ok()?.parse().ok()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> Option<i64> {
    // Gregorian date conversion; the caller validates the component ranges.
    let adjusted_year = year.checked_sub(i64::from(month <= 2))?;
    let era = adjusted_year.div_euclid(400);
    let year_of_era = adjusted_year - era * 400;
    let shifted_month = month + if month > 2 { -3 } else { 9 };
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    Some(era * 146_097 + day_of_era - 719_468)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write, path::PathBuf, time::Duration};

    fn service() -> (tempfile::TempDir, FileService, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("logs")).unwrap();
        let files = FileService::open(&root, &temp.path().join("audit"), &[]).unwrap();
        (temp, files, root)
    }

    #[tokio::test]
    async fn rotation_and_append_keep_the_opened_file_snapshot() {
        let (_temp, files, root) = service();
        fs::write(root.join("logs/app.log"), "1700000000 original\n").unwrap();
        let worker_files = files.clone();
        let worker = tokio::task::spawn_blocking(move || {
            read_log_sync(
                &worker_files,
                "logs",
                "app.log",
                LogReadOptions {
                    tail_lines: 10,
                    max_bytes: 1024,
                    since_unix_ms: None,
                    until_unix_ms: None,
                },
                &AtomicBool::new(false),
                Duration::from_millis(120),
            )
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        fs::rename(root.join("logs/app.log"), root.join("logs/app.log.1")).unwrap();
        fs::write(root.join("logs/app.log"), "1700000002 replacement\n").unwrap();
        let mut rotated_file = fs::OpenOptions::new()
            .append(true)
            .open(root.join("logs/app.log.1"))
            .unwrap();
        rotated_file.write_all(b"1700000001 appended\n").unwrap();
        let result = worker.await.unwrap().unwrap();
        assert!(result.rotated);
        assert!(result.appended_during_read);
        assert_eq!(result.lines.len(), 1);
        assert_eq!(result.lines[0].text, "1700000000 original");
        assert!(!result.lines[0].text.contains("replacement"));
        assert!(!result.lines[0].text.contains("appended"));
    }

    #[tokio::test]
    async fn slow_reads_leave_tokio_responsive_and_cancellation_releases_capacity() {
        let (_temp, files, root) = service();
        let mut log = fs::File::create(root.join("logs/large.log")).unwrap();
        let line = b"1700000000 bounded log entry\n";
        for _ in 0..(MAX_SCAN_BYTES as usize / line.len() + 2) {
            log.write_all(line).unwrap();
        }
        drop(log);
        let worker_files = files.clone();
        let task = tokio::spawn(async move {
            read_log_impl_for_test(
                &worker_files,
                "logs",
                "large.log",
                LogReadOptions {
                    tail_lines: MAX_TAIL_LINES,
                    max_bytes: MAX_OUTPUT_BYTES,
                    since_unix_ms: None,
                    until_unix_ms: None,
                },
                Duration::from_millis(10),
            )
            .await
        });
        tokio::time::timeout(
            Duration::from_millis(50),
            tokio::time::sleep(Duration::from_millis(5)),
        )
        .await
        .expect("Tokio timer should run while blocking I/O is delayed");
        task.abort();
        tokio::time::timeout(Duration::from_millis(500), async {
            while files.available_slots() != 4 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("cancelled blocking scan must stop and release its bounded permit");
        assert_eq!(files.available_slots(), 4);
    }

    #[test]
    fn rfc3339_and_epoch_timestamps_parse_to_milliseconds() {
        assert_eq!(
            parse_timestamp("2026-10-17T00:00:00.250Z event"),
            Some(1_792_195_200_250)
        );
        assert_eq!(
            parse_timestamp("2026-10-17T03:00:00.250+03:00 event"),
            Some(1_792_195_200_250)
        );
        assert_eq!(parse_timestamp("1700000000 event"), Some(1_700_000_000_000));
        assert_eq!(
            parse_timestamp(r#"{"timestamp":"2026-10-17T00:00:00Z"}"#),
            Some(1_792_195_200_000)
        );
    }
}
