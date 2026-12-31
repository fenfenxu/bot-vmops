//! Filesystem authority is an opened directory, never a concatenated ambient path.
use crate::{
    audit::AuditEvent,
    history::HistoryService,
    model::{ErrorResponse, unix_ms},
};
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response as HttpResponse},
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::CString,
    fs,
    io::{Read, Write},
    os::fd::AsRawFd,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, UNIX_EPOCH},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[path = "bot/logs.rs"]
pub mod logs;

pub const TRANSFER_LIMIT: u64 = 64 * 1024 * 1024;
pub const TEXT_LIMIT: u64 = 1024 * 1024;
const ENTRY_LIMIT: usize = 2000;
const TEMP_PREFIX: &str = ".bot-vm-upload-";
const RUNTIME_PREVIEW_LIMIT: usize = 16;
const RUNTIME_PREVIEW_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug)]
pub struct FileError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
}
pub type FileResult<T> = Result<T, FileError>;
impl FileError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
        }
    }
    pub fn invalid(message: &str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_path", message)
    }
    pub fn conflict() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "file_conflict",
            "文件已变化或目标已存在，请刷新后重试",
        )
    }
}
impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for FileError {}
impl From<std::io::Error> for FileError {
    fn from(e: std::io::Error) -> Self {
        let (status, code) = match e.kind() {
            std::io::ErrorKind::NotFound => (StatusCode::NOT_FOUND, "file_not_found"),
            std::io::ErrorKind::PermissionDenied => {
                (StatusCode::FORBIDDEN, "file_permission_denied")
            }
            std::io::ErrorKind::AlreadyExists => (StatusCode::CONFLICT, "file_conflict"),
            std::io::ErrorKind::InvalidInput | std::io::ErrorKind::InvalidData => {
                (StatusCode::BAD_REQUEST, "file_operation_failed")
            }
            _ if e.raw_os_error() == Some(libc::ELOOP) => (StatusCode::NOT_FOUND, "file_not_found"),
            _ => (StatusCode::INTERNAL_SERVER_ERROR, "file_operation_failed"),
        };
        let message = if e.raw_os_error() == Some(libc::ELOOP) {
            "文件不存在或不可访问".to_owned()
        } else if status == StatusCode::INTERNAL_SERVER_ERROR {
            "文件操作失败".to_owned()
        } else {
            e.to_string()
        };
        Self::new(status, code, message)
    }
}
impl IntoResponse for FileError {
    fn into_response(self) -> HttpResponse {
        (
            self.status,
            Json(ErrorResponse::new(self.code, self.message)),
        )
            .into_response()
    }
}

