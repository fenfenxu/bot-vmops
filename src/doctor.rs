use crate::{
    config::{RuntimePathOptions, RuntimePaths},
    model::unix_ms,
};
use serde::Serialize;
use std::{
    env, fs,
    io::{self, ErrorKind},
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub const DOCTOR_MAX_CHECKS: usize = 8;
const MAX_FIELD_CHARS: usize = 256;
const DEFAULT_PORT: u16 = 9876;
const MANAGER_CANDIDATE_TIMEOUT: Duration = Duration::from_millis(100);
const MANAGER_TOTAL_TIMEOUT: Duration = Duration::from_millis(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    Available,
    Unavailable,
    Unsupported,
}

impl CheckStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Unavailable => "unavailable",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct DoctorCheck {
    pub id: &'static str,
    pub status: CheckStatus,
    pub target: Option<String>,
    pub evidence: String,
    pub recommendation: String,
}

#[derive(Debug, Serialize)]
pub struct DoctorReport {
    pub status: CheckStatus,
    pub version: &'static str,
    pub checked_at_unix_ms: u64,
    pub checks: Vec<DoctorCheck>,
}

/// Probe inputs are explicit so tests can exercise capability states using fixtures.
#[derive(Debug, Clone)]
pub struct DoctorInputs {
    pub os: String,
    pub architecture: String,
    pub proc_root: PathBuf,
    pub sys_root: PathBuf,
    pub config_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub state_dir: Option<PathBuf>,
    pub config_dir_explicit: bool,
    pub path_resolution_error: Option<String>,
    pub service_port: SocketAddr,
    pub system_manager_socket: PathBuf,
    pub user_manager_socket: Option<PathBuf>,
}

impl DoctorInputs {
    pub fn current(config_dir: Option<&Path>, token_file: Option<&Path>) -> Self {
        let config_dir_explicit = config_dir.is_some();
        let token_file_explicit = token_file.is_some();
        let paths = RuntimePaths::resolve(RuntimePathOptions {
            config_dir: config_dir.map(Path::to_path_buf),
            token_file: token_file.map(Path::to_path_buf),
            ..RuntimePathOptions::default()
        });
        let (config_dir, data_dir, state_dir, path_resolution_error) = match paths {
            Ok(paths) => {
                let config_dir = if token_file_explicit && !config_dir_explicit {
                    paths.token_file.parent().map(Path::to_path_buf)
                } else {
                    Some(paths.config_dir)
                };
                let data_dir = paths
                    .history_db
                    .parent()
                    .map(Path::to_path_buf)
                    .or(Some(paths.data_dir));
                (config_dir, data_dir, Some(paths.log_dir), None)
            }
            Err(error) => (None, None, None, Some(format!("{error:#}"))),
        };
        let user_manager_socket = env::var_os("XDG_RUNTIME_DIR")
            .filter(|value| !value.is_empty())
            .map(|runtime_dir| PathBuf::from(runtime_dir).join("systemd/private"));

        Self {
            os: env::consts::OS.to_owned(),
            architecture: env::consts::ARCH.to_owned(),
            proc_root: PathBuf::from("/proc"),
            sys_root: PathBuf::from("/sys"),
            config_dir,
            data_dir,
            state_dir,
            config_dir_explicit,
            path_resolution_error,
            service_port: SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)),
            system_manager_socket: PathBuf::from("/run/systemd/private"),
            user_manager_socket,
        }
    }
}

pub fn inspect(config_dir: Option<&Path>, token_file: Option<&Path>) -> DoctorReport {
    inspect_with(DoctorInputs::current(config_dir, token_file))
}

