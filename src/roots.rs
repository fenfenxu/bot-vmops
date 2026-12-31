//! Persistent folder authorization roots with atomic, validated storage.
//!
//! Roots are stored in `roots.json` under the runtime configuration directory.
//! The file is owned by the current user (0600), written atomically, and
//! validated on load so a corrupt or malicious file cannot expand access.

use crate::{audit::AuditEvent, config::RuntimePaths, history::HistoryService, model::unix_ms};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const MAX_ROOTS: usize = 32;
pub const ROOTS_FILE_NAME: &str = "roots.json";
const MAX_ROOTS_BYTES: usize = 128 * 1024;

/// A single authorized folder with its access mode and intended purposes.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootConfig {
    /// Stable identifier, used by CLI remove and audit logs.
    pub id: String,
    /// Absolute canonical path. No symlinks, no trailing slash.
    pub path: PathBuf,
    /// Human label for display.
    pub label: String,
    /// Read-only or read-write.
    pub mode: RootMode,
    /// What this root is for: file management, bot discovery, or both.
    pub purposes: HashSet<RootPurpose>,
    /// Unix milliseconds when added.
    pub added_at_unix_ms: u64,
    /// Who added it ("cli" for CLI, "startup" for --file-root, "builtin" for Grok).
    pub added_by: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub enum RootMode {
    #[serde(rename = "ro")]
    ReadOnly,
    #[serde(rename = "rw")]
    ReadWrite,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum RootPurpose {
    /// Browsable and manageable via the file manager.
    Files,
    /// Used only for Grok agent discovery; not browsable.
    GrokAgents,
}

/// The persisted roots document.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RootsDocument {
    pub roots: Vec<RootConfig>,
}

/// Paths that are never allowed as authorized roots.
const SYSTEM_DIRS: &[&str] = &["/", "/proc", "/sys", "/dev", "/etc", "/boot", "/root"];

/// Validate and normalize a candidate root path.
/// Returns the canonicalized absolute path on success.
pub fn validate_root_path(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "path must be absolute");
    // `Path ==` compares components semantically and `join("./x")` drops the
    // dot before it is ever visible, so lexical component checks miss
    // `/a/./b`. Comparing the exact string against the canonical form is the
    // only check that catches dot components on every platform.
    let metadata = fs::symlink_metadata(path)
        .with_context(|| format!("path does not exist: {}", path.display()))?;
    ensure!(
        !metadata.file_type().is_symlink(),
        "path must not be a symlink: {}",
        path.display()
    );
    ensure!(
        metadata.is_dir(),
        "path must be a directory: {}",
        path.display()
    );

    let canonical = path
        .canonicalize()
        .with_context(|| format!("cannot canonicalize path: {}", path.display()))?;
    ensure!(
        canonical.as_os_str() == path.as_os_str(),
        "path must be canonical (no . or .. or symlinks): {}",
        path.display()
    );

    let display = canonical.display().to_string();
    for system in SYSTEM_DIRS {
        ensure!(
            display != *system,
            "system directory is not allowed: {system}"
        );
        ensure!(
            !display.starts_with(&format!("{system}/")),
            "path inside system directory is not allowed: {system}"
        );
    }
    Ok(canonical)
}

