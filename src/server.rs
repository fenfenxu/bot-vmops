//! Managed background service lifecycle (`server start/stop/restart/status/log`).
//!
//! The CLI supervises one background `serve` child per state directory. State
//! is a JSON file with the saved serve configuration and the process identity
//! (PID plus boot-clock start time) of the child it launched. Stopping pins
//! the child with a Linux pidfd and rechecks that identity immediately before
//! signaling, so a recycled PID can never receive the signal. Stop/restart
//! therefore require Linux; status and log only read local files and work on
//! every Unix host.

use crate::cli::{Cli, ServeArgs};
use crate::config::{RuntimePathOptions, RuntimePaths};
use crate::model::Response;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

const STATE_FILE_NAME: &str = "server.json";
const LOG_FILE_NAME: &str = "server.log";
const PREVIOUS_LOG_FILE_NAME: &str = "server.log.1";
const LOG_ROTATE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
const STOP_GRACE: Duration = Duration::from_secs(10);

#[derive(Debug, Deserialize, Serialize)]
struct ServiceState {
    pid: u32,
    /// Boot-clock start time of the child, rechecked before any signal.
    start_time_unix_seconds: u64,
    serve: ServeArgs,
}

/// Run a `server` subcommand. `--follow` logs are handled by the caller via
/// [`run_log_blocking`], since they stream without a Tokio runtime.
pub async fn run(command: &crate::cli::ServerCommand, cli: &Cli) -> Result<()> {
    use crate::cli::ServerCommand;
    match command {
        ServerCommand::Start(serve) => {
            let outcome = start(cli, serve).await?;
            emit(cli, &outcome)
        }
        ServerCommand::Stop => {
            let outcome = stop(cli).await?;
            emit(cli, &outcome)
        }
        ServerCommand::Restart => {
            let outcome = restart(cli).await?;
            emit(cli, &outcome)
        }
        ServerCommand::Status => {
            let outcome = status(cli)?;
            emit(cli, &outcome)
        }
        ServerCommand::Log { lines, follow } => {
            ensure!(
                !*follow,
                "internal: follow logs run outside the async runtime"
            );
            let text = tail_text(&paths(cli)?.log_dir.join(LOG_FILE_NAME), *lines, false)?;
            emit(cli, &serde_json::json!({"text": text}))
        }
    }
}

/// Tail the service log without a Tokio runtime (used for `--follow`).
pub fn run_log_blocking(cli: &Cli, lines: u16, follow: bool) -> Result<()> {
    let path = paths(cli)?.log_dir.join(LOG_FILE_NAME);
    let text = tail_text(&path, lines, follow)?;
    if cli.json {
        println!(
            "{}",
            serde_json::to_string(&Response::new(serde_json::json!({"text": text})))?
        );
    } else {
        print!("{text}");
    }
    Ok(())
}

fn emit(cli: &Cli, data: &serde_json::Value) -> Result<()> {
    if cli.json {
        println!("{}", serde_json::to_string(&Response::new(data))?);
    } else {
        println!("{}", serde_json::to_string_pretty(data)?);
    }
    Ok(())
}

fn paths(cli: &Cli) -> Result<RuntimePaths> {
    RuntimePaths::resolve(RuntimePathOptions {
        config_dir: cli.config_dir.clone(),
        token_file: cli.token_file.clone(),
        ..RuntimePathOptions::default()
    })
}

fn state_path(paths: &RuntimePaths) -> PathBuf {
    paths.log_dir.join(STATE_FILE_NAME)
}

fn load_state(paths: &RuntimePaths) -> Result<Option<ServiceState>> {
    let path = state_path(paths);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let state: ServiceState =
        serde_json::from_slice(&bytes).with_context(|| format!("invalid {}", path.display()))?;
    Ok(Some(state))
}

/// Persist the state atomically so a crash mid-write cannot leave a truncated
/// identity record that a later stop would misread.
fn save_state(paths: &RuntimePaths, state: &ServiceState) -> Result<()> {
    let path = state_path(paths);
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, serde_json::to_vec(state)?)
        .with_context(|| format!("cannot write {}", temporary.display()))?;
    fs::rename(&temporary, &path).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(())
}

