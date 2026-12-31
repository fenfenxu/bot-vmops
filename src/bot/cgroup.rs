//! Bounded cgroup v2 resource sampling.
//!
//! This module performs synchronous file reads and should be called from the
//! existing dedicated collector thread, never from a Tokio worker. It follows
//! only the selected process's unified cgroup membership and does not enumerate
//! sibling or descendant cgroups. Bot callers pass the associated PID; the
//! `/proc/self/cgroup` path is reserved for diagnostics.

use crate::model::{
    CgroupResourceMetrics, CgroupResourceScope, CgroupResourceUsage, CgroupUnavailableReason,
};
use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    time::Instant,
};

#[cfg(target_os = "linux")]
use crate::model::unix_ms;

#[cfg(unix)]
use std::{
    ffi::CString,
    fs::OpenOptions,
    os::{fd::AsRawFd, fd::FromRawFd, unix::ffi::OsStrExt, unix::fs::OpenOptionsExt},
};

/// Maximum bytes read from `/proc/self/cgroup`.
pub const MAX_PROC_CGROUP_BYTES: usize = 16 * 1024;
/// Maximum bytes read from the selected process's `/proc/<pid>/mountinfo`.
pub const MAX_MOUNTINFO_BYTES: usize = 128 * 1024;
/// Maximum number of mountinfo entries examined.
pub const MAX_MOUNTINFO_ENTRIES: usize = 256;
/// Maximum number of membership entries examined in `/proc/self/cgroup`.
pub const MAX_PROC_CGROUP_ENTRIES: usize = 256;
/// Maximum depth followed beneath the cgroup2 mount point.
pub const MAX_CGROUP_PATH_COMPONENTS: usize = 64;
/// Maximum bytes read from any cgroup statistic file.
pub const MAX_CGROUP_STAT_FILE_BYTES: usize = 16 * 1024;
/// The sampler reads exactly three statistic files in one cgroup directory.
pub const MAX_CGROUP_STAT_FILES: usize = 3;
/// Maximum combined bytes read from cgroup statistic files per sample.
pub const MAX_CGROUP_STAT_READ_BYTES: usize = 64 * 1024;
/// Keep one CPU baseline per registered Bot, with one extra slot for the
/// current-process diagnostic API. Bot registrations are capped at 128.
pub const MAX_CGROUP_CPU_BASELINES: usize = 129;

const CGROUP_CPU_STAT: &str = "cpu.stat";
const CGROUP_MEMORY_CURRENT: &str = "memory.current";
const CGROUP_MEMORY_MAX: &str = "memory.max";

#[derive(Debug, Default)]
pub struct CgroupV2Sampler {
    previous_cpu: HashMap<CpuSamplerKey, CpuBaseline>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum CpuSamplerKey {
    CurrentProcess,
    Bot(String),
}

#[derive(Debug)]
struct CpuBaseline {
    directory: PathBuf,
    usage_usec: u64,
    sampled_at: Instant,
}

#[derive(Debug)]
struct CgroupLocation {
    mount_point: PathBuf,
    mount_root: Option<PathBuf>,
    mount_components: Vec<std::ffi::OsString>,
    relative_components: Vec<std::ffi::OsString>,
    namespace_path: String,
}

#[derive(Debug)]
struct RawCgroupStats {
    cpu_usage_usec_total: u64,
    memory_current_bytes: u64,
    memory_limit_bytes: Option<u64>,
}

impl CgroupV2Sampler {
    /// Sample this process's cgroup from the host `/proc` view.
    ///
    /// On non-Linux platforms this returns `unavailable/unsupported_version`.
    /// The implementation retains a bounded counter baseline per Bot plus a
    /// separate baseline for this diagnostic API.
    pub fn sample_current(&mut self) -> CgroupResourceUsage {
        #[cfg(target_os = "linux")]
        {
            self.sample_from_proc_root(Path::new("/proc"), Instant::now(), unix_ms())
        }
        #[cfg(not(target_os = "linux"))]
        {
            self.reset_current_baseline();
            unavailable(CgroupUnavailableReason::UnsupportedVersion)
        }
    }

