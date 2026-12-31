use anyhow::{Context, Result, ensure};
use std::{
    env,
    ffi::OsString,
    fs,
    net::SocketAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::Duration,
};

const APP_DIRECTORY: &str = "bot-vm-ops";
const TOKEN_FILE_NAME: &str = "token";
const HISTORY_FILE_NAME: &str = "history.sqlite";

pub const DEFAULT_TOKIO_WORKER_THREADS: u16 = 1;
pub const MIN_TOKIO_WORKER_THREADS: i64 = 1;
pub const MAX_TOKIO_WORKER_THREADS: i64 = 8;
pub const DEFAULT_MAX_STREAM_CONNECTIONS: u16 = 32;
pub const MIN_MAX_STREAM_CONNECTIONS: i64 = 1;
pub const MAX_MAX_STREAM_CONNECTIONS: i64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamLimitConfig {
    max_connections: usize,
}

impl StreamLimitConfig {
    pub fn new(max_connections: u16) -> Result<Self> {
        let max_connections = i64::from(max_connections);
        ensure!(
            (MIN_MAX_STREAM_CONNECTIONS..=MAX_MAX_STREAM_CONNECTIONS).contains(&max_connections),
            "maximum stream connections must be between {MIN_MAX_STREAM_CONNECTIONS} and {MAX_MAX_STREAM_CONNECTIONS}"
        );
        Ok(Self {
            max_connections: usize::try_from(max_connections)?,
        })
    }

    pub fn max_connections(self) -> usize {
        self.max_connections
    }
}