fn remove_state(paths: &RuntimePaths) {
    let _ = fs::remove_file(state_path(paths));
}

/// Live identity: the recorded PID is still the recorded process instance.
fn live_identity(paths: &RuntimePaths) -> Result<Option<(u32, u64)>> {
    let Some(state) = load_state(paths)? else {
        return Ok(None);
    };
    Ok(platform::live_pid(state.pid, state.start_time_unix_seconds))
}

async fn start(cli: &Cli, serve: &ServeArgs) -> Result<serde_json::Value> {
    platform::ensure_supported()?;
    let mut paths = paths(cli)?;
    if let Some((pid, started)) = live_identity(&paths)? {
        // Idempotent: the managed instance is already running.
        return Ok(serde_json::json!({
            "status": readiness(&serve.bind).await,
            "pid": pid,
            "start_time_unix_seconds": started,
            "already_running": true,
        }));
    }
    // Stale state from an exited instance: forget it before relaunching.
    remove_state(&paths);

    paths.prepare_for_serve()?;
    let log = open_service_log(&paths.log_dir.join(LOG_FILE_NAME))?;
    let current = std::env::current_exe().context("cannot resolve the current executable")?;
    let mut command = std::process::Command::new(current);
    command.arg("serve");
    serve.command_args(&mut command);
    if let Some(config_dir) = &cli.config_dir {
        command.arg("--config-dir").arg(config_dir);
    }
    if let Some(token_file) = &cli.token_file {
        command.arg("--token-file").arg(token_file);
    }
    command
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().context("cannot clone service log handle")?)
        .stderr(log);
    let mut child = command
        .spawn()
        .context("cannot spawn the managed service")?;
    let pid = child.id();

    // A child that fails to bind exits immediately; catch that instead of
    // reporting a ready service that is already gone. The child is not
    // reaped by this process right away, so an exited child can linger as a
    // zombie that still appears in the process table. Ask the child handle.
    std::thread::sleep(Duration::from_millis(200));
    let exited_early = |child: &mut std::process::Child| matches!(child.try_wait(), Ok(Some(_)));
    if exited_early(&mut child) {
        bail!("managed service pid {pid} exited during startup; see the service log");
    }
    let started = platform::process_start_time(pid).with_context(|| {
        format!("managed service pid {pid} exited during startup; see the service log")
    })?;

    let state = ServiceState {
        pid,
        start_time_unix_seconds: started,
        serve: serve.clone(),
    };
    save_state(&paths, &state)?;
    let status = readiness(&serve.bind).await;
    // Readiness probes the bind address. If another service already listens
    // there, that probe can succeed while our child failed to bind and exited.
    if exited_early(&mut child) {
        remove_state(&paths);
        bail!("managed service pid {pid} exited during startup; see the service log");
    }
    Ok(serde_json::json!({
        "status": status,
        "pid": pid,
        "start_time_unix_seconds": started,
    }))
}

async fn stop(cli: &Cli) -> Result<serde_json::Value> {
    platform::ensure_supported()?;
    let paths = paths(cli)?;
    let Some(state) = load_state(&paths)? else {
        return Ok(serde_json::json!({"status": "stopped"}));
    };
    platform::terminate(state.pid, state.start_time_unix_seconds, STOP_GRACE)?;
    remove_state(&paths);
    Ok(serde_json::json!({"status": "stopped", "pid": state.pid}))
}

async fn restart(cli: &Cli) -> Result<serde_json::Value> {
    platform::ensure_supported()?;
    let paths = paths(cli)?;
    let Some(state) = load_state(&paths)? else {
        bail!("no saved service configuration; run server start with serve options first");
    };
    let serve = state.serve.clone();
    platform::terminate(state.pid, state.start_time_unix_seconds, STOP_GRACE)?;
    remove_state(&paths);
    start(cli, &serve).await
}