    /// Sample using an explicit proc root and time values.
    ///
    /// The explicit root is the fixture seam used by behavior tests. Production
    /// callers should use `sample_current`, which always reads `/proc`.
    pub fn sample_from_proc_root(
        &mut self,
        proc_root: &Path,
        sampled_at: Instant,
        sampled_at_unix_ms: u64,
    ) -> CgroupResourceUsage {
        self.sample_member(
            proc_root,
            "self",
            CpuSamplerKey::CurrentProcess,
            sampled_at,
            sampled_at_unix_ms,
        )
    }

    /// Sample the cgroup membership of a specific process from the caller's
    /// procfs view. `sampler_key` identifies the Bot whose CPU counter baseline
    /// is being updated; it is bounded to one entry per registered Bot.
    pub fn sample_process_from_proc_root(
        &mut self,
        proc_root: &Path,
        pid: u32,
        sampler_key: &str,
        sampled_at: Instant,
        sampled_at_unix_ms: u64,
    ) -> CgroupResourceUsage {
        if pid == 0 || !valid_sampler_key(sampler_key) {
            self.reset_baseline(sampler_key);
            return unavailable(CgroupUnavailableReason::UnsafePath);
        }
        self.sample_member(
            proc_root,
            &pid.to_string(),
            CpuSamplerKey::Bot(sampler_key.to_owned()),
            sampled_at,
            sampled_at_unix_ms,
        )
    }