/// Generate a stable root ID from a path.
pub fn root_id(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(path.display().to_string().as_bytes());
    hash.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Paths that must never be exposed by any authorized root.
///
/// The list is shared by the startup `--file-root` and every root loaded from
/// `roots.json`, so adding a second root cannot silently drop the protection
/// around the service's own credentials and runtime files.
pub fn service_protected_paths(paths: &RuntimePaths, history_path: &Path) -> Vec<PathBuf> {
    let mut protected = crate::history::protected_paths(history_path);
    protected.push(paths.token_file.clone());
    protected.push(paths.data_dir.clone());
    protected.push(paths.log_dir.clone());
    protected.push(paths.config_dir.clone());
    // Legacy `--token-file data/token` layouts keep the token, history, logs,
    // supervisor scripts and binary under one installation directory. Protect
    // that whole directory instead of a fragile list of file names.
    if paths.token_file.starts_with(&paths.log_dir)
        && let Some(install_dir) = paths.log_dir.parent()
    {
        protected.push(install_dir.to_path_buf());
    }
    // The executable itself may be replaced through the file manager even
    // when the installation directory sits outside the authorized root.
    if let Ok(executable) = std::env::current_exe()
        && let Some(parent) = executable.parent()
    {
        protected.push(parent.to_path_buf());
    }
    // If a root is configured exactly at the data or config directory, the
    // directory-prefix entries above are skipped (they would hide the whole
    // root). Deny the known credential and runtime file names individually as
    // a second line of defense.
    for name in [
        "tunnel-token",
        "serve.log",
        "tunnel.log",
        "server.json",
        "server.log",
        "serve.pid",
    ] {
        protected.push(paths.log_dir.join(name));
    }
    protected.push(paths.config_dir.join(ROOTS_FILE_NAME));
    protected.push(paths.config_dir.join("serve.pid"));
    protected
}

/// Remove roots that duplicate an already-authorized path (for example the
/// startup `--file-root`). Returns how many entries were removed.
pub fn remove_duplicate_path(document: &mut RootsDocument, path: &Path) -> usize {
    let before = document.roots.len();
    document.roots.retain(|root| root.path.as_path() != path);
    before - document.roots.len()
}

/// Remove roots that would expose the service's own runtime state: a root
/// equal to or inside any protected path. A parent root such as `/workspace`
/// stays; the protected prefix still hides the service files inside it.
pub fn remove_protected_roots(document: &mut RootsDocument, protected: &[PathBuf]) -> usize {
    let before = document.roots.len();
    document.roots.retain(|root| {
        !protected
            .iter()
            .any(|path| root.path.as_path() == path.as_path() || root.path.starts_with(path))
    });
    before - document.roots.len()
}

impl RootsDocument {
    /// Load roots from the configuration directory.
    /// Returns an empty document if the file does not exist.
    pub fn load(config_dir: &Path) -> Result<Self> {
        let path = config_dir.join(ROOTS_FILE_NAME);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(e)
                    .with_context(|| format!("cannot read roots file {}", path.display()));
            }
        };
        ensure!(
            bytes.len() <= MAX_ROOTS_BYTES,
            "roots file exceeds {MAX_ROOTS_BYTES} bytes"
        );
        let doc: Self = serde_json::from_slice(&bytes)
            .with_context(|| format!("invalid roots JSON in {}", path.display()))?;
        doc.validate()?;
        Ok(doc)
    }

    /// Save roots to the configuration directory atomically with 0600 permissions.
    pub fn save(&self, config_dir: &Path) -> Result<()> {
        self.validate()?;
        fs::create_dir_all(config_dir)
            .with_context(|| format!("cannot create config directory {}", config_dir.display()))?;
        let path = config_dir.join(ROOTS_FILE_NAME);
        let temp = config_dir.join(format!(".{ROOTS_FILE_NAME}.tmp"));
        let json = serde_json::to_vec_pretty(self)?;
        {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&temp)
                .with_context(|| format!("cannot create temp roots file {}", temp.display()))?;
            file.write_all(&json)?;
            file.sync_all()?;
        }
        fs::rename(&temp, &path)
            .with_context(|| format!("cannot replace roots file {}", path.display()))?;
        // Ensure final permissions are 0600 even if the file existed before.
        let mut perms = fs::metadata(&path)?.permissions();
        perms.set_mode(0o600);
        fs::set_permissions(&path, perms)?;
        Ok(())
    }

    /// Validate the document structure and all roots.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.roots.len() <= MAX_ROOTS,
            "at most {MAX_ROOTS} roots are allowed"
        );
        let mut ids = HashSet::new();
        let mut paths = HashSet::new();
        for root in &self.roots {
            ensure!(
                !root.id.is_empty() && root.id.len() <= 64,
                "root id must be 1-64 bytes"
            );
            ensure!(
                ids.insert(root.id.clone()),
                "duplicate root id: {}",
                root.id
            );
            ensure!(
                !root.label.is_empty() && root.label.len() <= 128,
                "root label must be 1-128 bytes"
            );
            ensure!(
                !root.purposes.is_empty(),
                "root must have at least one purpose"
            );
            ensure!(
                root.added_by == "cli" || root.added_by == "startup" || root.added_by == "builtin",
                "added_by must be cli, startup, or builtin"
            );
            let canonical = validate_root_path(&root.path)?;
            ensure!(
                paths.insert(canonical.clone()),
                "duplicate root path: {}",
                canonical.display()
            );
            ensure!(
                canonical == root.path,
                "root path must be stored canonical: {}",
                root.path.display()
            );
        }
        Ok(())
    }

    /// Add a root, returning an error if validation fails.
    pub fn add(&mut self, root: RootConfig) -> Result<()> {
        let mut candidate = self.clone();
        candidate.roots.push(root);
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }

    /// Remove a root by ID. Returns true if removed.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.roots.len();
        self.roots.retain(|root| root.id != id);
        self.roots.len() != before
    }

    /// Find a root by ID.
    pub fn get(&self, id: &str) -> Option<&RootConfig> {
        self.roots.iter().find(|root| root.id == id)
    }
}