#[derive(Clone)]
pub struct FileService {
    root: Arc<Dir>,
    root_label: String,
    protected: Arc<Vec<PathBuf>>,
    slots: Arc<Semaphore>,
    request_slots: Arc<Semaphore>,
    lock: Arc<Mutex<()>>,
    audit: AuditSink,
    actor: String,
    runtime_previews: Arc<Mutex<std::collections::HashMap<String, RuntimeGrant>>>,
    read_only: bool,
}
#[derive(Clone)]
enum AuditSink {
    Legacy(Arc<Mutex<fs::File>>),
    Sqlite(HistoryService),
}
struct RuntimeGrant {
    directory: PathBuf,
    expires: Instant,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub kind: String,
    pub size_bytes: u64,
    pub modified_at_unix_ms: Option<u64>,
    pub blocked: bool,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Directory {
    pub root: String,
    pub path: String,
    pub entries: Vec<FileEntry>,
    pub truncated: bool,
    pub limit: usize,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct TextFile {
    pub path: String,
    pub content: String,
    pub revision: String,
}

impl FileService {
    pub fn open(root: &Path, audit_path: &Path, protected: &[PathBuf]) -> FileResult<Self> {
        let root = root.canonicalize()?;
        let dir = Dir::open_ambient_dir(&root, ambient_authority())?;
        let mut options = fs::OpenOptions::new();
        options.write(true).append(true).create(true);
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        if let Some(parent) = audit_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let audit = options.open(audit_path)?;
        validate_audit_file(&audit)?;
        let mut protected_paths = protected.to_vec();
        protected_paths.push(audit_path.to_path_buf());
        Self::from_parts(
            root,
            dir,
            protected_paths,
            AuditSink::Legacy(Arc::new(Mutex::new(audit))),
        )
    }

    pub fn open_with_history(
        root: &Path,
        history: HistoryService,
        protected: &[PathBuf],
    ) -> FileResult<Self> {
        let root = root.canonicalize()?;
        let dir = Dir::open_ambient_dir(&root, ambient_authority())?;
        Self::from_parts(root, dir, protected.to_vec(), AuditSink::Sqlite(history))
    }

    fn from_parts(
        root: PathBuf,
        dir: Dir,
        protected: Vec<PathBuf>,
        audit: AuditSink,
    ) -> FileResult<Self> {
        let mut deny = Vec::new();
        for p in &protected {
            let absolute = if p.is_absolute() {
                p.clone()
            } else {
                std::env::current_dir()?.join(p)
            };
            let absolute = absolute.canonicalize().unwrap_or(absolute);
            if let Ok(relative) = absolute.strip_prefix(&root)
                && !relative.as_os_str().is_empty()
            {
                // A protected path equal to the root itself would deny every
                // entry, including the root listing. Callers may legitimately
                // pass a directory that happens to be the root; skip it
                // instead of turning the service into a permanent 400.
                deny.push(relative.to_owned());
            }
        }
        Ok(Self {
            root: Arc::new(dir),
            root_label: root.display().to_string(),
            protected: Arc::new(deny),
            slots: Arc::new(Semaphore::new(4)),
            request_slots: Arc::new(Semaphore::new(4)),
            lock: Arc::new(Mutex::new(())),
            audit,
            actor: "default".to_owned(),
            runtime_previews: Arc::new(Mutex::new(std::collections::HashMap::new())),
            read_only: false,
        })
    }
    /// Returns a copy that rejects all mutating operations.
    pub fn read_only(&self) -> Self {
        let mut clone = self.clone();
        clone.read_only = true;
        clone
    }
    fn require_writable(&self) -> FileResult<()> {
        if self.read_only {
            return Err(FileError::new(
                axum::http::StatusCode::FORBIDDEN,
                "read_only",
                "授权目录为只读模式",
            ));
        }
        Ok(())
    }
    /// Returns a copy that records audit events with the given actor label.
    pub fn for_actor(&self, actor: &str) -> Self {
        let mut clone = self.clone();
        clone.actor = actor.to_owned();
        clone
    }

    pub fn permit(&self) -> FileResult<OwnedSemaphorePermit> {
        self.slots.clone().try_acquire_owned().map_err(|_| {
            FileError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "file_busy",
                "最多同时进行 4 个文件操作，请稍后重试",
            )
        })
    }

    pub fn request_permit(&self) -> FileResult<OwnedSemaphorePermit> {
        self.request_slots.clone().try_acquire_owned().map_err(|_| {
            FileError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "file_busy",
                "文件请求过多，请稍后重试",
            )
        })
    }

    pub fn root_label(&self) -> &str {
        &self.root_label
    }