impl Default for StreamLimitConfig {
    fn default() -> Self {
        Self {
            max_connections: usize::from(DEFAULT_MAX_STREAM_CONNECTIONS),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokioRuntimeConfig {
    worker_threads: usize,
}

impl TokioRuntimeConfig {
    pub fn new(worker_threads: u16) -> Result<Self> {
        let worker_threads = i64::from(worker_threads);
        ensure!(
            (MIN_TOKIO_WORKER_THREADS..=MAX_TOKIO_WORKER_THREADS).contains(&worker_threads),
            "Tokio worker threads must be between {MIN_TOKIO_WORKER_THREADS} and {MAX_TOKIO_WORKER_THREADS}"
        );
        Ok(Self {
            worker_threads: usize::try_from(worker_threads)?,
        })
    }

    pub fn worker_threads(self) -> usize {
        self.worker_threads
    }

    pub fn uses_multi_thread(self) -> bool {
        self.worker_threads > 1
    }
}

impl Default for TokioRuntimeConfig {
    fn default() -> Self {
        Self {
            worker_threads: usize::from(DEFAULT_TOKIO_WORKER_THREADS),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RuntimePathOptions {
    pub config_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub log_dir: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
    pub history_db: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct RuntimePaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
    pub token_file: PathBuf,
    pub history_db: PathBuf,
    explicit_config_dir: bool,
    explicit_data_dir: bool,
    explicit_log_dir: bool,
    explicit_token_file: bool,
    explicit_history_db: bool,
}

impl RuntimePaths {
    pub fn resolve(options: RuntimePathOptions) -> Result<Self> {
        let cwd = env::current_dir().context("cannot read current directory")?;
        Self::resolve_with(options, |name| env::var_os(name), &cwd)
    }

    pub fn resolve_with<F>(options: RuntimePathOptions, environment: F, cwd: &Path) -> Result<Self>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        let explicit_config_dir = options.config_dir.is_some();
        let explicit_data_dir = options.data_dir.is_some();
        let explicit_log_dir = options.log_dir.is_some();
        let explicit_token_file = options.token_file.is_some();
        let explicit_history_db = options.history_db.is_some();

        let config_dir = resolve_user_directory(
            options.config_dir.as_deref(),
            "XDG_CONFIG_HOME",
            &[".config"],
            &environment,
            cwd,
        )?;
        let data_dir = resolve_user_directory(
            options.data_dir.as_deref(),
            "XDG_DATA_HOME",
            &[".local", "share"],
            &environment,
            cwd,
        )?;
        let token_file = options
            .token_file
            .as_deref()
            .map(|path| absolute_path(path, cwd))
            .unwrap_or_else(|| config_dir.join(TOKEN_FILE_NAME));
        let log_dir = if let Some(path) = options.log_dir.as_deref() {
            absolute_path(path, cwd)
        } else if explicit_token_file {
            token_file.parent().unwrap_or(cwd).to_path_buf()
        } else {
            resolve_user_directory(
                None,
                "XDG_STATE_HOME",
                &[".local", "state"],
                &environment,
                cwd,
            )?
        };
        let history_db = if let Some(path) = options.history_db.as_deref() {
            absolute_path(path, cwd)
        } else if explicit_data_dir {
            data_dir.join(HISTORY_FILE_NAME)
        } else if explicit_token_file {
            token_file.parent().unwrap_or(cwd).join(HISTORY_FILE_NAME)
        } else {
            data_dir.join(HISTORY_FILE_NAME)
        };

        Ok(Self {
            config_dir,
            data_dir,
            log_dir,
            token_file,
            history_db,
            explicit_config_dir,
            explicit_data_dir,
            explicit_log_dir,
            explicit_token_file,
            explicit_history_db,
        })
    }

    /// Prepare only the standard XDG locations automatically. Explicit
    /// directories must already exist; the legacy --token-file path retains
    /// its historical behavior of creating its parent directory.
    pub fn prepare_for_serve(&mut self) -> Result<()> {
        if self.explicit_config_dir {
            self.config_dir = validate_directory(&self.config_dir, "configuration")?;
        } else if !self.explicit_token_file {
            self.config_dir = prepare_default_directory(&self.config_dir, "configuration")?;
        }

        if self.explicit_data_dir {
            self.data_dir = validate_directory(&self.data_dir, "data")?;
        } else if !self.explicit_token_file && !self.explicit_history_db {
            self.data_dir = prepare_default_directory(&self.data_dir, "data")?;
        }

        if self.explicit_token_file {
            let parent = self
                .token_file
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent).with_context(|| {
                format!("cannot create legacy token directory {}", parent.display())
            })?;
            let parent = validate_directory(parent, "token file parent")?;
            let name = self
                .token_file
                .file_name()
                .context("token file path must name a file")?;
            self.token_file = parent.join(name);
        } else {
            self.token_file = self.config_dir.join(TOKEN_FILE_NAME);
        }

        if self.explicit_log_dir {
            self.log_dir = validate_directory(&self.log_dir, "log")?;
        } else if self.explicit_token_file {
            self.log_dir = self
                .token_file
                .parent()
                .context("token file path must have a parent directory")?
                .to_path_buf();
        } else {
            self.log_dir = prepare_default_directory(&self.log_dir, "log")?;
        }

        if self.explicit_history_db {
            let parent = history_parent(&self.history_db);
            let parent = validate_directory(parent, "history database parent")?;
            let name = self
                .history_db
                .file_name()
                .context("history database path must name a file")?;
            self.history_db = parent.join(name);
        } else if !self.explicit_data_dir && self.explicit_token_file {
            // Preserve the pre-XDG --token-file layout, including its history
            // database, unless the caller opts into --data-dir.
            let parent = history_parent(&self.history_db);
            let parent = validate_directory(parent, "history database parent")?;
            self.history_db = parent.join(HISTORY_FILE_NAME);
        } else {
            self.history_db = self.data_dir.join(HISTORY_FILE_NAME);
        }
        Ok(())
    }
}

pub fn resolve_token_file(config_dir: Option<&Path>, token_file: Option<&Path>) -> Result<PathBuf> {
    let cwd = env::current_dir().context("cannot read current directory")?;
    if let Some(path) = token_file {
        return Ok(absolute_path(path, &cwd));
    }
    let directory = resolve_user_directory(
        config_dir,
        "XDG_CONFIG_HOME",
        &[".config"],
        &|name| env::var_os(name),
        &cwd,
    )?;
    Ok(directory.join(TOKEN_FILE_NAME))
}

fn resolve_user_directory<F>(
    explicit: Option<&Path>,
    xdg_name: &str,
    home_suffix: &[&str],
    environment: &F,
    cwd: &Path,
) -> Result<PathBuf>
where
    F: Fn(&str) -> Option<OsString>,
{
    if let Some(path) = explicit {
        return Ok(absolute_path(path, cwd));
    }
    let base = match environment(xdg_name).filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(value);
            ensure!(path.is_absolute(), "{xdg_name} must be an absolute path");
            path
        }
        None => {
            let home =
                environment("HOME").context("HOME is not set; specify the directory explicitly")?;
            let home = PathBuf::from(home);
            ensure!(home.is_absolute(), "HOME must be an absolute path");
            home_suffix
                .iter()
                .fold(home, |path, segment| path.join(segment))
        }
    };
    Ok(base.join(APP_DIRECTORY))
}

fn absolute_path(path: &Path, cwd: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

fn history_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn prepare_default_directory(path: &Path, label: &str) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path).with_context(|| {
                format!("cannot create default {label} directory {}", path.display())
            })?;
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("cannot inspect {label} directory {}", path.display()));
        }
    }
    validate_directory(path, label)
}