fn status(cli: &Cli) -> Result<serde_json::Value> {
    // Status is read-only: it must not create runtime directories.
    let paths = paths(cli)?;
    Ok(match live_identity(&paths)? {
        Some((pid, started)) => serde_json::json!({
            "status": "running",
            "pid": pid,
            "start_time_unix_seconds": started,
        }),
        None => serde_json::json!({"status": "stopped"}),
    })
}

async fn readiness(bind: &std::net::SocketAddr) -> &'static str {
    let url = format!("http://{bind}/api/health");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(response) = reqwest::get(&url).await
            && let Ok(body) = response.json::<Response<crate::model::Health>>().await
            && body.data.status == "ready"
        {
            return "ready";
        }
        if std::time::Instant::now() >= deadline {
            return "starting";
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

/// Rotate the previous log aside and open a bounded fresh file.
fn open_service_log(path: &PathBuf) -> Result<fs::File> {
    if fs::metadata(path)
        .map(|meta| meta.len() >= LOG_ROTATE_BYTES)
        .unwrap_or(false)
    {
        let _ = fs::rename(path, path.with_file_name(PREVIOUS_LOG_FILE_NAME));
    }
    fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("cannot open service log {}", path.display()))
}

/// Return the newest `lines` of the log, bounded by `MAX_LOG_BYTES`. When
/// `follow` is set, keep streaming appended bytes until the log stops growing
/// (the service exited) or the caller interrupts.
fn tail_text(path: &PathBuf, lines: u16, follow: bool) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            ensure!(!follow, "service log {} does not exist", path.display());
            return Ok(String::new());
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot read {}", path.display()));
        }
    };
    let length = file.metadata()?.len();
    let window = length.min(MAX_LOG_BYTES);
    file.seek(SeekFrom::End(-(window as i64)))?;
    let mut buffer = Vec::new();
    file.by_ref().take(window.max(1)).read_to_end(&mut buffer)?;
    // The byte window can cut a UTF-8 sequence; lossy conversion drops the
    // partial prefix.
    let text = String::from_utf8_lossy(&buffer);
    let all_lines: Vec<&str> = text.lines().collect();
    let kept = all_lines
        .iter()
        .skip(all_lines.len().saturating_sub(usize::from(lines)))
        .copied()
        .collect::<Vec<_>>();
    let mut output = kept.join("\n");
    if !output.is_empty() {
        output.push('\n');
    }
    if follow {
        follow_appends(&mut file, &mut output)?;
    }
    Ok(output)
}