    /// Sample a target process from the host `/proc` view on Linux. Other
    /// platforms report the cgroup version as unsupported without attempting
    /// to read the manager process's procfs membership.
    pub fn sample_process_current(
        &mut self,
        pid: u32,
        sampler_key: &str,
        sampled_at: Instant,
        sampled_at_unix_ms: u64,
    ) -> CgroupResourceUsage {
        #[cfg(target_os = "linux")]
        {
            self.sample_process_from_proc_root(
                Path::new("/proc"),
                pid,
                sampler_key,
                sampled_at,
                sampled_at_unix_ms,
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (pid, sampled_at, sampled_at_unix_ms);
            self.reset_baseline(sampler_key);
            unavailable(CgroupUnavailableReason::UnsupportedVersion)
        }
    }

    /// Forget a Bot's CPU baseline after a process-generation change or failed
    /// PID identity check, so the next available sample is a fresh baseline.
    pub fn reset_baseline(&mut self, sampler_key: &str) {
        self.previous_cpu
            .remove(&CpuSamplerKey::Bot(sampler_key.to_owned()));
    }

    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn reset_current_baseline(&mut self) {
        self.previous_cpu.remove(&CpuSamplerKey::CurrentProcess);
    }

    fn sample_member(
        &mut self,
        proc_root: &Path,
        member: &str,
        sampler_key: CpuSamplerKey,
        sampled_at: Instant,
        sampled_at_unix_ms: u64,
    ) -> CgroupResourceUsage {
        match self.read_sample(proc_root, member) {
            Ok((location, stats)) => {
                let directory = location.directory_path();
                let cpu_percent = self.cpu_percent(
                    &sampler_key,
                    directory,
                    stats.cpu_usage_usec_total,
                    sampled_at,
                );
                CgroupResourceUsage::Available {
                    metrics: CgroupResourceMetrics {
                        sampled_at_unix_ms,
                        scope: CgroupResourceScope::Current {
                            path: location.namespace_path,
                        },
                        cpu_usage_usec_total: stats.cpu_usage_usec_total,
                        cpu_percent,
                        memory_current_bytes: stats.memory_current_bytes,
                        memory_limit_bytes: stats.memory_limit_bytes,
                    },
                }
            }
            Err(reason) => {
                // Do not bridge an unavailable interval with a later counter
                // delta; the counter may have reset while it was unreadable.
                self.previous_cpu.remove(&sampler_key);
                unavailable(reason)
            }
        }
    }

    fn read_sample(
        &self,
        proc_root: &Path,
        member: &str,
    ) -> Result<(CgroupLocation, RawCgroupStats), CgroupUnavailableReason> {
        let cgroup_file = read_proc_file(
            &proc_root.join(member).join("cgroup"),
            MAX_PROC_CGROUP_BYTES,
        )?;
        let membership = parse_unified_membership(&cgroup_file)?;
        let mountinfo_file = read_proc_file(
            &proc_root.join(member).join("mountinfo"),
            MAX_MOUNTINFO_BYTES,
        )?;
        let mut location = resolve_cgroup_location(&membership, &mountinfo_file)?;
        if member != "self" {
            // Mount points in a target process's mountinfo are paths in that
            // process's mount namespace. Open from its procfs root so a private
            // cgroup mount is not accidentally resolved in ours.
            let (mount_point, mount_root, mount_components) =
                target_process_mount_path(proc_root, member, &location.mount_point)?;
            location.mount_point = mount_point;
            location.mount_root = Some(mount_root);
            location.mount_components = mount_components;
        }
        let stats = read_cgroup_stats(&location)?;
        Ok((location, stats))
    }

    fn cpu_percent(
        &mut self,
        sampler_key: &CpuSamplerKey,
        directory: PathBuf,
        usage_usec: u64,
        sampled_at: Instant,
    ) -> Option<f64> {
        let percent = self.previous_cpu.get(sampler_key).and_then(|previous| {
            if previous.directory != directory || usage_usec < previous.usage_usec {
                return None;
            }
            let elapsed = sampled_at.checked_duration_since(previous.sampled_at)?;
            if elapsed.is_zero() {
                return None;
            }
            let usage_delta_usec = usage_usec - previous.usage_usec;
            Some((usage_delta_usec as f64 / 1_000_000.0) / elapsed.as_secs_f64() * 100.0)
        });

        // Always replace the baseline. A lower counter, changed path or equal
        // timestamp therefore needs one new sample before a rate is available.
        if !self.previous_cpu.contains_key(sampler_key)
            && self.previous_cpu.len() >= MAX_CGROUP_CPU_BASELINES
            && let Some(oldest_key) = self
                .previous_cpu
                .iter()
                .min_by_key(|(_, baseline)| baseline.sampled_at)
                .map(|(key, _)| key.clone())
        {
            self.previous_cpu.remove(&oldest_key);
        }
        self.previous_cpu.insert(
            sampler_key.clone(),
            CpuBaseline {
                directory,
                usage_usec,
                sampled_at,
            },
        );
        percent
    }
}

fn target_process_mount_path(
    proc_root: &Path,
    member: &str,
    mount_point: &Path,
) -> Result<(PathBuf, PathBuf, Vec<std::ffi::OsString>), CgroupUnavailableReason> {
    let relative = mount_point
        .strip_prefix("/")
        .map_err(|_| CgroupUnavailableReason::UnsafePath)?;
    let components = validate_relative_path(relative)?;
    let root = proc_root.join(member).join("root");
    let path = components
        .iter()
        .fold(root.clone(), |path, component| path.join(component));
    Ok((path, root, components))
}

fn valid_sampler_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

impl CgroupLocation {
    fn directory_path(&self) -> PathBuf {
        self.relative_components
            .iter()
            .fold(self.mount_point.clone(), |path, component| {
                path.join(component)
            })
    }
}

fn unavailable(reason: CgroupUnavailableReason) -> CgroupResourceUsage {
    CgroupResourceUsage::Unavailable { reason }
}

fn read_proc_file(path: &Path, limit: usize) -> Result<String, CgroupUnavailableReason> {
    let file = File::open(path).map_err(classify_io_error)?;
    let bytes = read_limited(file, limit)?;
    String::from_utf8(bytes).map_err(|_| CgroupUnavailableReason::MalformedData)
}

fn read_limited(file: File, limit: usize) -> Result<Vec<u8>, CgroupUnavailableReason> {
    let mut bytes = Vec::with_capacity(limit.min(4096));
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(classify_io_error)?;
    if bytes.len() > limit {
        return Err(CgroupUnavailableReason::LimitExceeded);
    }
    Ok(bytes)
}

fn parse_unified_membership(cgroup_file: &str) -> Result<String, CgroupUnavailableReason> {
    let mut saw_legacy = false;
    for (index, line) in cgroup_file.lines().enumerate() {
        if index >= MAX_PROC_CGROUP_ENTRIES {
            return Err(CgroupUnavailableReason::LimitExceeded);
        }
        let mut fields = line.splitn(3, ':');
        let hierarchy = fields
            .next()
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        let controllers = fields
            .next()
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        let path = fields
            .next()
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        if hierarchy == "0" && controllers.is_empty() {
            return validate_absolute_path(path).map(|path| path.to_string_lossy().into_owned());
        }
        saw_legacy |= !controllers.is_empty() || hierarchy != "0";
    }
    if saw_legacy {
        Err(CgroupUnavailableReason::UnsupportedVersion)
    } else {
        Err(CgroupUnavailableReason::MissingData)
    }
}

fn resolve_cgroup_location(
    membership: &str,
    mountinfo: &str,
) -> Result<CgroupLocation, CgroupUnavailableReason> {
    let membership_path = validate_absolute_path(membership)?;
    let mounts = parse_cgroup2_mounts(mountinfo)?;
    let mut best: Option<(usize, CgroupLocation)> = None;

    for (mount_root, mount_point) in mounts {
        let Ok(relative) = membership_path.strip_prefix(&mount_root) else {
            continue;
        };
        let relative_components = validate_relative_path(relative)?;
        let specificity = mount_root.components().count();
        if best
            .as_ref()
            .is_none_or(|(best_specificity, _)| specificity > *best_specificity)
        {
            let mount_components = validate_relative_path(
                mount_point
                    .strip_prefix("/")
                    .map_err(|_| CgroupUnavailableReason::UnsafePath)?,
            )?;
            best = Some((
                specificity,
                CgroupLocation {
                    mount_point,
                    mount_root: None,
                    mount_components,
                    relative_components,
                    namespace_path: membership.to_owned(),
                },
            ));
        }
    }
    best.map(|(_, location)| location)
        .ok_or(CgroupUnavailableReason::MissingData)
}

fn parse_cgroup2_mounts(
    mountinfo: &str,
) -> Result<Vec<(PathBuf, PathBuf)>, CgroupUnavailableReason> {
    let mut mounts = Vec::new();
    for (index, line) in mountinfo.lines().enumerate() {
        if index >= MAX_MOUNTINFO_ENTRIES {
            return Err(CgroupUnavailableReason::LimitExceeded);
        }
        let fields = line.split_ascii_whitespace().collect::<Vec<_>>();
        let Some(separator) = fields.iter().position(|field| *field == "-") else {
            continue;
        };
        if fields.get(separator + 1) != Some(&"cgroup2") {
            continue;
        }
        let root = fields
            .get(3)
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        let mount_point = fields
            .get(4)
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        let root = unescape_mount_field(root)?;
        let mount_point = unescape_mount_field(mount_point)?;
        mounts.push((
            validate_absolute_path(&root)?,
            validate_absolute_path(&mount_point)?,
        ));
    }
    Ok(mounts)
}

fn unescape_mount_field(field: &str) -> Result<String, CgroupUnavailableReason> {
    let bytes = field.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'\\' {
            decoded.push(bytes[index]);
            index += 1;
            continue;
        }
        let escape = bytes
            .get(index + 1..index + 4)
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        let value = match escape {
            b"040" => b' ',
            b"011" => b'\t',
            b"012" => b'\n',
            b"134" => b'\\',
            _ => return Err(CgroupUnavailableReason::MalformedData),
        };
        decoded.push(value);
        index += 4;
    }
    String::from_utf8(decoded).map_err(|_| CgroupUnavailableReason::MalformedData)
}

fn validate_absolute_path(path: &str) -> Result<PathBuf, CgroupUnavailableReason> {
    if !path.starts_with('/') || path.contains('\0') {
        return Err(CgroupUnavailableReason::UnsafePath);
    }
    if path == "/" {
        return Ok(PathBuf::from(path));
    }
    let raw_components = path.strip_prefix('/').expect("leading slash checked");
    if raw_components
        .split('/')
        .any(|component| component.is_empty() || component == "." || component == "..")
    {
        return Err(CgroupUnavailableReason::UnsafePath);
    }
    let component_count = raw_components.split('/').count();
    if component_count > MAX_CGROUP_PATH_COMPONENTS {
        return Err(CgroupUnavailableReason::LimitExceeded);
    }
    Ok(PathBuf::from(path))
}

fn validate_relative_path(path: &Path) -> Result<Vec<std::ffi::OsString>, CgroupUnavailableReason> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(value) => components.push(value.to_os_string()),
            Component::CurDir
            | Component::ParentDir
            | Component::RootDir
            | Component::Prefix(_) => {
                return Err(CgroupUnavailableReason::UnsafePath);
            }
        }
        if components.len() > MAX_CGROUP_PATH_COMPONENTS {
            return Err(CgroupUnavailableReason::LimitExceeded);
        }
    }
    Ok(components)
}