fn validate_directory(path: &Path, label: &str) -> Result<PathBuf> {
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("{label} directory {} must already exist", path.display()))?;
    ensure!(
        !metadata.file_type().is_symlink(),
        "{label} directory {} must not be a symbolic link",
        path.display()
    );
    ensure!(
        metadata.is_dir(),
        "{label} path {} must be a directory",
        path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = metadata.permissions().mode();
        ensure!(
            mode & 0o700 == 0o700,
            "{label} directory {} must grant its owner read, write, and search permission",
            path.display()
        );
        ensure!(
            mode & 0o022 == 0,
            "{label} directory {} must not be writable by group or other users",
            path.display()
        );
        let path_c = std::ffi::CString::new(path.as_os_str().as_bytes())
            .context("directory path contains a null byte")?;
        ensure!(
            unsafe { libc::access(path_c.as_ptr(), libc::R_OK | libc::W_OK | libc::X_OK) } == 0,
            "{label} directory {} is not accessible for read and write by the current user",
            path.display()
        );
    }
    fs::read_dir(path)
        .with_context(|| format!("cannot read {label} directory {}", path.display()))?;
    path.canonicalize()
        .with_context(|| format!("cannot resolve {label} directory {}", path.display()))
}

#[derive(Debug, Clone)]
pub struct CollectorConfig {
    pub sample_interval: Duration,
    pub process_interval: Duration,
    pub disk_interval: Duration,
    pub max_cached_processes: usize,
}

impl Default for CollectorConfig {
    fn default() -> Self {
        Self {
            sample_interval: Duration::from_secs(2),
            process_interval: Duration::from_secs(10),
            disk_interval: Duration::from_secs(10),
            max_cached_processes: 4096,
        }
    }
}

impl CollectorConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.sample_interval >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL,
            "sample interval must be at least {} ms",
            sysinfo::MINIMUM_CPU_UPDATE_INTERVAL.as_millis()
        );
        ensure!(
            self.sample_interval <= Duration::from_secs(60),
            "sample interval must be <= 60 seconds"
        );
        for (name, interval) in [
            ("process", self.process_interval),
            ("disk", self.disk_interval),
        ] {
            ensure!(
                interval >= self.sample_interval && interval <= Duration::from_secs(3600),
                "{name} interval must be between sample interval and 1 hour"
            );
        }
        ensure!(
            (1..=16384).contains(&self.max_cached_processes),
            "process cache limit must be between 1 and 16384"
        );
        Ok(())
    }

    pub fn stale_after(&self) -> Duration {
        self.sample_interval * 3 + Duration::from_secs(1)
    }
}