pub fn inspect_with(inputs: DoctorInputs) -> DoctorReport {
    let mut checks = Vec::with_capacity(DOCTOR_MAX_CHECKS);
    checks.push(check_platform(&inputs.os, &inputs.architecture));
    checks.push(check_kernel_tree(
        "proc",
        &inputs.os,
        &inputs.proc_root,
        "self",
    ));
    checks.push(check_kernel_tree(
        "sys",
        &inputs.os,
        &inputs.sys_root,
        "devices",
    ));
    checks.push(check_application_directory(
        "config_dir",
        inputs.config_dir.as_deref(),
        !inputs.config_dir_explicit,
        inputs.path_resolution_error.as_deref(),
    ));
    checks.push(check_application_directory(
        "data_dir",
        inputs.data_dir.as_deref(),
        true,
        inputs.path_resolution_error.as_deref(),
    ));
    checks.push(check_application_directory(
        "state_dir",
        inputs.state_dir.as_deref(),
        true,
        inputs.path_resolution_error.as_deref(),
    ));
    checks.push(check_port(inputs.service_port));
    checks.push(check_process_manager(
        &inputs.os,
        &inputs.system_manager_socket,
        inputs.user_manager_socket.as_deref(),
    ));

    debug_assert_eq!(checks.len(), DOCTOR_MAX_CHECKS);
    let status = if checks
        .iter()
        .find(|check| check.id == "platform")
        .is_some_and(|check| check.status == CheckStatus::Unsupported)
    {
        CheckStatus::Unsupported
    } else if checks
        .iter()
        .any(|check| check.status == CheckStatus::Unavailable)
    {
        CheckStatus::Unavailable
    } else if checks
        .iter()
        .any(|check| check.status == CheckStatus::Unsupported)
    {
        CheckStatus::Unsupported
    } else {
        CheckStatus::Available
    };

    DoctorReport {
        status,
        version: env!("CARGO_PKG_VERSION"),
        checked_at_unix_ms: unix_ms(),
        checks,
    }
}

fn check_platform(os: &str, architecture: &str) -> DoctorCheck {
    let supported = os == "linux" && matches!(architecture, "x86_64" | "aarch64");
    make_check(
        "platform",
        if supported {
            CheckStatus::Available
        } else {
            CheckStatus::Unsupported
        },
        None,
        format!(
            "OS={os}; architecture={architecture}; supported targets are Linux x86_64 and aarch64"
        ),
        if supported {
            "No action required.".into()
        } else {
            "Run on Linux x86_64 or aarch64 for a supported deployment target.".into()
        },
    )
}

fn check_kernel_tree(id: &'static str, os: &str, root: &Path, required_entry: &str) -> DoctorCheck {
    let target = display_path(root);
    if os != "linux" {
        return make_check(
            id,
            CheckStatus::Unsupported,
            Some(target),
            "Linux kernel filesystem probe is not supported on this OS.".into(),
            "Run this check on the Linux host where the service will run.".into(),
        );
    }

    match fs::symlink_metadata(root) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return make_check(
                id,
                CheckStatus::Unavailable,
                Some(target),
                "path is not a visible, non-symbolic-link directory".into(),
                "Expose the expected Linux kernel filesystem at this path.".into(),
            );
        }
        Err(error) => {
            return make_check(
                id,
                CheckStatus::Unavailable,
                Some(target),
                format!("directory probe: {}", error_kind(&error)),
                "Expose the Linux kernel filesystem to this process and check its mount permissions."
                    .into(),
            );
        }
    }

    if let Err(error) = read_directory(root) {
        return make_check(
            id,
            CheckStatus::Unavailable,
            Some(target),
            format!("root directory cannot be read: {}", error_kind(&error)),
            "Grant this process read/search access to the Linux kernel filesystem.".into(),
        );
    }

    let entry = root.join(required_entry);
    match fs::metadata(&entry) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return make_check(
                id,
                CheckStatus::Unavailable,
                Some(target),
                format!("required entry `{required_entry}` is not a directory"),
                "Expose the expected Linux kernel filesystem entry to this process.".into(),
            );
        }
        Err(error) => {
            return make_check(
                id,
                CheckStatus::Unavailable,
                Some(target),
                format!("required entry `{required_entry}`: {}", error_kind(&error)),
                "Expose the Linux kernel filesystem to this process and check its mount permissions."
                    .into(),
            );
        }
    }
    if let Err(error) = read_directory(&entry) {
        return make_check(
            id,
            CheckStatus::Unavailable,
            Some(target),
            format!(
                "required entry `{required_entry}` cannot be read: {}",
                error_kind(&error)
            ),
            "Grant this process read/search access to the required kernel filesystem entry.".into(),
        );
    }

    make_check(
        id,
        CheckStatus::Available,
        Some(target),
        format!("root and required entry `{required_entry}` are readable directories"),
        "No action required.".into(),
    )
}

