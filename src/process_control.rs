//! Identity-checked process signaling for the HTTP control API.

use crate::model::ProcessIdentity;
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::io;
use std::sync::Arc;
#[cfg(target_os = "linux")]
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

/// Signals exposed to callers. Keep this list explicit; never accept an
/// arbitrary integer or a command string from the API.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ProcessSignal {
    Hup,
    Int,
    Term,
    Kill,
}

impl ProcessSignal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hup => "HUP",
            Self::Int => "INT",
            Self::Term => "TERM",
            Self::Kill => "KILL",
        }
    }

    #[cfg(target_os = "linux")]
    fn raw(self) -> libc::c_int {
        match self {
            Self::Hup => libc::SIGHUP,
            Self::Int => libc::SIGINT,
            Self::Term => libc::SIGTERM,
            Self::Kill => libc::SIGKILL,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProcessControlError {
    InvalidIdentity,
    ProcessNotFound,
    ProcessExited,
    IdentityChanged,
    IdentityUnavailable,
    PermissionDenied,
    Unsupported,
    AuditUnavailable,
    Failed(String),
}

/// The callback must durably record that the request was allowed before the
/// implementation sends a signal. Backends call it only after identity and
/// permission checks succeed.
pub trait ProcessSignalBackend: Send + Sync + 'static {
    fn send(
        &self,
        identity: ProcessIdentity,
        signal: ProcessSignal,
        on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
    ) -> Result<(), ProcessControlError>;
}

#[derive(Clone)]
pub struct ProcessControlService {
    backend: Arc<dyn ProcessSignalBackend>,
}

impl ProcessControlService {
    pub fn new(backend: impl ProcessSignalBackend) -> Self {
        Self {
            backend: Arc::new(backend),
        }
    }

    pub fn system() -> Self {
        Self::new(SystemProcessSignalBackend)
    }

    pub fn send(
        &self,
        identity: ProcessIdentity,
        signal: ProcessSignal,
        on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
    ) -> Result<(), ProcessControlError> {
        if identity.pid == 0 || identity.start_time_unix_seconds == 0 {
            return Err(ProcessControlError::InvalidIdentity);
        }
        self.backend.send(identity, signal, on_authorized)
    }
}

struct SystemProcessSignalBackend;

impl ProcessSignalBackend for SystemProcessSignalBackend {
    fn send(
        &self,
        identity: ProcessIdentity,
        signal: ProcessSignal,
        on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
    ) -> Result<(), ProcessControlError> {
        #[cfg(target_os = "linux")]
        {
            send_linux(identity, signal, on_authorized)
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            send_unix(identity, signal, on_authorized)
        }
        #[cfg(not(unix))]
        {
            let _ = (identity, signal, on_authorized);
            Err(ProcessControlError::Unsupported)
        }
    }
}

#[cfg(target_os = "linux")]
fn current_start_time(pid: u32) -> Result<u64, ProcessControlError> {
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
        .filter(|start_time| *start_time > 0)
        .ok_or(ProcessControlError::ProcessNotFound)
}

#[cfg(target_os = "linux")]
fn send_linux(
    identity: ProcessIdentity,
    signal: ProcessSignal,
    on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
) -> Result<(), ProcessControlError> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    let raw_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, identity.pid as libc::pid_t, 0u32) };
    if raw_fd < 0 {
        return Err(map_pidfd_open_error(io::Error::last_os_error()));
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd as libc::c_int) };

    verify_pidfd_identity(fd.as_raw_fd(), identity)?;
    on_authorized()?;

    // The pidfd pins the original kernel process, so PID reuse cannot redirect
    // this operation. Rechecking the visible identity also reports exits and
    // replacements that happened while the audit was being persisted.
    verify_pidfd_identity(fd.as_raw_fd(), identity)?;
    pidfd_send_signal(fd.as_raw_fd(), signal.raw()).map_err(map_pidfd_signal_error)
}

#[cfg(target_os = "linux")]
fn verify_pidfd_identity(
    fd: libc::c_int,
    identity: ProcessIdentity,
) -> Result<(), ProcessControlError> {
    // Signal 0 checks both existence and permission on the pidfd-pinned task.
    pidfd_send_signal(fd, 0).map_err(map_pidfd_signal_error)?;
    match current_start_time(identity.pid) {
        Ok(start_time) if start_time == identity.start_time_unix_seconds => Ok(()),
        Ok(_) => Err(ProcessControlError::IdentityChanged),
        Err(ProcessControlError::ProcessNotFound) => Err(ProcessControlError::IdentityUnavailable),
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn pidfd_send_signal(fd: libc::c_int, signal: libc::c_int) -> io::Result<()> {
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd,
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0u32,
        )
    };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn map_pidfd_open_error(error: io::Error) -> ProcessControlError {
    match error.raw_os_error() {
        Some(libc::ESRCH) => ProcessControlError::ProcessNotFound,
        Some(libc::EPERM) | Some(libc::EACCES) => ProcessControlError::PermissionDenied,
        Some(libc::ENOSYS) | Some(libc::EINVAL) => ProcessControlError::Unsupported,
        _ => ProcessControlError::Failed(error.to_string()),
    }
}

#[cfg(target_os = "linux")]
fn map_pidfd_signal_error(error: io::Error) -> ProcessControlError {
    match error.raw_os_error() {
        Some(libc::ESRCH) => ProcessControlError::ProcessExited,
        Some(libc::EPERM) | Some(libc::EACCES) => ProcessControlError::PermissionDenied,
        Some(libc::ENOSYS) | Some(libc::EINVAL) => ProcessControlError::Unsupported,
        _ => ProcessControlError::Failed(error.to_string()),
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn send_unix(
    _identity: ProcessIdentity,
    _signal: ProcessSignal,
    _on_authorized: &mut dyn FnMut() -> Result<(), ProcessControlError>,
) -> Result<(), ProcessControlError> {
    // This platform has no pidfd equivalent to pin the process instance across
    // audit I/O. Numeric-PID signaling would leave a reuse race after the final
    // identity check, so fail closed.
    Err(ProcessControlError::Unsupported)
}