/// Stream appended bytes until no growth is observed within one interval
/// (the managed service exited) or the caller interrupts.
fn follow_appends(file: &mut fs::File, output: &mut String) -> Result<()> {
    use std::io::{Read, Seek};
    loop {
        let position = file.stream_position()?;
        if file.metadata()?.len() <= position {
            std::thread::sleep(Duration::from_millis(300));
            if file.metadata()?.len() <= file.stream_position()? {
                // Two quiet checks in a row: the writer is gone.
                return Ok(());
            }
            continue;
        }
        let mut chunk = String::new();
        file.read_to_string(&mut chunk)?;
        output.push_str(&chunk);
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::Duration;
    use anyhow::{Result, bail, ensure};
    use std::os::fd::{AsRawFd, OwnedFd};

    pub fn ensure_supported() -> Result<()> {
        Ok(())
    }

    /// Boot-clock start time (seconds) from /proc, matching the identity the
    /// HTTP process-control API uses.
    pub fn process_start_time(pid: u32) -> Option<u64> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let process_id = sysinfo::Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[process_id]),
            true,
            ProcessRefreshKind::nothing(),
        );
        system
            .process(process_id)
            .filter(|process| process.exists())
            .map(|process| process.start_time())
            .filter(|start| *start > 0)
    }

    /// Some(pid, start) only while the recorded process instance is alive.
    pub fn live_pid(pid: u32, start_time_unix_seconds: u64) -> Option<(u32, u64)> {
        match process_start_time(pid) {
            Some(start) if start == start_time_unix_seconds => Some((pid, start)),
            _ => None,
        }
    }

    fn pidfd_open(pid: u32) -> Result<OwnedFd> {
        use std::os::fd::FromRawFd;
        let raw = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) };
        if raw < 0 {
            let error = std::io::Error::last_os_error();
            bail!("cannot pin managed process {pid}: {error}");
        }
        Ok(unsafe { OwnedFd::from_raw_fd(raw as libc::c_int) })
    }

    fn pidfd_signal(fd: &OwnedFd, signal: libc::c_int) -> Result<()> {
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            // ESRCH means the pinned task is gone, which is the goal state.
            if error.raw_os_error() != Some(libc::ESRCH) {
                bail!("cannot signal managed process: {error}");
            }
        }
        Ok(())
    }

    /// SIGTERM the pidfd-pinned instance after an identity recheck, wait for
    /// exit, then SIGKILL only if the same instance is still alive.
    pub fn terminate(pid: u32, start_time_unix_seconds: u64, grace: Duration) -> Result<()> {
        if live_pid(pid, start_time_unix_seconds).is_none() {
            return Ok(()); // already gone; nothing to signal
        }
        let fd = pidfd_open(pid)?;
        // Recheck immediately before signaling, after the pidfd pin.
        ensure!(
            live_pid(pid, start_time_unix_seconds).is_some(),
            "managed process identity changed before signaling"
        );
        pidfd_signal(&fd, libc::SIGTERM)?;

        let deadline = std::time::Instant::now() + grace;
        let mut interval = Duration::from_millis(20);
        loop {
            if live_pid(pid, start_time_unix_seconds).is_none() {
                return Ok(());
            }
            if std::time::Instant::now() >= deadline {
                break;
            }
            // Bounded exponential backoff: responsive for fast exits, cheap
            // for services draining SQLite on shutdown.
            std::thread::sleep(interval);
            interval = (interval * 2).min(Duration::from_millis(200));
        }
        pidfd_signal(&fd, libc::SIGKILL)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < deadline {
            if live_pid(pid, start_time_unix_seconds).is_none() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        bail!("managed process {pid} did not exit after SIGKILL")
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::Duration;
    use anyhow::{Result, bail};

    pub fn ensure_supported() -> Result<()> {
        bail!(
            "server start/stop/restart require Linux pidfd process pinning to prevent PID-reuse signaling"
        );
    }

    /// /proc-less platforms only report whether the PID is alive; the saved
    /// start time cannot be rechecked, so start/stop stay fail-closed above.
    pub fn process_start_time(pid: u32) -> Option<u64> {
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
        let process_id = sysinfo::Pid::from_u32(pid);
        let mut system = System::new();
        system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[process_id]),
            true,
            ProcessRefreshKind::nothing(),
        );
        system
            .process(process_id)
            .filter(|process| process.exists())
            .map(|process| process.start_time())
            .filter(|start| *start > 0)
    }

    pub fn live_pid(pid: u32, start_time_unix_seconds: u64) -> Option<(u32, u64)> {
        match process_start_time(pid) {
            Some(start) if start == start_time_unix_seconds => Some((pid, start)),
            _ => None,
        }
    }

    pub fn terminate(_pid: u32, _start: u64, _grace: Duration) -> Result<()> {
        ensure_supported()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn tail_keeps_only_the_requested_newest_lines() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("server.log");
        let content: String = (1..=20).map(|line| format!("line {line}\n")).collect();
        fs::write(&path, content).unwrap();
        let tail = tail_text(&path, 3, false).unwrap();
        assert_eq!(tail, "line 18\nline 19\nline 20\n");
        let missing = tail_text(&temp.path().join("absent.log"), 5, false).unwrap();
        assert_eq!(missing, "");
    }

    #[test]
    fn serve_args_round_trip_through_saved_state() {
        let args = ServeArgs::default();
        let state = ServiceState {
            pid: 1,
            start_time_unix_seconds: 2,
            serve: args.clone(),
        };
        let parsed: ServiceState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        assert_eq!(parsed.serve, args);
        assert_eq!(
            ServeArgs::default().command_args_vec(),
            args.command_args_vec()
        );
    }
}