fn read_directory(path: &Path) -> io::Result<()> {
    drop(fs::read_dir(path)?);
    Ok(())
}

fn check_application_directory(
    id: &'static str,
    path: Option<&Path>,
    may_create_by_default: bool,
    resolution_error: Option<&str>,
) -> DoctorCheck {
    let Some(path) = path else {
        let detail = resolution_error.unwrap_or("directory location is unavailable");
        return make_check(
            id,
            CheckStatus::Unavailable,
            None,
            format!("cannot resolve directory: {}", bounded(detail)),
            "Set HOME and absolute XDG directory variables, or pass an absolute --config-dir."
                .into(),
        );
    };

    let target = display_path(path);
    match fs::symlink_metadata(path) {
        Ok(metadata) => check_existing_directory(id, path, metadata, Some(target)),
        Err(error) if error.kind() == ErrorKind::NotFound && may_create_by_default => {
            let Some(ancestor) = nearest_existing_directory(path) else {
                return make_check(
                    id,
                    CheckStatus::Unavailable,
                    Some(target),
                    "no existing parent directory was found".into(),
                    "Create the parent directories with private ownership and permissions.".into(),
                );
            };
            match fs::metadata(&ancestor) {
                Ok(metadata) if metadata.is_dir() => {
                    if directory_accessible(&ancestor, false) {
                        make_check(
                            id,
                            CheckStatus::Available,
                            Some(target),
                            format!(
                                "directory is absent; existing parent `{}` is writable for default creation",
                                display_path(&ancestor)
                            ),
                            "No action required; the service can create this default directory with private permissions.".into(),
                        )
                    } else {
                        make_check(
                            id,
                            CheckStatus::Unavailable,
                            Some(target),
                            "directory is absent and its existing parent is not writable/searchable".into(),
                            "Choose a writable XDG directory or create the application directory with owner-only permissions.".into(),
                        )
                    }
                }
                Ok(_) => make_check(
                    id,
                    CheckStatus::Unavailable,
                    Some(target),
                    "nearest existing parent is not a directory".into(),
                    "Choose a writable directory path on a filesystem.".into(),
                ),
                Err(parent_error) => make_check(
                    id,
                    CheckStatus::Unavailable,
                    Some(target),
                    format!("parent directory probe: {}", error_kind(&parent_error)),
                    "Check parent directory visibility and permissions.".into(),
                ),
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => make_check(
            id,
            CheckStatus::Unavailable,
            Some(target),
            "explicit directory does not exist".into(),
            "Create the explicit directory with owner-only read, write, and search permissions."
                .into(),
        ),
        Err(error) => make_check(
            id,
            CheckStatus::Unavailable,
            Some(target),
            format!("directory probe: {}", error_kind(&error)),
            "Check directory visibility and permissions.".into(),
        ),
    }
}

fn check_existing_directory(
    id: &'static str,
    path: &Path,
    metadata: fs::Metadata,
    target: Option<String>,
) -> DoctorCheck {
    if metadata.file_type().is_symlink() {
        return make_check(
            id,
            CheckStatus::Unavailable,
            target,
            "application directory is a symbolic link".into(),
            "Use a real directory owned by the service user.".into(),
        );
    }
    if !metadata.is_dir() {
        return make_check(
            id,
            CheckStatus::Unavailable,
            target,
            "path exists but is not a directory".into(),
            "Choose or create a directory for this runtime path.".into(),
        );
    }
    if !secure_directory_mode(&metadata) {
        return make_check(
            id,
            CheckStatus::Unavailable,
            target,
            "directory must grant owner read/write/search and must not be group/other writable"
                .into(),
            "Set the directory mode to 0700 and ensure the service user owns it.".into(),
        );
    }
    if !directory_accessible(path, true) {
        return make_check(
            id,
            CheckStatus::Unavailable,
            target,
            "directory is not accessible for read/write/search by this process".into(),
            "Grant the service user read, write, and search access to the directory.".into(),
        );
    }
    match fs::read_dir(path) {
        Ok(_) => make_check(
            id,
            CheckStatus::Available,
            target,
            "existing directory has private permissions and is readable/writable".into(),
            "No action required.".into(),
        ),
        Err(error) => make_check(
            id,
            CheckStatus::Unavailable,
            target,
            format!("directory listing probe: {}", error_kind(&error)),
            "Grant the service user read and search access to the directory.".into(),
        ),
    }
}

fn check_port(address: SocketAddr) -> DoctorCheck {
    let target = address.to_string();
    match TcpListener::bind(address) {
        Ok(listener) => {
            drop(listener);
            make_check(
                "service_port",
                CheckStatus::Available,
                Some(target),
                "loopback bind succeeded; the probe released the socket immediately".into(),
                "No action required.".into(),
            )
        }
        Err(error) if error.kind() == ErrorKind::Unsupported => make_check(
            "service_port",
            CheckStatus::Unsupported,
            Some(target),
            format!("loopback bind probe: {}", error_kind(&error)),
            "Use a platform with local TCP loopback support.".into(),
        ),
        Err(error) => make_check(
            "service_port",
            CheckStatus::Unavailable,
            Some(target),
            if error.kind() == ErrorKind::AddrInUse {
                "loopback port is already in use".into()
            } else {
                format!("loopback bind probe: {}", error_kind(&error))
            },
            "Stop the process using this port or configure the service to use another available loopback port.".into(),
        ),
    }
}

fn check_process_manager(
    os: &str,
    system_socket: &Path,
    user_socket: Option<&Path>,
) -> DoctorCheck {
    if os != "linux" {
        return make_check(
            "process_manager",
            CheckStatus::Unsupported,
            None,
            "this probe checks Linux systemd sockets only".into(),
            "Use the platform's native service manager or run the application in foreground mode."
                .into(),
        );
    }

    let candidates = [Some(system_socket), user_socket];
    let mut denied = false;
    let mut timed_out = false;
    let mut queue_full = false;
    let mut last_error = None;
    let mut last_target = system_socket;
    let total_deadline = Instant::now() + MANAGER_TOTAL_TIMEOUT;
    for path in candidates.into_iter().flatten() {
        let now = Instant::now();
        if now >= total_deadline {
            timed_out = true;
            break;
        }
        last_target = path;
        let candidate_deadline = (now + MANAGER_CANDIDATE_TIMEOUT).min(total_deadline);
        match connect_unix_nonblocking(path, candidate_deadline) {
            Ok(()) => {
                return make_check(
                    "process_manager",
                    CheckStatus::Available,
                    Some(display_path(path)),
                    "connected to a systemd manager socket and closed without sending a request"
                        .into(),
                    "No action required.".into(),
                );
            }
            Err(error) if error.kind() == ErrorKind::TimedOut => timed_out = true,
            Err(error) if error.kind() == ErrorKind::WouldBlock => queue_full = true,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => denied = true,
            Err(error) => last_error = Some(error_kind(&error)),
        }
    }
    make_check(
        "process_manager",
        CheckStatus::Unavailable,
        Some(display_path(last_target)),
        if timed_out {
            "systemd manager socket connection timed out within the bounded probe window".into()
        } else if queue_full {
            "systemd manager socket accept backlog is full; the nonblocking connect would block"
                .into()
        } else if denied {
            "systemd socket exists but access was denied".into()
        } else if let Some(error) = last_error {
            format!("no accessible systemd manager socket was found ({error})")
        } else {
            "no accessible systemd manager socket was found".into()
        },
        "Use foreground serve mode or configure an accessible process supervisor.".into(),
    )
}

fn connect_unix_nonblocking(path: &Path, deadline: Instant) -> io::Result<()> {
    use std::os::{fd::AsRawFd, fd::FromRawFd, fd::OwnedFd, unix::ffi::OsStrExt};

    let path_bytes = path.as_os_str().as_bytes();
    if path_bytes.contains(&0) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Unix socket path contains a null byte",
        ));
    }
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if path_bytes.len() >= address.sun_path.len() {
        return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
    }
    address.sun_family = libc::AF_UNIX as _;
    for (target, source) in address.sun_path.iter_mut().zip(path_bytes) {
        *target = *source as libc::c_char;
    }
    address.sun_path[path_bytes.len()] = 0;
    let address_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + path_bytes.len() + 1)
        as libc::socklen_t;
    #[cfg(target_os = "macos")]
    {
        address.sun_len = address_len as u8;
    }

    let raw_fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if raw_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    if unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(socket.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }

    let result = unsafe {
        libc::connect(
            socket.as_raw_fd(),
            (&address as *const libc::sockaddr_un).cast::<libc::sockaddr>(),
            address_len,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if !connect_is_pending(&error) {
        return Err(error);
    }

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "Unix socket connect probe timed out",
            ));
        }
        let timeout_ms = (remaining.as_nanos().saturating_add(999_999) / 1_000_000)
            .min(libc::c_int::MAX as u128) as libc::c_int;
        let mut descriptor = libc::pollfd {
            fd: socket.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut descriptor, 1, timeout_ms) };
        if ready == 0 {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "Unix socket connect probe timed out",
            ));
        }
        if ready < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }

        let mut socket_error: libc::c_int = 0;
        let mut socket_error_len = std::mem::size_of_val(&socket_error) as libc::socklen_t;
        let result = unsafe {
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&mut socket_error as *mut libc::c_int).cast(),
                &mut socket_error_len,
            )
        };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        if socket_error == 0 {
            return Ok(());
        }
        let error = io::Error::from_raw_os_error(socket_error);
        if connect_is_pending(&error) {
            continue;
        }
        return Err(error);
    }
}