fn read_cgroup_stats(location: &CgroupLocation) -> Result<RawCgroupStats, CgroupUnavailableReason> {
    #[cfg(unix)]
    {
        let directory = if let Some(root) = &location.mount_root {
            let mut directory = open_target_process_root(root).map_err(classify_io_error)?;
            for component in location
                .mount_components
                .iter()
                .chain(&location.relative_components)
            {
                directory = open_cgroup_directory_component(&directory, component)?;
            }
            directory
        } else {
            let mut directory = open_directory(&location.mount_point).map_err(classify_io_error)?;
            for component in &location.relative_components {
                directory = open_cgroup_directory_component(&directory, component)?;
            }
            directory
        };

        let cpu_stat = read_stat_file(&directory, CGROUP_CPU_STAT)?;
        let memory_current = read_stat_file(&directory, CGROUP_MEMORY_CURRENT)?;
        let memory_max = read_stat_file(&directory, CGROUP_MEMORY_MAX)?;
        let total_read = cpu_stat.len() + memory_current.len() + memory_max.len();
        if total_read > MAX_CGROUP_STAT_READ_BYTES {
            return Err(CgroupUnavailableReason::LimitExceeded);
        }
        let cpu_stat =
            String::from_utf8(cpu_stat).map_err(|_| CgroupUnavailableReason::MalformedData)?;
        let memory_current = String::from_utf8(memory_current)
            .map_err(|_| CgroupUnavailableReason::MalformedData)?;
        let memory_max =
            String::from_utf8(memory_max).map_err(|_| CgroupUnavailableReason::MalformedData)?;

        Ok(RawCgroupStats {
            cpu_usage_usec_total: parse_cpu_usage_usec(&cpu_stat)?,
            memory_current_bytes: parse_decimal(&memory_current)?,
            memory_limit_bytes: parse_memory_limit(&memory_max)?,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = location;
        Err(CgroupUnavailableReason::UnsupportedVersion)
    }
}

#[cfg(unix)]
fn open_cgroup_directory_component(
    directory: &File,
    component: &std::ffi::OsStr,
) -> Result<File, CgroupUnavailableReason> {
    let name =
        CString::new(component.as_bytes()).map_err(|_| CgroupUnavailableReason::UnsafePath)?;
    openat_file(directory, &name, libc::O_RDONLY | libc::O_DIRECTORY).map_err(classify_io_error)
}

#[cfg(unix)]
fn open_directory(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW);
    options.open(path)
}

#[cfg(unix)]
fn open_target_process_root(path: &Path) -> io::Result<File> {
    // `/proc/<pid>/root` is a procfs magic link. Follow that one link to enter
    // the target namespace, then resolve every mountpoint component with
    // `openat` and `O_NOFOLLOW` below.
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY);
    options.open(path)
}