    /// Test seam mirroring the previous direct field reads in
    /// `bot/logs.rs`: how many operation slots are currently free.
    #[cfg(test)]
    pub(crate) fn available_slots(&self) -> usize {
        self.slots.available_permits()
    }
    fn checked(&self, value: &str, allow_root: bool) -> FileResult<PathBuf> {
        if value.len() > 2048 || value.contains(['\0', '\\']) {
            return Err(FileError::invalid("路径过长或含非法字符"));
        }
        let path = Path::new(value);
        let mut clean = PathBuf::new();
        for part in path.components() {
            match part {
                Component::Normal(p) => {
                    let name = p.to_string_lossy();
                    if matches!(name.as_ref(), ".git" | ".cache" | "node_modules" | "target")
                        || name.starts_with(TEMP_PREFIX)
                    {
                        return Err(FileError::new(
                            StatusCode::FORBIDDEN,
                            "protected_path",
                            "此路径由服务保留",
                        ));
                    }
                    clean.push(p);
                }
                Component::CurDir => {}
                _ => return Err(FileError::invalid("仅允许授权目录内的相对路径")),
            }
        }
        if (!allow_root && clean.as_os_str().is_empty())
            || self.protected.iter().any(|p| clean.starts_with(p))
        {
            return Err(FileError::invalid("不能操作根目录或服务凭据/审计文件"));
        }
        Ok(clean)
    }
    fn directory(&self, path: &Path) -> FileResult<Dir> {
        let mut dir = self.root.try_clone()?;
        for part in path.components() {
            if let Component::Normal(name) = part {
                match dir.symlink_metadata(name) {
                    Ok(metadata) if metadata.is_symlink() => {
                        return Err(FileError::new(
                            StatusCode::NOT_FOUND,
                            "file_not_found",
                            "文件不存在或不可访问",
                        ));
                    }
                    Ok(_) => {}
                    Err(error) => return Err(error.into()),
                }
                dir = dir.open_dir_nofollow(name).map_err(|error| {
                    if error.raw_os_error() == Some(libc::ELOOP)
                        || error.kind() == std::io::ErrorKind::NotADirectory
                    {
                        FileError::new(
                            StatusCode::NOT_FOUND,
                            "file_not_found",
                            "文件不存在或不可访问",
                        )
                    } else {
                        error.into()
                    }
                })?;
            }
        }
        Ok(dir)
    }
    fn parent(&self, value: &str) -> FileResult<(Dir, String)> {
        let p = self.checked(value, false)?;
        let parent = self.directory(p.parent().unwrap_or(Path::new("")))?;
        Ok((
            parent,
            p.file_name()
                .unwrap()
                .to_str()
                .ok_or_else(|| FileError::invalid("文件名必须是 UTF-8"))?
                .to_owned(),
        ))
    }
    fn regular(dir: &Dir, name: &str) -> FileResult<fs::File> {
        match dir.symlink_metadata(name) {
            Ok(metadata) if metadata.is_symlink() => {
                return Err(FileError::new(
                    StatusCode::NOT_FOUND,
                    "file_not_found",
                    "文件不存在或不可访问",
                ));
            }
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
        let file = dir.open_with(name, &options)?.into_std();
        if !file.metadata()?.is_file() {
            return Err(FileError::invalid(
                "仅支持普通文件；软链接和特殊文件不可打开",
            ));
        }
        use std::os::unix::fs::MetadataExt;
        if file.metadata()?.nlink() != 1 {
            return Err(FileError::new(
                StatusCode::FORBIDDEN,
                "hard_link_denied",
                "硬链接文件不开放读取或编辑",
            ));
        }
        Ok(file)
    }
    pub fn list(&self, value: &str) -> FileResult<Directory> {
        let p = self.checked(value, true)?;
        let dir = self.directory(&p)?;
        let mut entries = Vec::new();
        let mut truncated = false;
        for (scanned, item) in dir.entries()?.enumerate() {
            if scanned >= ENTRY_LIMIT {
                truncated = true;
                break;
            }
            let item = item?;
            let Some(name) = item.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if name.starts_with(TEMP_PREFIX) {
                continue;
            }
            let m = item.metadata()?;
            let kind = if m.is_symlink() {
                "symlink"
            } else if m.is_dir() {
                "directory"
            } else if m.is_file() {
                "file"
            } else {
                "special"
            };
            entries.push(FileEntry {
                name: name.clone(),
                kind: kind.into(),
                size_bytes: m.len(),
                modified_at_unix_ms: m
                    .modified()
                    .ok()
                    .and_then(|t| t.into_std().duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as u64),
                blocked: self
                    .checked(&p.join(&name).to_string_lossy(), false)
                    .is_err()
                    || matches!(kind, "symlink" | "special")
                    || (m.is_file() && cap_fs_ext::MetadataExt::nlink(&m) != 1),
            });
        }
        entries.sort_by(|a, b| {
            (a.kind != "directory")
                .cmp(&(b.kind != "directory"))
                .then(a.name.cmp(&b.name))
        });
        Ok(Directory {
            root: self.root_label().to_owned(),
            path: p.to_string_lossy().into_owned(),
            entries,
            truncated,
            limit: ENTRY_LIMIT,
        })
    }
    pub fn read(&self, value: &str) -> FileResult<TextFile> {
        let (dir, name) = self.parent(value)?;
        let mut file = Self::regular(&dir, &name)?;
        let text = read_small(&mut file)?;
        Ok(TextFile {
            path: value.into(),
            revision: revision(&file, &text)?,
            content: String::from_utf8(text)
                .map_err(|_| FileError::invalid("该文件不是 UTF-8 文本，请下载查看"))?,
        })
    }
    pub fn download(&self, value: &str) -> FileResult<(fs::File, u64)> {
        let (dir, name) = self.parent(value)?;
        let file = Self::regular(&dir, &name)?;
        let size = file.metadata()?.len();
        if size > TRANSFER_LIMIT {
            return Err(FileError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "下载上限为 64 MiB",
            ));
        }
        self.record("download", value, None, "success")?;
        Ok((file, size))
    }
    pub fn preview(&self, value: &str) -> FileResult<(fs::File, u64, &'static str)> {
        let (dir, name) = self.parent(value)?;
        let mut file = Self::regular(&dir, &name)?;
        let size = file.metadata()?.len();
        if size > TRANSFER_LIMIT {
            return Err(FileError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "预览上限为 64 MiB",
            ));
        }
        let mime = preview_mime(&name, &mut file)?;
        self.record("preview", value, None, "success")?;
        Ok((file, size, mime))
    }
    pub fn create_runtime_preview(&self, value: &str) -> FileResult<String> {
        let (dir, name) = self.parent(value)?;
        if !matches!(
            Path::new(&name)
                .extension()
                .and_then(|v| v.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("html" | "htm")
        ) {
            return Err(FileError::invalid("运行预览仅支持 HTML 文件"));
        }
        let file = Self::regular(&dir, &name)?;
        if file.metadata()?.len() > TEXT_LIMIT {
            return Err(FileError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "HTML 入口文件上限为 1 MiB",
            ));
        }
        let relative = self.checked(value, false)?;
        let directory = relative.parent().unwrap_or(Path::new("")).to_path_buf();
        let mut grants = self
            .runtime_previews
            .lock()
            .map_err(|_| FileError::invalid("预览服务不可用"))?;
        grants.retain(|_, grant| grant.expires > Instant::now());
        if grants.len() >= RUNTIME_PREVIEW_LIMIT {
            return Err(FileError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "preview_limit",
                "运行预览数量已达上限，请关闭旧预览后重试",
            ));
        }
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| FileError::invalid("随机源不可用"))?;
        let token = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        grants.insert(
            token.clone(),
            RuntimeGrant {
                directory,
                expires: Instant::now() + RUNTIME_PREVIEW_TTL,
            },
        );
        Ok(token)
    }
    pub fn runtime_resource(
        &self,
        token: &str,
        value: &str,
    ) -> FileResult<(fs::File, u64, &'static str)> {
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FileError::new(
                StatusCode::NOT_FOUND,
                "preview_not_found",
                "预览已失效",
            ));
        }
        let directory = {
            let mut grants = self
                .runtime_previews
                .lock()
                .map_err(|_| FileError::invalid("预览服务不可用"))?;
            grants.retain(|_, grant| grant.expires > Instant::now());
            grants
                .get(token)
                .map(|grant| grant.directory.clone())
                .ok_or_else(|| {
                    FileError::new(StatusCode::NOT_FOUND, "preview_not_found", "预览已失效")
                })?
        };
        let requested = self.checked(value, false)?;
        let scoped = directory.join(requested);
        let scoped = self.checked(&scoped.to_string_lossy(), false)?;
        let (dir, name) = self.parent(&scoped.to_string_lossy())?;
        let file = Self::regular(&dir, &name)?;
        let size = file.metadata()?.len();
        if size > TRANSFER_LIMIT {
            return Err(FileError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "预览资源上限为 64 MiB",
            ));
        }
        let mime = runtime_mime(&name);
        Ok((file, size, mime))
    }
    pub fn mkdir(&self, value: &str) -> FileResult<()> {
        self.require_writable()?;
        let _lock = self
            .lock
            .lock()
            .map_err(|_| FileError::invalid("文件服务不可用"))?;
        let correlation = audit_id()?;
        self.record_with_id("mkdir", value, None, "attempt", &correlation)?;
        let (dir, name) = self.audited_parent("mkdir", value, None, &correlation)?;
        self.record_with_id("mkdir", value, None, "allowed", &correlation)?;
        if let Err(error) = dir.create_dir(name) {
            self.record_with_id("mkdir", value, None, "failure", &correlation)?;
            return Err(error.into());
        }
        self.record_with_id("mkdir", value, None, "success", &correlation)
    }
    pub fn remove(&self, value: &str) -> FileResult<()> {
        self.require_writable()?;
        let _lock = self
            .lock
            .lock()
            .map_err(|_| FileError::invalid("文件服务不可用"))?;
        let correlation = audit_id()?;
        self.record_with_id("delete", value, None, "attempt", &correlation)?;
        let (dir, name) = self.audited_parent("delete", value, None, &correlation)?;
        let m = match dir.symlink_metadata(&name) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.record_with_id("delete", value, None, "failure", &correlation)?;
                return Err(error.into());
            }
        };
        if !m.is_dir() && !m.is_file() {
            self.record_with_id("delete", value, None, "denied", &correlation)?;
            return Err(FileError::invalid("不允许操作软链接或特殊文件"));
        }
        self.record_with_id("delete", value, None, "allowed", &correlation)?;
        let result = if m.is_dir() {
            dir.remove_dir(name)
        } else {
            dir.remove_file(name)
        };
        if let Err(error) = result {
            self.record_with_id("delete", value, None, "failure", &correlation)?;
            return Err(error.into());
        }
        self.record_with_id("delete", value, None, "success", &correlation)
    }
    pub fn move_entry(&self, from: &str, to: &str) -> FileResult<()> {
        self.require_writable()?;
        let _lock = self
            .lock
            .lock()
            .map_err(|_| FileError::invalid("文件服务不可用"))?;
        let correlation = audit_id()?;
        self.record_with_id("move", from, Some(to), "attempt", &correlation)?;
        let (src, name) = self.audited_parent("move", from, Some(to), &correlation)?;
        let (dest, new) = match self.parent(to) {
            Ok(parent) => parent,
            Err(error) => {
                self.record_with_id("move", from, Some(to), "denied", &correlation)?;
                return Err(error);
            }
        };
        let m = match src.symlink_metadata(&name) {
            Ok(metadata) => metadata,
            Err(error) => {
                self.record_with_id("move", from, Some(to), "failure", &correlation)?;
                return Err(error.into());
            }
        };
        if !m.is_file() && !m.is_dir() {
            self.record_with_id("move", from, Some(to), "denied", &correlation)?;
            return Err(FileError::invalid("不允许移动软链接或特殊文件"));
        }
        self.record_with_id("move", from, Some(to), "allowed", &correlation)?;
        if let Err(error) = rename_no_replace(&src, &name, &dest, &new) {
            self.record_with_id("move", from, Some(to), "failure", &correlation)?;
            return Err(error);
        }
        self.record_with_id("move", from, Some(to), "success", &correlation)
    }
    pub fn begin_upload(&self, value: &str) -> FileResult<Upload> {
        self.require_writable()?;
        let correlation = audit_id()?;
        self.record_with_id("upload", value, None, "attempt", &correlation)?;
        self.begin_upload_with_audit(value, "upload", correlation)
    }

    fn begin_upload_with_audit(
        &self,
        value: &str,
        operation: &str,
        correlation: String,
    ) -> FileResult<Upload> {
        let (dir, name) = self.audited_parent(operation, value, None, &correlation)?;
        self.record_with_id(operation, value, None, "allowed", &correlation)?;
        let mut random = [0u8; 16];
        if getrandom::fill(&mut random).is_err() {
            self.record_with_id(operation, value, None, "failure", &correlation)?;
            return Err(FileError::invalid("随机源不可用"));
        }
        let temp = format!(
            "{TEMP_PREFIX}{}",
            random
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
        let file = match dir.open_with(&temp, &options) {
            Ok(file) => file.into_std(),
            Err(error) => {
                self.record_with_id(operation, value, None, "failure", &correlation)?;
                return Err(error.into());
            }
        };
        Ok(Upload {
            dir,
            temp,
            name,
            file: Some(file),
            service: self.clone(),
            path: value.into(),
            correlation,
            operation: operation.to_owned(),
            failure_recorded: false,
            committed: false,
        })
    }
    pub fn save(&self, value: &str, expected: &str, content: &str) -> FileResult<TextFile> {
        self.require_writable()?;
        let correlation = audit_id()?;
        self.record_with_id("edit", value, None, "attempt", &correlation)?;
        if content.len() as u64 > TEXT_LIMIT {
            self.record_with_id("edit", value, None, "denied", &correlation)?;
            return Err(FileError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "文本编辑上限为 1 MiB",
            ));
        }
        let _lock = self
            .lock
            .lock()
            .map_err(|_| FileError::invalid("文件服务不可用"))?;
        let (dir, name) = self.audited_parent("edit", value, None, &correlation)?;
        let mut current = match Self::regular(&dir, &name) {
            Ok(file) => file,
            Err(error) => {
                self.record_with_id("edit", value, None, "denied", &correlation)?;
                return Err(error);
            }
        };
        let bytes = match read_small(&mut current) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.record_with_id("edit", value, None, "denied", &correlation)?;
                return Err(error);
            }
        };
        if revision(&current, &bytes)? != expected {
            self.record_with_id("edit", value, None, "denied", &correlation)?;
            return Err(FileError::conflict());
        }
        let mut upload = self.begin_upload_with_audit(value, "edit", correlation.clone())?;
        let mut file = upload.file.take().unwrap();
        file.write_all(content.as_bytes())?;
        file.set_permissions(current.metadata()?.permissions())?;
        file.sync_all()?;
        let mut latest = Self::regular(&dir, &name)?;
        let bytes = read_small(&mut latest)?;
        if revision(&latest, &bytes)? != expected {
            self.record_with_id("edit", value, None, "denied", &correlation)?;
            return Err(FileError::conflict());
        }
        if let Err(error) = upload.dir.rename(&upload.temp, &dir, &name) {
            return Err(error.into());
        }
        upload.committed = true;
        self.record_with_id("edit", value, None, "success", &correlation)?;
        self.read(value)
    }
    fn record(
        &self,
        operation: &str,
        path: &str,
        destination: Option<&str>,
        outcome: &str,
    ) -> FileResult<()> {
        let correlation = audit_id()?;
        self.record_with_id(operation, path, destination, outcome, &correlation)
    }

    fn record_with_id(
        &self,
        operation: &str,
        path: &str,
        destination: Option<&str>,
        outcome: &str,
        correlation_id: &str,
    ) -> FileResult<()> {
        match &self.audit {
            AuditSink::Sqlite(history) => history
                .record_audit(AuditEvent {
                    at_unix_ms: unix_ms(),
                    correlation_id: correlation_id.to_owned(),
                    operation: operation.to_owned(),
                    path: path.to_owned(),
                    destination: destination.map(str::to_owned),
                    outcome: outcome.to_owned(),
                    actor: self.actor.clone(),
                })
                .map_err(|error| {
                    FileError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "audit_unavailable",
                        error.to_string(),
                    )
                }),
            AuditSink::Legacy(file) => {
                let mut file = file.lock().map_err(|_| {
                    FileError::new(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "audit_unavailable",
                        "审计不可用",
                    )
                })?;
                if file.metadata()?.len() > 8 * 1024 * 1024 {
                    file.set_len(0)?;
                }
                let event = serde_json::json!({"at_unix_ms":unix_ms(),"correlation_id":correlation_id,"operation":operation,"path":path,"destination":destination,"outcome":outcome,"actor":self.actor});
                writeln!(file, "{event}")?;
                file.flush()?;
                Ok(())
            }
        }
    }

    fn audited_parent(
        &self,
        operation: &str,
        path: &str,
        destination: Option<&str>,
        correlation: &str,
    ) -> FileResult<(Dir, String)> {
        match self.parent(path) {
            Ok(parent) => Ok(parent),
            Err(error) => {
                self.record_with_id(operation, path, destination, "denied", correlation)?;
                Err(error)
            }
        }
    }
}