pub fn validate_bind(bind: SocketAddr) -> Result<()> {
    ensure!(
        bind.ip().is_loopback(),
        "this version only supports loopback bind addresses"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn rejects_public_bind_and_invalid_sampling() {
        assert!(validate_bind("0.0.0.0:9876".parse().unwrap()).is_err());
        assert!(validate_bind("[::1]:9876".parse().unwrap()).is_ok());
        let mut config = CollectorConfig {
            sample_interval: Duration::ZERO,
            ..CollectorConfig::default()
        };
        assert!(config.validate().is_err());
        config.sample_interval = Duration::from_secs(2);
        config.process_interval = Duration::from_secs(1);
        assert!(config.validate().is_err());
    }

    #[test]
    fn xdg_defaults_are_independent_and_resolution_is_repeatable() {
        let home = PathBuf::from("/tmp/bot-vm-ops-home");
        let config_base = PathBuf::from("/tmp/persistent/config");
        let data_base = PathBuf::from("/tmp/persistent/data");
        let state_base = PathBuf::from("/tmp/persistent/state");
        let env = HashMap::from([
            ("HOME", home.into_os_string()),
            ("XDG_CONFIG_HOME", config_base.clone().into_os_string()),
            ("XDG_DATA_HOME", data_base.clone().into_os_string()),
            ("XDG_STATE_HOME", state_base.clone().into_os_string()),
        ]);
        let cwd = Path::new("/tmp/installation-a");
        let resolve = || {
            RuntimePaths::resolve_with(
                RuntimePathOptions::default(),
                |name| env.get(name).cloned(),
                cwd,
            )
            .unwrap()
        };
        let first = resolve();
        let second = resolve();

        assert_eq!(first.config_dir, config_base.join(APP_DIRECTORY));
        assert_eq!(first.data_dir, data_base.join(APP_DIRECTORY));
        assert_eq!(first.log_dir, state_base.join(APP_DIRECTORY));
        assert_eq!(first.token_file, first.config_dir.join(TOKEN_FILE_NAME));
        assert_eq!(first.history_db, first.data_dir.join(HISTORY_FILE_NAME));
        assert_eq!(first.config_dir, second.config_dir);
        assert_eq!(first.data_dir, second.data_dir);
        assert_eq!(first.log_dir, second.log_dir);
        assert_eq!(first.token_file, second.token_file);
        assert_eq!(first.history_db, second.history_db);
    }

    #[test]
    fn home_directory_is_used_when_xdg_variables_are_unset() {
        let env = HashMap::from([("HOME", OsString::from("/tmp/xdg-fallback-home"))]);
        let paths = RuntimePaths::resolve_with(
            RuntimePathOptions::default(),
            |name| env.get(name).cloned(),
            Path::new("/tmp/installation"),
        )
        .unwrap();

        assert_eq!(
            paths.config_dir,
            PathBuf::from("/tmp/xdg-fallback-home/.config/bot-vm-ops")
        );
        assert_eq!(
            paths.data_dir,
            PathBuf::from("/tmp/xdg-fallback-home/.local/share/bot-vm-ops")
        );
        assert_eq!(
            paths.log_dir,
            PathBuf::from("/tmp/xdg-fallback-home/.local/state/bot-vm-ops")
        );
    }

    #[test]
    fn explicit_paths_override_xdg_and_legacy_token_file_keeps_sibling_history() {
        let env = HashMap::from([
            ("HOME", OsString::from("/tmp/home")),
            ("XDG_CONFIG_HOME", OsString::from("/tmp/xdg-config")),
            ("XDG_DATA_HOME", OsString::from("/tmp/xdg-data")),
            ("XDG_STATE_HOME", OsString::from("/tmp/xdg-state")),
        ]);
        let cwd = Path::new("/tmp/install");
        let defaults = RuntimePaths::resolve_with(
            RuntimePathOptions {
                token_file: Some(PathBuf::from("legacy/token")),
                ..RuntimePathOptions::default()
            },
            |name| env.get(name).cloned(),
            cwd,
        )
        .unwrap();
        assert_eq!(defaults.token_file, cwd.join("legacy/token"));
        assert_eq!(defaults.history_db, cwd.join("legacy/history.sqlite"));
        assert_eq!(defaults.log_dir, cwd.join("legacy"));

        let custom = RuntimePaths::resolve_with(
            RuntimePathOptions {
                config_dir: Some(PathBuf::from("custom/config")),
                data_dir: Some(PathBuf::from("custom/data")),
                log_dir: Some(PathBuf::from("custom/logs")),
                token_file: Some(PathBuf::from("legacy/token")),
                history_db: Some(PathBuf::from("archive/history.db")),
            },
            |name| env.get(name).cloned(),
            cwd,
        )
        .unwrap();
        assert_eq!(custom.config_dir, cwd.join("custom/config"));
        assert_eq!(custom.data_dir, cwd.join("custom/data"));
        assert_eq!(custom.log_dir, cwd.join("custom/logs"));
        assert_eq!(custom.token_file, cwd.join("legacy/token"));
        assert_eq!(custom.history_db, cwd.join("archive/history.db"));
    }

    #[test]
    fn relative_xdg_roots_are_rejected() {
        let env = HashMap::from([
            ("HOME", OsString::from("/tmp/home")),
            ("XDG_CONFIG_HOME", OsString::from("relative/config")),
        ]);
        assert!(
            RuntimePaths::resolve_with(
                RuntimePathOptions::default(),
                |name| env.get(name).cloned(),
                Path::new("/tmp/install"),
            )
            .unwrap_err()
            .to_string()
            .contains("XDG_CONFIG_HOME must be an absolute path")
        );
    }
}