#[cfg(unix)]
fn openat_file(directory: &File, name: &CString, extra_flags: i32) -> io::Result<File> {
    // SAFETY: `directory` owns a live descriptor and `name` is a NUL-terminated
    // CString. The returned descriptor is transferred into `File` exactly once.
    let descriptor = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            name.as_ptr(),
            libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | extra_flags,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` returned a new owned descriptor.
    Ok(unsafe { File::from_raw_fd(descriptor) })
}

#[cfg(unix)]
fn read_stat_file(directory: &File, name: &str) -> Result<Vec<u8>, CgroupUnavailableReason> {
    let name = CString::new(name).expect("static cgroup file names contain no NUL");
    let file = openat_file(directory, &name, libc::O_RDONLY).map_err(classify_io_error)?;
    read_limited(file, MAX_CGROUP_STAT_FILE_BYTES)
}

fn parse_cpu_usage_usec(cpu_stat: &str) -> Result<u64, CgroupUnavailableReason> {
    let mut usage = None;
    for line in cpu_stat.lines() {
        let mut fields = line.split_ascii_whitespace();
        if fields.next() != Some("usage_usec") {
            continue;
        }
        if usage.is_some() {
            return Err(CgroupUnavailableReason::MalformedData);
        }
        let value = fields
            .next()
            .ok_or(CgroupUnavailableReason::MalformedData)?;
        if fields.next().is_some() {
            return Err(CgroupUnavailableReason::MalformedData);
        }
        usage = Some(parse_u64(value)?);
    }
    usage.ok_or(CgroupUnavailableReason::MissingData)
}

fn parse_decimal(value: &str) -> Result<u64, CgroupUnavailableReason> {
    let mut fields = value.split_ascii_whitespace();
    let value = fields
        .next()
        .ok_or(CgroupUnavailableReason::MalformedData)?;
    if fields.next().is_some() {
        return Err(CgroupUnavailableReason::MalformedData);
    }
    parse_u64(value)
}

fn parse_memory_limit(value: &str) -> Result<Option<u64>, CgroupUnavailableReason> {
    let value = value.trim();
    if value == "max" {
        Ok(None)
    } else {
        parse_decimal(value).map(Some)
    }
}

fn parse_u64(value: &str) -> Result<u64, CgroupUnavailableReason> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(CgroupUnavailableReason::MalformedData);
    }
    value
        .parse()
        .map_err(|_| CgroupUnavailableReason::MalformedData)
}

fn classify_io_error(error: io::Error) -> CgroupUnavailableReason {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return CgroupUnavailableReason::PermissionDenied;
    }
    if error.kind() == io::ErrorKind::NotFound {
        return CgroupUnavailableReason::MissingData;
    }
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) {
        return CgroupUnavailableReason::UnsafePath;
    }
    CgroupUnavailableReason::IoError
}

#[cfg(test)]
mod tests {
    use super::{classify_io_error, parse_cpu_usage_usec, parse_memory_limit};
    use crate::model::CgroupUnavailableReason;
    use std::io;

    #[test]
    fn parser_rejects_duplicate_cpu_counters_and_parses_unlimited_memory() {
        assert_eq!(
            parse_cpu_usage_usec("usage_usec 10\nusage_usec 11\n"),
            Err(CgroupUnavailableReason::MalformedData),
        );
        assert_eq!(parse_memory_limit("max\n"), Ok(None));
    }

    #[test]
    fn permission_errors_are_reported_as_unavailable() {
        assert_eq!(
            classify_io_error(io::Error::from(io::ErrorKind::PermissionDenied)),
            CgroupUnavailableReason::PermissionDenied,
        );
    }
}