/// The fixed root used for Grok agent discovery on Grok boxes.
pub const GROK_AGENTS_ROOT: &str = "/home/box/agent-data/agents";

/// Build the built-in, locked, read-only Grok discovery grant when the host
/// looks like a Grok box (Linux + hostname grok-bot-vm-*) and the agents
/// directory exists. Missing directory or a non-Grok host returns None.
pub fn builtin_grok_root() -> Option<RootConfig> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let hostname = sysinfo::System::host_name()?.to_ascii_lowercase();
    if !hostname.starts_with("grok-bot-vm-") {
        return None;
    }
    let canonical = validate_root_path(Path::new(GROK_AGENTS_ROOT)).ok()?;
    Some(RootConfig {
        id: "builtin-grok-agents".into(),
        path: canonical,
        label: "内置 · 只读 · bot 识别".into(),
        mode: RootMode::ReadOnly,
        purposes: HashSet::from([RootPurpose::GrokAgents]),
        added_at_unix_ms: unix_ms(),
        added_by: "builtin".into(),
    })
}

/// Signal the running service to reload roots by sending SIGHUP.
/// The service must be running as the current user and have written its PID
/// to `<config_dir>/serve.pid`.
pub fn signal_reload(config_dir: &Path) -> Result<()> {
    let pid_path = config_dir.join("serve.pid");
    let pid: i32 = fs::read_to_string(&pid_path)
        .with_context(|| format!("cannot read service PID from {}", pid_path.display()))?
        .trim()
        .parse()
        .with_context(|| format!("invalid PID in {}", pid_path.display()))?;
    ensure!(pid > 0, "PID must be positive");
    unsafe {
        ensure!(
            libc::kill(pid, libc::SIGHUP) == 0,
            "cannot signal service (PID {pid})"
        );
    }
    Ok(())
}