fn validate_audit_file(audit: &fs::File) -> FileResult<()> {
    if !audit.metadata()?.is_file() {
        return Err(FileError::invalid("audit must be a regular file"));
    }
    use std::os::unix::fs::PermissionsExt;
    if audit.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(FileError::invalid(
            "audit permissions must exclude group and other users",
        ));
    }
    Ok(())
}

fn audit_id() -> FileResult<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| {
        FileError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "audit_unavailable",
            "审计 ID 生成失败",
        )
    })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn preview_mime(name: &str, file: &mut fs::File) -> FileResult<&'static str> {
    use std::io::{Read, Seek, SeekFrom};

    let extension = Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut signature = [0u8; 12];
    file.seek(SeekFrom::Start(0))?;
    let count = file.read(&mut signature)?;
    let signature = &signature[..count];
    let mime = match extension.as_str() {
        "png" if signature.starts_with(b"\x89PNG\r\n\x1a\n") => "image/png",
        "jpg" | "jpeg" if signature.starts_with(b"\xff\xd8\xff") => "image/jpeg",
        "gif" if signature.starts_with(b"GIF87a") || signature.starts_with(b"GIF89a") => {
            "image/gif"
        }
        "webp"
            if signature.len() >= 12
                && &signature[0..4] == b"RIFF"
                && &signature[8..12] == b"WEBP" =>
        {
            "image/webp"
        }
        "avif"
            if signature.len() >= 12
                && &signature[4..8] == b"ftyp"
                && (&signature[8..12] == b"avif" || &signature[8..12] == b"avis") =>
        {
            "image/avif"
        }
        "mp3"
            if signature.starts_with(b"ID3")
                || signature.first() == Some(&0xff)
                    && signature.get(1).is_some_and(|byte| byte & 0xe0 == 0xe0) =>
        {
            "audio/mpeg"
        }
        "m4a" if signature.len() >= 8 && &signature[4..8] == b"ftyp" => "audio/mp4",
        "aac" if signature.len() >= 2 && signature[0] == 0xff && signature[1] & 0xf6 == 0xf0 => {
            "audio/aac"
        }
        "wav"
            if signature.len() >= 12
                && &signature[0..4] == b"RIFF"
                && &signature[8..12] == b"WAVE" =>
        {
            "audio/wav"
        }
        "ogg" | "oga" | "opus" if signature.starts_with(b"OggS") => "audio/ogg",
        "flac" if signature.starts_with(b"fLaC") => "audio/flac",
        "weba" if signature.starts_with(b"\x1aE\xdf\xa3") => "audio/webm",
        "mp4" | "m4v" | "mov" if signature.len() >= 8 && &signature[4..8] == b"ftyp" => "video/mp4",
        "webm" if signature.starts_with(b"\x1aE\xdf\xa3") => "video/webm",
        "pdf" if signature.starts_with(b"%PDF-") => "application/pdf",
        _ => {
            return Err(FileError::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "preview_unsupported",
                "文件格式不支持预览或文件内容与扩展名不符",
            ));
        }
    };
    file.seek(SeekFrom::Start(0))?;
    Ok(mime)
}
fn runtime_mime(name: &str) -> &'static str {
    match Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "txt" | "xml" | "svg" => {
            if name.to_ascii_lowercase().ends_with(".svg") {
                "image/svg+xml"
            } else {
                "text/plain; charset=utf-8"
            }
        }
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "mp4" | "m4v" | "mov" => "video/mp4",
        "webm" => "video/webm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "wasm" => "application/wasm",
        "ico" => "image/x-icon",
        _ => "application/octet-stream",
    }
}
fn read_small(file: &mut fs::File) -> FileResult<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(TEXT_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > TEXT_LIMIT {
        return Err(FileError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "file_too_large",
            "文本编辑上限为 1 MiB",
        ));
    }
    Ok(bytes)
}
fn revision(file: &fs::File, bytes: &[u8]) -> FileResult<String> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok(format!(
        "{}:{}:{}:{}:{}:{:x}",
        m.dev(),
        m.ino(),
        m.len(),
        m.mtime(),
        m.mtime_nsec(),
        Sha256::digest(bytes)
    ))
}
pub struct Upload {
    dir: Dir,
    temp: String,
    name: String,
    pub file: Option<fs::File>,
    service: FileService,
    path: String,
    correlation: String,
    operation: String,
    failure_recorded: bool,
    committed: bool,
}
impl Upload {
    pub fn commit(mut self) -> FileResult<()> {
        let _lock = self
            .service
            .lock
            .lock()
            .map_err(|_| FileError::invalid("文件服务不可用"))?;
        // hard_link creates a name exclusively; a racing destination is never overwritten.
        if let Err(error) = self.dir.hard_link(&self.temp, &self.dir, &self.name) {
            self.service.record_with_id(
                &self.operation,
                &self.path,
                None,
                "failure",
                &self.correlation,
            )?;
            self.failure_recorded = true;
            return Err(error.into());
        }
        if let Err(error) = self.dir.remove_file(&self.temp) {
            self.service.record_with_id(
                &self.operation,
                &self.path,
                None,
                "failure",
                &self.correlation,
            )?;
            self.failure_recorded = true;
            return Err(error.into());
        }
        self.committed = true;
        self.service.record_with_id(
            &self.operation,
            &self.path,
            None,
            "success",
            &self.correlation,
        )
    }
}
impl Drop for Upload {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.dir.remove_file(&self.temp);
            if !self.failure_recorded {
                let _ = self.service.record_with_id(
                    &self.operation,
                    &self.path,
                    None,
                    "failure",
                    &self.correlation,
                );
            }
        }
    }
}

fn rename_no_replace(src: &Dir, name: &str, dest: &Dir, new: &str) -> FileResult<()> {
    let name = CString::new(name).map_err(|_| FileError::invalid("invalid name"))?;
    let new = CString::new(new).map_err(|_| FileError::invalid("invalid name"))?;
    #[cfg(target_os = "linux")]
    let result = unsafe {
        // Rust's bundled musl CRT may omit the renameat2 wrapper. Invoke the
        // Linux syscall directly using live directory FDs and NUL-terminated names.
        libc::syscall(
            libc::SYS_renameat2,
            src.as_raw_fd(),
            name.as_ptr(),
            dest.as_raw_fd(),
            new.as_ptr(),
            libc::RENAME_NOREPLACE,
        ) as i32
    };
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            src.as_raw_fd(),
            name.as_ptr(),
            dest.as_raw_fd(),
            new.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(FileError::invalid("此平台不支持原子非覆盖移动"));
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}