fn connect_is_pending(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::EINPROGRESS | libc::EALREADY | libc::EINTR)
    )
}

fn nearest_existing_directory(path: &Path) -> Option<PathBuf> {
    let mut candidate = path.parent()?;
    loop {
        match fs::symlink_metadata(candidate) {
            Ok(_) => return Some(candidate.to_path_buf()),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                candidate = candidate.parent()?;
            }
            Err(_) => return Some(candidate.to_path_buf()),
        }
    }
}

#[cfg(unix)]
fn secure_directory_mode(metadata: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let mode = metadata.permissions().mode();
    mode & 0o700 == 0o700 && mode & 0o022 == 0
}

#[cfg(not(unix))]
fn secure_directory_mode(metadata: &fs::Metadata) -> bool {
    !metadata.permissions().readonly()
}

fn directory_accessible(path: &Path, require_read: bool) -> bool {
    #[cfg(unix)]
    {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mut mode = libc::W_OK | libc::X_OK;
        if require_read {
            mode |= libc::R_OK;
        }
        unsafe { libc::access(path.as_ptr(), mode) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, require_read);
        true
    }
}

fn make_check(
    id: &'static str,
    status: CheckStatus,
    target: Option<String>,
    evidence: String,
    recommendation: String,
) -> DoctorCheck {
    DoctorCheck {
        id,
        status,
        target: target.map(|value| bounded(&value)),
        evidence: bounded(&evidence),
        recommendation: bounded(&recommendation),
    }
}

fn display_path(path: &Path) -> String {
    bounded(&path.to_string_lossy())
}

fn bounded(value: &str) -> String {
    value.chars().take(MAX_FIELD_CHARS).collect()
}

fn error_kind(error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::PermissionDenied => "permission denied".into(),
        ErrorKind::NotFound => "not found".into(),
        ErrorKind::ConnectionRefused => "connection refused".into(),
        ErrorKind::WouldBlock => "operation would block".into(),
        ErrorKind::TimedOut => "timed out".into(),
        other => format!("probe failed ({other:?})"),
    }
}