/// Record a roots change in the audit log.
pub fn audit_roots_change(
    history: &HistoryService,
    operation: &str,
    root_id: &str,
    root_path: &Path,
    outcome: &str,
) -> Result<()> {
    history.record_audit(AuditEvent {
        at_unix_ms: unix_ms(),
        correlation_id: format!("roots-{}", unix_ms()),
        operation: operation.into(),
        path: root_path.display().to_string(),
        destination: Some(root_id.into()),
        outcome: outcome.into(),
        actor: "cli".into(),
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn temp_root(temp: &TempDir) -> PathBuf {
        let path = temp.path().join("authorized");
        fs::create_dir(&path).unwrap();
        path
    }

    #[test]
    fn validate_root_path_accepts_canonical_directory() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp_root(&temp);
        let canonical = path.canonicalize().unwrap();
        assert_eq!(validate_root_path(&canonical).unwrap(), canonical);
    }

    #[test]
    fn validate_root_path_rejects_relative_symlink_and_system_dirs() {
        assert!(validate_root_path(Path::new("relative")).is_err());
        assert!(validate_root_path(Path::new("/proc")).is_err());
        assert!(validate_root_path(Path::new("/sys/kernel")).is_err());
        assert!(validate_root_path(Path::new("/etc")).is_err());
        assert!(validate_root_path(Path::new("/")).is_err());

        let temp = tempfile::tempdir().unwrap();
        let target = temp_root(&temp);
        let link = temp.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(validate_root_path(&link).is_err());
    }

    #[test]
    fn validate_root_path_rejects_nonexistent_and_file() {
        let temp = tempfile::tempdir().unwrap();
        assert!(validate_root_path(&temp.path().join("missing")).is_err());
        let file = temp.path().join("file.txt");
        fs::write(&file, "content").unwrap();
        assert!(validate_root_path(&file).is_err());
    }

    #[test]
    fn roots_document_roundtrip_and_validation() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp_root(&temp).canonicalize().unwrap();
        let root = RootConfig {
            id: root_id(&path),
            path: path.clone(),
            label: "Test".into(),
            mode: RootMode::ReadWrite,
            purposes: HashSet::from([RootPurpose::Files]),
            added_at_unix_ms: 1000,
            added_by: "cli".into(),
        };
        let mut doc = RootsDocument::default();
        doc.add(root.clone()).unwrap();
        assert_eq!(doc.get(&root.id), Some(&root));

        // Duplicate ID rejected
        let mut dup = root.clone();
        dup.path = temp
            .path()
            .join("other")
            .canonicalize()
            .unwrap_or_else(|_| temp.path().join("other"));
        assert!(doc.add(dup).is_err());

        // Duplicate path rejected
        let mut dup2 = root.clone();
        dup2.id = "different".into();
        assert!(doc.add(dup2).is_err());

        doc.save(temp.path()).unwrap();
        let loaded = RootsDocument::load(temp.path()).unwrap();
        assert_eq!(loaded, doc);

        assert!(doc.remove(&root.id));
        assert!(!doc.remove(&root.id));
        assert!(doc.get(&root.id).is_none());
    }

    #[test]
    fn roots_document_rejects_invalid_entries() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp_root(&temp).canonicalize().unwrap();
        let valid = RootConfig {
            id: "valid".into(),
            path: path.clone(),
            label: "Valid".into(),
            mode: RootMode::ReadOnly,
            purposes: HashSet::from([RootPurpose::Files]),
            added_at_unix_ms: 1000,
            added_by: "cli".into(),
        };

        // Empty label
        let mut invalid = valid.clone();
        invalid.label = String::new();
        let mut doc = RootsDocument::default();
        assert!(doc.add(invalid).is_err());

        // Empty purposes
        let mut invalid = valid.clone();
        invalid.purposes = HashSet::new();
        let mut doc = RootsDocument::default();
        assert!(doc.add(invalid).is_err());

        // Invalid added_by
        let mut invalid = valid.clone();
        invalid.added_by = "web".into();
        let mut doc = RootsDocument::default();
        assert!(doc.add(invalid).is_err());
    }

    #[test]
    fn roots_file_permissions_are_0600() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp_root(&temp).canonicalize().unwrap();
        let root = RootConfig {
            id: root_id(&path),
            path: path.clone(),
            label: "Test".into(),
            mode: RootMode::ReadOnly,
            purposes: HashSet::from([RootPurpose::Files]),
            added_at_unix_ms: 1000,
            added_by: "cli".into(),
        };
        let mut doc = RootsDocument::default();
        doc.add(root).unwrap();
        doc.save(temp.path()).unwrap();

        let metadata = fs::metadata(temp.path().join(ROOTS_FILE_NAME)).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
    }
}
