//! Local review packs. Files stay on this machine. A capability token in the
//! public URL is the only credential for `GET /review/packs/{id}/{token}/…`.

use crate::byte_range::{RangeSelection, select_range, unsatisfiable_content_range};
use axum::{
    Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response as HttpResponse},
    routing::get,
};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::Serialize;
use std::{
    collections::HashSet,
    fs,
    io::{Seek, SeekFrom},
    path::{Component, Path as FsPath, PathBuf},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{io::AsyncReadExt, sync::oneshot, task::spawn_blocking};
use tokio_util::io::ReaderStream;

const MAX_PACKS: usize = 200;
const MAX_FILES: usize = 500;
const MAX_DEPTH: usize = 8;
const MAX_RELATIVE_BYTES: usize = 512;
const MAX_TEXT: usize = 120;
const QUEUE_LIMIT: usize = 32;
const FILE_LIMIT_MIB: u64 = 512;
const FILE_LIMIT: u64 = FILE_LIMIT_MIB * 1024 * 1024;
const DEFAULT_TTL_HOURS: u32 = 168;
const MAX_TTL_HOURS: u32 = 24 * 90;
const PROTECTED_WALK_LIMIT: usize = 4096;
const PROTECTED_WALK_DEPTH: usize = 8;

// Style 3 runs an inline script on the viewer document only. Pack file
// responses stay on FILE_CSP so uploaded HTML cannot call the admin API.
// Video.js is inlined into that viewer script; pack files never receive it.
const VIEWER_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src 'self' blob: data:; media-src 'self' blob:; connect-src 'self' blob:; frame-src 'self'; object-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";
const FILE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; img-src data:; media-src 'self'; script-src 'none'; connect-src 'none'; frame-src 'none'; frame-ancestors 'self'; base-uri 'none'; form-action 'none'";

#[derive(Clone)]
pub struct ReviewConfig {
    pub database: PathBuf,
    pub allowed_roots: Vec<PathBuf>,
    pub protected: Vec<PathBuf>,
    pub data_dir: Option<PathBuf>,
    public_base: Option<String>,
    link_scheme: String,
}

impl ReviewConfig {
    pub fn new(
        database: PathBuf,
        mut allowed_roots: Vec<PathBuf>,
        protected: Vec<PathBuf>,
        public_base: Option<&str>,
    ) -> Result<Self, String> {
        allowed_roots.sort();
        allowed_roots.dedup();
        let public_base = match public_base.map(str::trim).filter(|value| !value.is_empty()) {
            Some(value) => Some(normalize_origin(value, "review public base")?),
            None => None,
        };
        let link_scheme = public_base
            .as_deref()
            .and_then(|base| base.split_once("://").map(|(scheme, _)| scheme.to_owned()))
            .unwrap_or_else(|| "http".into());
        Ok(Self {
            database,
            allowed_roots,
            protected,
            data_dir: None,
            public_base,
            link_scheme,
        })
    }

    pub fn with_data_dir(mut self, data_dir: PathBuf) -> Self {
        self.data_dir = Some(data_dir);
        self
    }

    pub fn with_link_scheme(mut self, scheme: &str) -> Self {
        if matches!(scheme, "http" | "https") {
            self.link_scheme = scheme.to_owned();
        }
        self
    }

    pub fn from_env(
        database: PathBuf,
        mut allowed_roots: Vec<PathBuf>,
        protected: Vec<PathBuf>,
    ) -> Result<Self, String> {
        if let Some(root) = env_nonempty("BOT_REVIEW_ROOT") {
            let path = crate::roots::validate_root_path(FsPath::new(&root))
                .map_err(|error| format!("BOT_REVIEW_ROOT 无效：{error}"))?;
            allowed_roots.push(path);
        }
        let public_base = env_nonempty("BOT_REVIEW_PUBLIC_BASE");
        Self::new(database, allowed_roots, protected, public_base.as_deref())
    }

    pub fn public_base(&self) -> Option<&str> {
        self.public_base.as_deref()
    }
}

/// Choose the share-link origin. Configured `--public-base`,
/// `BOT_REVIEW_PUBLIC_BASE`, then `--web-origin`. `None` means mint-time
/// Host / relative fallback.
pub fn configured_public_base(
    public_base: Option<&str>,
    web_origin: Option<&str>,
) -> Option<String> {
    public_base
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| env_nonempty("BOT_REVIEW_PUBLIC_BASE"))
        .or_else(|| {
            web_origin
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned)
        })
}

#[derive(Debug)]
pub enum ReviewFailure {
    Unconfigured(String),
    Busy,
    Invalid(String),
    NotFound,
    Conflict(String),
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReviewFileLabel {
    pub label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReviewPack {
    pub pack_id: String,
    pub title: String,
    pub creator: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub status: String,
    pub visits: u64,
    pub file_count: u64,
    pub pack_url: Option<String>,
    pub last_visit_at: Option<String>,
    pub files: Vec<ReviewFileLabel>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ReviewPackList {
    pub packs: Vec<ReviewPack>,
    pub truncated: bool,
}

#[derive(Clone)]
struct Ready {
    tx: mpsc::SyncSender<Job>,
    public_base: Option<String>,
    link_scheme: String,
    guard: Arc<PackFileGuard>,
}

#[derive(Clone, Debug, Default)]
struct PackFileGuard {
    protected: Vec<PathBuf>,
    data_dir: Option<PathBuf>,
    startup_ids: HashSet<(u64, u64)>,
}

#[derive(Clone)]
enum Inner {
    Ready(Ready),
    Unavailable(String),
}

#[derive(Clone)]
pub struct ReviewService {
    inner: Inner,
}

enum Job {
    List(oneshot::Sender<Result<Vec<Record>, ReviewFailure>>),
    Get(String, oneshot::Sender<Result<Record, ReviewFailure>>),
    Register(NewPack, oneshot::Sender<Result<Record, ReviewFailure>>),
    Revoke(String, oneshot::Sender<Result<Record, ReviewFailure>>),
    Mint(String, u32, oneshot::Sender<Result<Record, ReviewFailure>>),
    Viewer(
        String,
        String,
        oneshot::Sender<Result<Viewer, ReviewFailure>>,
    ),
    File(
        String,
        String,
        oneshot::Sender<Result<PathBuf, ReviewFailure>>,
    ),
}

struct NewPack {
    title: String,
    creator: String,
    directory: PathBuf,
    files: Vec<String>,
}

struct Record {
    pack_id: String,
    title: String,
    creator: String,
    created_at_unix_ms: i64,
    revoked: bool,
    visits: i64,
    last_visit_at_unix_ms: Option<i64>,
    token: Option<String>,
    token_expires_at_unix_ms: Option<i64>,
    directory: String,
    files: Vec<String>,
}

struct Viewer {
    title: String,
    expires_at: Option<String>,
    files: Vec<ScannedFile>,
}

struct ScannedFile {
    relative: String,
    size: u64,
}

struct Store {
    conn: Connection,
    allowed_roots: Vec<PathBuf>,
    protected: Vec<PathBuf>,
}

impl ReviewService {
    pub fn open(config: ReviewConfig) -> Result<Self, String> {
        let (tx, rx) = mpsc::sync_channel(QUEUE_LIMIT);
        let public_base = config.public_base.clone();
        let link_scheme = config.link_scheme.clone();
        let guard = Arc::new(PackFileGuard::collect(
            &config.protected,
            config.data_dir.as_deref(),
        ));
        let config_for_thread = config;
        thread::Builder::new()
            .name("review-packs".into())
            .spawn(move || worker(config_for_thread, rx))
            .map_err(|error| format!("无法启动审阅包存储线程：{error}"))?;
        Ok(Self {
            inner: Inner::Ready(Ready {
                tx,
                public_base,
                link_scheme,
                guard,
            }),
        })
    }

    pub fn unconfigured(message: impl Into<String>) -> Self {
        Self {
            inner: Inner::Unavailable(message.into()),
        }
    }

    pub fn unconfigured_default() -> Self {
        Self::unconfigured(
            "审阅包存储未启用。请确认数据目录可写，并用 BOT_REVIEW_ROOT 或已授权的文件根目录登记本地审阅包。",
        )
    }

    pub fn link_base(&self, host: Option<&str>) -> String {
        match &self.inner {
            Inner::Ready(ready) => {
                if let Some(base) = &ready.public_base {
                    return base.clone();
                }
                if let Some(host) = host
                    && let Some(origin) = origin_from_host(host, &ready.link_scheme)
                {
                    return origin;
                }
                "/".into()
            }
            Inner::Unavailable(_) => "/".into(),
        }
    }

    pub async fn list(&self, link_base: &str) -> Result<ReviewPackList, ReviewFailure> {
        let records = self.send(Job::List).await?;
        Ok(ReviewPackList {
            packs: records
                .into_iter()
                .map(|record| self.pack(record, link_base))
                .collect(),
            truncated: false,
        })
    }

    pub async fn get(&self, id: &str, link_base: &str) -> Result<ReviewPack, ReviewFailure> {
        let id = parse_pack_id(id).ok_or(ReviewFailure::Invalid("审阅包 ID 无效".into()))?;
        Ok(self.pack(
            self.send(|reply| Job::Get(id.into(), reply)).await?,
            link_base,
        ))
    }

    pub async fn register(
        &self,
        title: &str,
        creator: &str,
        path: &str,
        link_base: &str,
    ) -> Result<ReviewPack, ReviewFailure> {
        let title = clean_label(title, "标题")?;
        let creator = clean_label(creator, "创建者")?;
        let record = self
            .send(|reply| {
                Job::Register(
                    NewPack {
                        title,
                        creator,
                        directory: PathBuf::from(path),
                        files: Vec::new(),
                    },
                    reply,
                )
            })
            .await?;
        Ok(self.pack(record, link_base))
    }

    pub async fn revoke(&self, id: &str, link_base: &str) -> Result<ReviewPack, ReviewFailure> {
        let id = parse_pack_id(id).ok_or(ReviewFailure::Invalid("审阅包 ID 无效".into()))?;
        Ok(self.pack(
            self.send(|reply| Job::Revoke(id.into(), reply)).await?,
            link_base,
        ))
    }

    pub async fn mint(
        &self,
        id: &str,
        ttl_hours: Option<u32>,
        link_base: &str,
    ) -> Result<ReviewPack, ReviewFailure> {
        let id = parse_pack_id(id).ok_or(ReviewFailure::Invalid("审阅包 ID 无效".into()))?;
        let ttl = ttl_hours.unwrap_or(DEFAULT_TTL_HOURS);
        if !(1..=MAX_TTL_HOURS).contains(&ttl) {
            return Err(ReviewFailure::Invalid(format!(
                "预览有效期须在 1 到 {MAX_TTL_HOURS} 小时之间"
            )));
        }
        Ok(self.pack(
            self.send(|reply| Job::Mint(id.into(), ttl, reply)).await?,
            link_base,
        ))
    }

    pub async fn viewer(&self, id: &str, token: &str) -> Result<String, ReviewFailure> {
        if parse_pack_id(id).is_none() || !valid_token(token) {
            return Err(ReviewFailure::NotFound);
        }
        let viewer = self
            .send(|reply| Job::Viewer(id.into(), token.into(), reply))
            .await?;
        Ok(render_viewer(
            &viewer.title,
            &viewer.files,
            viewer.expires_at.as_deref(),
        ))
    }

    pub async fn open_file(
        &self,
        id: &str,
        token: &str,
        relative: &str,
    ) -> Result<(fs::File, u64, &'static str, String), ReviewFailure> {
        if parse_pack_id(id).is_none() || !valid_token(token) {
            return Err(ReviewFailure::NotFound);
        }
        let relative = normalize_relative(relative).ok_or(ReviewFailure::NotFound)?;
        let directory = self
            .send(|reply| Job::File(id.into(), token.into(), reply))
            .await?;
        let guard = match &self.inner {
            Inner::Ready(ready) => ready.guard.clone(),
            Inner::Unavailable(_) => Arc::new(PackFileGuard::default()),
        };
        spawn_blocking(move || open_pack_file(&directory, &relative, &guard))
            .await
            .map_err(|_| ReviewFailure::Busy)?
    }

    async fn send<T>(
        &self,
        build: impl FnOnce(oneshot::Sender<Result<T, ReviewFailure>>) -> Job,
    ) -> Result<T, ReviewFailure> {
        let Inner::Ready(ready) = &self.inner else {
            let message = match &self.inner {
                Inner::Unavailable(message) => message.clone(),
                Inner::Ready(_) => "审阅包存储未启用".into(),
            };
            return Err(ReviewFailure::Unconfigured(message));
        };
        let tx = ready.tx.clone();
        let (reply, rx) = oneshot::channel();
        tx.try_send(build(reply)).map_err(|_| ReviewFailure::Busy)?;
        match tokio::time::timeout(Duration::from_secs(3), rx).await {
            Ok(Ok(result)) => result,
            _ => Err(ReviewFailure::Busy),
        }
    }

    fn pack(&self, record: Record, link_base: &str) -> ReviewPack {
        let now = now_ms();
        let status = status_of(
            record.revoked,
            record.token.as_deref(),
            record.token_expires_at_unix_ms,
            now,
        );
        let pack_url = match (record.token.as_deref(), status) {
            (Some(token), "active") => Some(format!(
                "{link_base}review/packs/{}/{token}/",
                record.pack_id
            )),
            _ => None,
        };
        ReviewPack {
            pack_id: record.pack_id,
            title: record.title,
            creator: record.creator,
            created_at: format_unix_ms(record.created_at_unix_ms).unwrap_or_default(),
            expires_at: record.token_expires_at_unix_ms.and_then(format_unix_ms),
            status: status.into(),
            visits: u64::try_from(record.visits).unwrap_or(0),
            file_count: u64::try_from(record.files.len()).unwrap_or(u64::MAX),
            pack_url,
            last_visit_at: record.last_visit_at_unix_ms.and_then(format_unix_ms),
            files: record
                .files
                .into_iter()
                .map(|label| ReviewFileLabel { label })
                .collect(),
        }
    }
}

fn worker(config: ReviewConfig, rx: mpsc::Receiver<Job>) {
    let store = match Store::open(&config) {
        Ok(store) => store,
        Err(error) => {
            eprintln!("review packs unavailable: {error}");
            while let Ok(job) = rx.recv() {
                fail_job(job, ReviewFailure::Unconfigured(error.clone()));
            }
            return;
        }
    };
    while let Ok(job) = rx.recv() {
        match job {
            Job::List(reply) => {
                let _ = reply.send(store.list());
            }
            Job::Get(id, reply) => {
                let _ = reply.send(store.get(&id));
            }
            Job::Register(pack, reply) => {
                let _ = reply.send(store.register(pack));
            }
            Job::Revoke(id, reply) => {
                let _ = reply.send(store.revoke(&id));
            }
            Job::Mint(id, ttl, reply) => {
                let _ = reply.send(store.mint(&id, ttl));
            }
            Job::Viewer(id, token, reply) => {
                let _ = reply.send(store.viewer(&id, &token));
            }
            Job::File(id, token, reply) => {
                let _ = reply.send(store.file_root(&id, &token));
            }
        }
    }
}

fn fail_job(job: Job, error: ReviewFailure) {
    let error = || match &error {
        ReviewFailure::Unconfigured(message) => ReviewFailure::Unconfigured(message.clone()),
        ReviewFailure::Busy => ReviewFailure::Busy,
        ReviewFailure::Invalid(message) => ReviewFailure::Invalid(message.clone()),
        ReviewFailure::NotFound => ReviewFailure::NotFound,
        ReviewFailure::Conflict(message) => ReviewFailure::Conflict(message.clone()),
    };
    match job {
        Job::List(reply) => {
            let _ = reply.send(Err(error()));
        }
        Job::Get(_, reply)
        | Job::Register(_, reply)
        | Job::Revoke(_, reply)
        | Job::Mint(_, _, reply) => {
            let _ = reply.send(Err(error()));
        }
        Job::Viewer(_, _, reply) => {
            let _ = reply.send(Err(error()));
        }
        Job::File(_, _, reply) => {
            let _ = reply.send(Err(error()));
        }
    }
}

impl Store {
    fn open(config: &ReviewConfig) -> Result<Self, String> {
        if let Some(parent) = config.database.parent()
            && !parent.as_os_str().is_empty()
            && !parent.is_dir()
        {
            return Err(format!("审阅包数据库目录不存在：{}", parent.display()));
        }
        // Bundled SQLite's `SQLITE_OPEN_NOFOLLOW` rejects macOS temp paths
        // under the `/var` symlink with SQLITE_CANTOPEN. Canonicalize the
        // parent only; the final database file still cannot be a symlink.
        let database = match config.database.file_name() {
            Some(name) => {
                let parent = config.database.parent().unwrap_or(FsPath::new(""));
                let parent = if parent.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    parent
                        .canonicalize()
                        .map_err(|error| format!("无法解析审阅包数据库目录：{error}"))?
                };
                parent.join(name)
            }
            None => return Err("审阅包数据库路径缺少文件名".into()),
        };
        let conn = Connection::open_with_flags(
            &database,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|error| format!("无法打开审阅包数据库：{error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&database, fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("无法设置审阅包数据库权限：{error}"))?;
            let mode = fs::metadata(&database)
                .map_err(|error| format!("无法读取审阅包数据库：{error}"))?
                .permissions()
                .mode();
            if mode & 0o077 != 0 {
                return Err("审阅包数据库权限必须为仅所有者可读写".into());
            }
        }
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA busy_timeout=250;
             PRAGMA foreign_keys=ON;",
        )
        .map_err(|error| format!("无法初始化审阅包数据库：{error}"))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| format!("无法读取审阅包数据库版本：{error}"))?;
        if version == 0 {
            conn.execute_batch(
                "CREATE TABLE review_pack (
                    pack_id TEXT PRIMARY KEY,
                    title TEXT NOT NULL,
                    creator TEXT NOT NULL,
                    created_at_unix_ms INTEGER NOT NULL,
                    revoked INTEGER NOT NULL DEFAULT 0,
                    visits INTEGER NOT NULL DEFAULT 0,
                    last_visit_at_unix_ms INTEGER,
                    token TEXT,
                    token_expires_at_unix_ms INTEGER,
                    directory TEXT NOT NULL UNIQUE,
                    files_json TEXT NOT NULL
                );
                PRAGMA user_version = 1;",
            )
            .map_err(|error| format!("无法创建审阅包表：{error}"))?;
        } else if version != 1 {
            return Err(format!("不支持的审阅包数据库版本 {version}"));
        }
        Ok(Self {
            conn,
            allowed_roots: config.allowed_roots.clone(),
            protected: config.protected.clone(),
        })
    }

    fn list(&self) -> Result<Vec<Record>, ReviewFailure> {
        let mut statement = self
            .conn
            .prepare(
                "SELECT pack_id, title, creator, created_at_unix_ms, revoked, visits,
                        last_visit_at_unix_ms, token, token_expires_at_unix_ms, directory, files_json
                 FROM review_pack ORDER BY created_at_unix_ms DESC, pack_id LIMIT ?1",
            )
            .map_err(db_error)?;
        let rows = statement
            .query_map(params![i64::try_from(MAX_PACKS).unwrap_or(200)], |row| {
                read_record(row)
            })
            .map_err(db_error)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(db_error)
    }

    fn get(&self, id: &str) -> Result<Record, ReviewFailure> {
        self.conn
            .query_row(
                "SELECT pack_id, title, creator, created_at_unix_ms, revoked, visits,
                        last_visit_at_unix_ms, token, token_expires_at_unix_ms, directory, files_json
                 FROM review_pack WHERE pack_id = ?1",
                params![id],
                read_record,
            )
            .optional()
            .map_err(db_error)?
            .ok_or(ReviewFailure::NotFound)
    }

    fn register(&self, mut pack: NewPack) -> Result<Record, ReviewFailure> {
        if self.allowed_roots.is_empty() {
            return Err(ReviewFailure::Invalid(
                "尚未配置可登记的目录。请设置 BOT_REVIEW_ROOT，或通过 serve --file-root / roots 授权一个文件根。".into(),
            ));
        }
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM review_pack", [], |row| row.get(0))
            .map_err(db_error)?;
        if count >= i64::try_from(MAX_PACKS).unwrap_or(200) {
            return Err(ReviewFailure::Invalid(format!(
                "审阅包数量已达上限 {MAX_PACKS}"
            )));
        }
        let directory = resolve_pack_dir(&pack.directory, &self.allowed_roots, &self.protected)?;
        pack.files = scan_files(&directory)?;
        let pack_id = format!("pk{}", random_hex(8)?);
        let files_json = serde_json::to_string(&pack.files)
            .map_err(|_| ReviewFailure::Invalid("无法保存文件列表".into()))?;
        let created = now_ms();
        let inserted = self
            .conn
            .execute(
                "INSERT INTO review_pack (
                    pack_id, title, creator, created_at_unix_ms, revoked, visits, directory, files_json
                 ) VALUES (?1, ?2, ?3, ?4, 0, 0, ?5, ?6)",
                params![
                    pack_id,
                    pack.title,
                    pack.creator,
                    created,
                    directory.display().to_string(),
                    files_json
                ],
            )
            .map_err(|error| {
                if error.to_string().contains("UNIQUE") {
                    ReviewFailure::Conflict("该目录已经登记为审阅包".into())
                } else {
                    db_error(error)
                }
            })?;
        if inserted != 1 {
            return Err(ReviewFailure::Busy);
        }
        self.get(&pack_id)
    }

    fn revoke(&self, id: &str) -> Result<Record, ReviewFailure> {
        let updated = self
            .conn
            .execute(
                "UPDATE review_pack
                 SET revoked = 1, token = NULL, token_expires_at_unix_ms = NULL
                 WHERE pack_id = ?1",
                params![id],
            )
            .map_err(db_error)?;
        if updated != 1 {
            return Err(ReviewFailure::NotFound);
        }
        self.get(id)
    }

    fn mint(&self, id: &str, ttl_hours: u32) -> Result<Record, ReviewFailure> {
        let record = self.get(id)?;
        let directory = FsPath::new(&record.directory).to_path_buf();
        let files = scan_files(&directory)?;
        let files_json = serde_json::to_string(&files)
            .map_err(|_| ReviewFailure::Invalid("无法保存文件列表".into()))?;
        let now = now_ms();
        let ttl_ms = i64::from(ttl_hours) * 3_600_000;
        let expires = now.saturating_add(ttl_ms);
        let still_valid = !record.revoked
            && record
                .token
                .as_ref()
                .is_some_and(|token| valid_token(token))
            && record
                .token_expires_at_unix_ms
                .is_some_and(|expiry| expiry > now);
        let token = if still_valid {
            record.token.clone().unwrap_or_default()
        } else {
            random_hex(32)?
        };
        self.conn
            .execute(
                "UPDATE review_pack
                 SET revoked = 0, token = ?1, token_expires_at_unix_ms = ?2, files_json = ?3
                 WHERE pack_id = ?4",
                params![token, expires, files_json, id],
            )
            .map_err(db_error)?;
        self.get(id)
    }

    fn viewer(&self, id: &str, token: &str) -> Result<Viewer, ReviewFailure> {
        let record = self.authorized(id, token)?;
        let files = scan_pack(FsPath::new(&record.directory))?;
        let paths: Vec<&str> = files.iter().map(|file| file.relative.as_str()).collect();
        let files_json = serde_json::to_string(&paths).unwrap_or_else(|_| "[]".into());
        let now = now_ms();
        self.conn
            .execute(
                "UPDATE review_pack
                 SET visits = visits + 1, last_visit_at_unix_ms = ?1, files_json = ?2
                 WHERE pack_id = ?3",
                params![now, files_json, id],
            )
            .map_err(db_error)?;
        Ok(Viewer {
            title: record.title,
            expires_at: record.token_expires_at_unix_ms.and_then(format_unix_ms),
            files,
        })
    }

    fn file_root(&self, id: &str, token: &str) -> Result<PathBuf, ReviewFailure> {
        let record = self.authorized(id, token)?;
        Ok(PathBuf::from(record.directory))
    }

    fn authorized(&self, id: &str, token: &str) -> Result<Record, ReviewFailure> {
        let record = self.get(id).map_err(|_| ReviewFailure::NotFound)?;
        let Some(stored) = record.token.as_deref() else {
            return Err(ReviewFailure::NotFound);
        };
        if stored.len() != token.len() || !bool::from(stored.as_bytes().ct_eq(token.as_bytes())) {
            return Err(ReviewFailure::NotFound);
        }
        if record.revoked {
            return Err(ReviewFailure::NotFound);
        }
        if record
            .token_expires_at_unix_ms
            .is_none_or(|expiry| expiry <= now_ms())
        {
            return Err(ReviewFailure::NotFound);
        }
        Ok(record)
    }
}

fn read_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    let files_json: String = row.get(10)?;
    let files = serde_json::from_str(&files_json).unwrap_or_default();
    Ok(Record {
        pack_id: row.get(0)?,
        title: row.get(1)?,
        creator: row.get(2)?,
        created_at_unix_ms: row.get(3)?,
        revoked: row.get::<_, i64>(4)? != 0,
        visits: row.get(5)?,
        last_visit_at_unix_ms: row.get(6)?,
        token: row.get(7)?,
        token_expires_at_unix_ms: row.get(8)?,
        directory: row.get(9)?,
        files,
    })
}

fn resolve_pack_dir(
    input: &FsPath,
    allowed_roots: &[PathBuf],
    protected: &[PathBuf],
) -> Result<PathBuf, ReviewFailure> {
    if !input.is_absolute() {
        return Err(ReviewFailure::Invalid("目录必须是绝对路径".into()));
    }
    let text = input.to_string_lossy();
    if text.contains('\0') || text.contains('\\') {
        return Err(ReviewFailure::Invalid("目录路径无效".into()));
    }
    let metadata = fs::symlink_metadata(input)
        .map_err(|_| ReviewFailure::Invalid(format!("目录不存在：{}", input.display())))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ReviewFailure::Invalid(
            "审阅包必须是普通目录，不能是软链接".into(),
        ));
    }
    let canonical = input
        .canonicalize()
        .map_err(|_| ReviewFailure::Invalid(format!("无法解析目录：{}", input.display())))?;
    if canonical != input {
        return Err(ReviewFailure::Invalid(
            "目录必须已经是规范绝对路径，不能包含 .、.. 或软链接".into(),
        ));
    }
    let inside = allowed_roots
        .iter()
        .any(|root| canonical.starts_with(root) && canonical != *root);
    if !inside {
        return Err(ReviewFailure::Invalid(
            "目录必须位于 BOT_REVIEW_ROOT 或已授权文件根之内，且不能是根目录本身".into(),
        ));
    }
    if protected.iter().any(|path| path.starts_with(&canonical)) {
        return Err(ReviewFailure::Invalid(
            "该目录包含服务凭据或数据库，不能登记为审阅包".into(),
        ));
    }
    Ok(canonical)
}

fn scan_files(root: &FsPath) -> Result<Vec<String>, ReviewFailure> {
    Ok(scan_pack(root)?
        .into_iter()
        .map(|file| file.relative)
        .collect())
}

fn scan_pack(root: &FsPath) -> Result<Vec<ScannedFile>, ReviewFailure> {
    let dir = Dir::open_ambient_dir(root, ambient_authority())
        .map_err(|_| ReviewFailure::Invalid(format!("无法打开目录 {}", root.display())))?;
    let mut files = Vec::new();
    scan_dir(&dir, "", 0, &mut files)?;
    files.sort_by(|left, right| left.relative.cmp(&right.relative));
    Ok(files)
}

fn scan_dir(
    dir: &Dir,
    prefix: &str,
    depth: usize,
    out: &mut Vec<ScannedFile>,
) -> Result<(), ReviewFailure> {
    if depth > MAX_DEPTH {
        return Err(ReviewFailure::Invalid("目录层级过深".into()));
    }
    for entry in dir
        .entries()
        .map_err(|_| ReviewFailure::Invalid("无法读取目录".into()))?
    {
        let entry = entry.map_err(|_| ReviewFailure::Invalid("无法读取目录项".into()))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') || name.contains('/') || name.contains('\0') {
            continue;
        }
        let relative = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if relative.len() > MAX_RELATIVE_BYTES {
            return Err(ReviewFailure::Invalid("文件路径过长".into()));
        }
        let metadata = entry
            .metadata()
            .map_err(|_| ReviewFailure::Invalid("无法读取文件信息".into()))?;
        if metadata.is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let child = dir
                .open_dir_nofollow(&name)
                .map_err(|_| ReviewFailure::Invalid(format!("无法打开子目录 {relative}")))?;
            scan_dir(&child, &relative, depth + 1, out)?;
        } else if metadata.is_file() {
            if out.len() >= MAX_FILES {
                return Err(ReviewFailure::Invalid(format!(
                    "文件数量超过上限 {MAX_FILES}"
                )));
            }
            out.push(ScannedFile {
                relative,
                size: metadata.len(),
            });
        }
    }
    Ok(())
}

fn open_pack_file(
    root: &FsPath,
    relative: &str,
    guard: &PackFileGuard,
) -> Result<(fs::File, u64, &'static str, String), ReviewFailure> {
    let metadata = fs::symlink_metadata(root).map_err(|_| ReviewFailure::NotFound)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(ReviewFailure::NotFound);
    }
    let dir =
        Dir::open_ambient_dir(root, ambient_authority()).map_err(|_| ReviewFailure::NotFound)?;
    let path = FsPath::new(relative);
    let parent = path.parent().unwrap_or(FsPath::new(""));
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(ReviewFailure::NotFound)?;
    let mut current = dir;
    for component in parent.components() {
        let Component::Normal(part) = component else {
            return Err(ReviewFailure::NotFound);
        };
        let Some(part) = part.to_str() else {
            return Err(ReviewFailure::NotFound);
        };
        current = current
            .open_dir_nofollow(part)
            .map_err(|_| ReviewFailure::NotFound)?;
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    use cap_std::fs::OpenOptionsExt;
    options.custom_flags(libc::O_NONBLOCK);
    let file = current
        .open_with(name, &options)
        .map_err(|_| ReviewFailure::NotFound)?
        .into_std();
    let file_metadata = file.metadata().map_err(|_| ReviewFailure::NotFound)?;
    // Ordinary hard links (`nlink > 1`) stay readable so published media can
    // share an inode with the pack. A hard link whose inode matches a
    // protected credential, database, or data-dir file is denied. Symlinks
    // fail `O_NOFOLLOW`; directories and special files fail `is_file()`.
    if !file_metadata.is_file() {
        return Err(ReviewFailure::NotFound);
    }
    if guard.denies(&file) {
        return Err(ReviewFailure::NotFound);
    }
    if file_metadata.len() > FILE_LIMIT {
        return Err(ReviewFailure::Invalid(preview_limit_message()));
    }
    let mime = mime_for(name);
    Ok((file, file_metadata.len(), mime, name.to_owned()))
}

impl PackFileGuard {
    fn collect(protected: &[PathBuf], data_dir: Option<&FsPath>) -> Self {
        let mut protected = protected.to_vec();
        if let Some(data_dir) = data_dir {
            protected.push(data_dir.to_path_buf());
        }
        protected.sort();
        protected.dedup();
        let data_dir =
            data_dir.map(|path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf()));
        let startup_ids = collect_file_ids(&protected, data_dir.as_deref());
        Self {
            protected,
            data_dir,
            startup_ids,
        }
    }

    fn denies(&self, file: &fs::File) -> bool {
        if self.protected.is_empty() && self.data_dir.is_none() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Ok(metadata) = file.metadata() {
                let id = (metadata.dev(), metadata.ino());
                if self.startup_ids.contains(&id) {
                    return true;
                }
                let fresh = collect_file_ids(&self.protected, self.data_dir.as_deref());
                if fresh.contains(&id) {
                    return true;
                }
            }
        }
        if let Some(path) = opened_path(file) {
            if let Some(data_dir) = &self.data_dir
                && path_is_inside(&path, data_dir)
            {
                return true;
            }
            // Ancestor directories such as a legacy install dir are on the
            // protected list so the file manager can hide them. They must not
            // make every pack file under that ancestor look like a secret.
            if self.protected.iter().any(|protected| {
                protected.is_file() && (path == *protected || path_is_inside(&path, protected))
            }) {
                return true;
            }
        }
        false
    }
}

fn path_is_inside(path: &FsPath, root: &FsPath) -> bool {
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    path == root || path.starts_with(&root)
}

fn opened_path(file: &fs::File) -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        None
    }
}

fn collect_file_ids(protected: &[PathBuf], data_dir: Option<&FsPath>) -> HashSet<(u64, u64)> {
    let mut ids = HashSet::new();
    for path in protected {
        // Record protected files only. Walking ancestor directories such as a
        // legacy install dir would mark ordinary pack media as protected.
        if fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file()) {
            collect_path_ids(path, 0, &mut ids);
        }
    }
    if let Some(data_dir) = data_dir {
        collect_path_ids(data_dir, 0, &mut ids);
    }
    ids
}

fn collect_path_ids(path: &FsPath, depth: usize, ids: &mut HashSet<(u64, u64)>) {
    if ids.len() >= PROTECTED_WALK_LIMIT || depth > PROTECTED_WALK_DEPTH {
        return;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if metadata.file_type().is_symlink() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.is_file() {
            ids.insert((metadata.dev(), metadata.ino()));
            return;
        }
    }
    #[cfg(not(unix))]
    {
        if metadata.is_file() {
            return;
        }
    }
    if !metadata.is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        if ids.len() >= PROTECTED_WALK_LIMIT {
            return;
        }
        collect_path_ids(&entry.path(), depth + 1, ids);
    }
}

fn preview_limit_message() -> String {
    format!("文件超过 {FILE_LIMIT_MIB} MiB，无法预览")
}

fn normalize_relative(value: &str) -> Option<String> {
    if value.is_empty() || value == "index.html" || value.contains('\0') || value.contains('\\') {
        return None;
    }
    let mut clean = Vec::new();
    for component in FsPath::new(value).components() {
        match component {
            Component::Normal(part) => {
                let part = part.to_str()?;
                if part.starts_with('.') {
                    return None;
                }
                clean.push(part);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    if clean.is_empty() {
        return None;
    }
    let joined = clean.join("/");
    (joined.len() <= MAX_RELATIVE_BYTES).then_some(joined)
}

pub fn public_routes(service: ReviewService) -> Router {
    Router::new()
        .route(
            "/review/packs/{pack_id}/{token}",
            get(redirect_viewer).head(redirect_viewer),
        )
        .route(
            "/review/packs/{pack_id}/{token}/",
            get(show_viewer).head(show_viewer),
        )
        .route(
            "/review/packs/{pack_id}/{token}/{*path}",
            get(show_path).head(show_path),
        )
        .with_state(service)
}

async fn redirect_viewer(Path((pack_id, token)): Path<(String, String)>) -> HttpResponse {
    if parse_pack_id(&pack_id).is_none() || !valid_token(&token) {
        return public_error(ReviewFailure::NotFound);
    }
    let location = format!("/review/packs/{pack_id}/{token}/");
    let Ok(location) = HeaderValue::from_str(&location) else {
        return public_error(ReviewFailure::NotFound);
    };
    let mut response = (StatusCode::TEMPORARY_REDIRECT, Body::empty()).into_response();
    response.headers_mut().insert(header::LOCATION, location);
    response
}

async fn show_viewer(
    State(service): State<ReviewService>,
    Path((pack_id, token)): Path<(String, String)>,
) -> HttpResponse {
    match service.viewer(&pack_id, &token).await {
        Ok(html) => html_response(StatusCode::OK, html, VIEWER_CSP),
        Err(error) => public_error(error),
    }
}

async fn show_path(
    State(service): State<ReviewService>,
    Path((pack_id, token, path)): Path<(String, String, String)>,
    uri: Uri,
    method: Method,
    headers: HeaderMap,
) -> HttpResponse {
    if path.is_empty() || path == "index.html" {
        return show_viewer(State(service), Path((pack_id, token))).await;
    }
    let attachment = download_requested(uri.query());
    match service.open_file(&pack_id, &token, &path).await {
        Ok((file, size, mime, name)) => {
            file_response(method, &headers, file, size, mime, &name, attachment)
        }
        Err(error) => file_public_error(error),
    }
}

fn download_requested(query: Option<&str>) -> bool {
    let Some(query) = query.filter(|value| !value.is_empty()) else {
        return false;
    };
    query.split('&').any(|pair| {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        key == "download" && value == "1"
    })
}

fn file_response(
    method: Method,
    request_headers: &HeaderMap,
    mut file: fs::File,
    size: u64,
    mime: &'static str,
    name: &str,
    attachment: bool,
) -> HttpResponse {
    let range_header = request_headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok());
    let partial = match select_range(range_header, size) {
        RangeSelection::Unsatisfiable => return unsatisfiable_file_range(size),
        RangeSelection::Full => None,
        RangeSelection::Partial(range) => Some(range),
    };
    let (status, start, length) = match partial {
        Some(range) => (StatusCode::PARTIAL_CONTENT, range.start, range.len()),
        None => (StatusCode::OK, 0, size),
    };
    if method != Method::HEAD && start > 0 && file.seek(SeekFrom::Start(start)).is_err() {
        return file_public_error(ReviewFailure::Busy);
    }
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        let stream =
            ReaderStream::with_capacity(tokio::fs::File::from_std(file).take(length), 64 * 1024);
        Body::from_stream(stream)
    };
    let mut headers = HeaderMap::new();
    let content_type = if attachment {
        "application/octet-stream"
    } else {
        mime
    };
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&length.to_string()).unwrap_or(HeaderValue::from_static("0")),
    );
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(FILE_CSP),
    );
    if let Ok(value) = HeaderValue::from_str(&content_disposition(name, attachment)) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    if let Some(range) = partial
        && let Ok(value) = HeaderValue::from_str(&range.content_range(size))
    {
        headers.insert(header::CONTENT_RANGE, value);
    }
    (status, headers, body).into_response()
}

fn content_disposition(name: &str, attachment: bool) -> String {
    let kind = if attachment { "attachment" } else { "inline" };
    let ascii_filename = !name.is_empty()
        && name
            .bytes()
            .all(|byte| (0x20..0x7f).contains(&byte) && !matches!(byte, b'"' | b'\\' | b';'));
    if ascii_filename {
        return format!("{kind}; filename=\"{name}\"");
    }
    let mut fallback = String::with_capacity(name.len());
    for character in name.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
            fallback.push(character);
        } else {
            fallback.push('_');
        }
    }
    if fallback.is_empty() || fallback.chars().all(|character| character == '_') {
        fallback = "download".to_owned();
    }
    format!(
        "{kind}; filename=\"{fallback}\"; filename*=UTF-8''{}",
        percent_encode(name)
    )
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn unsatisfiable_file_range(size: u64) -> HttpResponse {
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(FILE_CSP),
    );
    if let Ok(value) = HeaderValue::from_str(&unsatisfiable_content_range(size)) {
        headers.insert(header::CONTENT_RANGE, value);
    }
    (StatusCode::RANGE_NOT_SATISFIABLE, headers).into_response()
}

fn html_response(status: StatusCode, body: String, csp: &str) -> HttpResponse {
    let mut response = (status, Body::from(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(csp) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    response
}

fn public_error(error: ReviewFailure) -> HttpResponse {
    let (status, message) = match error {
        ReviewFailure::NotFound => (StatusCode::NOT_FOUND, "链接无效或已失效"),
        ReviewFailure::Invalid(_) => (StatusCode::NOT_FOUND, "链接无效或已失效"),
        ReviewFailure::Unconfigured(_) | ReviewFailure::Busy | ReviewFailure::Conflict(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "审阅服务暂时不可用")
        }
    };
    html_response(status, error_document(message), FILE_CSP)
}

// File-open `Invalid` (oversize and any other open rejection) is shown to the
// caller. Token and path failures stay on the generic missing-link page.
fn file_public_error(error: ReviewFailure) -> HttpResponse {
    let (status, message) = file_open_failure(error);
    html_response(status, error_document(&message), FILE_CSP)
}

fn file_open_failure(error: ReviewFailure) -> (StatusCode, String) {
    match error {
        ReviewFailure::Invalid(message) => {
            let status = if message == preview_limit_message() {
                StatusCode::PAYLOAD_TOO_LARGE
            } else {
                StatusCode::BAD_REQUEST
            };
            (status, message)
        }
        ReviewFailure::NotFound => (StatusCode::NOT_FOUND, "链接无效或已失效".into()),
        ReviewFailure::Unconfigured(_) | ReviewFailure::Busy | ReviewFailure::Conflict(_) => {
            (StatusCode::SERVICE_UNAVAILABLE, "审阅服务暂时不可用".into())
        }
    }
}

fn error_document(message: &str) -> String {
    let message = escape(message);
    format!("<!doctype html><meta charset=\"utf-8\"><title>{message}</title><p>{message}</p>")
}

#[derive(Serialize)]
struct ViewerManifest<'a> {
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at: Option<&'a str>,
    files: Vec<ViewerManifestFile<'a>>,
}

#[derive(Serialize)]
struct ViewerManifestFile<'a> {
    name: &'a str,
    label: &'a str,
    url: String,
    #[serde(rename = "type")]
    kind: &'static str,
    size_human: String,
}

fn render_viewer(title: &str, files: &[ScannedFile], expires_at: Option<&str>) -> String {
    let manifest = ViewerManifest {
        title,
        expires_at,
        files: files
            .iter()
            .map(|file| ViewerManifestFile {
                name: &file.relative,
                label: &file.relative,
                url: encode_path(&file.relative),
                kind: file_kind(&file.relative),
                size_human: human_size(file.size),
            })
            .collect(),
    };
    let json = embed_json(&manifest);
    let template = include_str!("review_viewer.html");
    let videojs = embed_vendor_script(include_str!("vendor/videojs-html-10.3.0/videojs-html.js"));
    let marked = embed_vendor_script(include_str!("vendor/marked-18.1.1/marked.umd.js"));
    let purify = embed_vendor_script(include_str!("vendor/dompurify-3.4.17/purify.min.js"));
    let media_preview = embed_vendor_script(include_str!("../web/src/mediaPreviewRuntime.js"));
    let theme = embed_vendor_script(include_str!("../web/src/themeRuntime.js"));
    let (head, rest) = template
        .split_once("__VMOPS_TITLE__")
        .expect("viewer template title slot");
    let (after_title, rest) = rest
        .split_once("__VMOPS_THEME__")
        .expect("viewer template theme slot");
    let (after_theme, rest) = rest
        .split_once("__VMOPS_VIDEOJS__")
        .expect("viewer template video.js slot");
    let (after_videojs, rest) = rest
        .split_once("__VMOPS_MARKED__")
        .expect("viewer template marked slot");
    let (after_marked, rest) = rest
        .split_once("__VMOPS_PURIFY__")
        .expect("viewer template purify slot");
    let (after_purify, rest) = rest
        .split_once("__VMOPS_MEDIA_PREVIEW__")
        .expect("viewer template media preview slot");
    let (after_media_preview, tail) = rest
        .split_once("__VMOPS_MANIFEST__")
        .expect("viewer template manifest slot");
    let mut html = String::with_capacity(
        template.len()
            + json.len()
            + title.len()
            + videojs.len()
            + marked.len()
            + purify.len()
            + media_preview.len()
            + theme.len(),
    );
    html.push_str(head);
    html.push_str(&escape(title));
    html.push_str(after_title);
    html.push_str(&theme);
    html.push_str(after_theme);
    html.push_str(&videojs);
    html.push_str(after_videojs);
    html.push_str(&marked);
    html.push_str(after_marked);
    html.push_str(&purify);
    html.push_str(after_purify);
    html.push_str(&media_preview);
    html.push_str(after_media_preview);
    html.push_str(&json);
    html.push_str(tail);
    html
}

fn embed_vendor_script(source: &str) -> String {
    let mut without_map = String::with_capacity(source.len());
    for line in source.split_inclusive('\n') {
        if line.trim_start().starts_with("//# sourceMappingURL=") {
            continue;
        }
        without_map.push_str(line);
    }
    if !without_map.ends_with('\n') {
        without_map.push('\n');
    }
    neutralize_script_end_tag(&without_map)
}

fn neutralize_script_end_tag(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(index) = find_ignore_ascii_case(rest, "</script") {
        out.push_str(&rest[..index]);
        out.push_str("<\\/script");
        rest = &rest[index + "</script".len()..];
    }
    out.push_str(rest);
    out
}

fn find_ignore_ascii_case(haystack: &str, needle: &str) -> Option<usize> {
    let bytes = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || bytes.len() < needle.len() {
        return None;
    }
    bytes
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle))
}

fn embed_json(value: &impl Serialize) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "{}".into())
        .replace('<', "\\u003c")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

fn human_size(bytes: u64) -> String {
    let mut value = bytes as f64;
    let mut unit = "B";
    for next in ["KB", "MB", "GB"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "B" {
        format!("{value:.0} {unit}")
    } else {
        format!("{value:.1} {unit}")
    }
}

fn file_kind(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" => "image",
        "mp3" | "m4a" | "aac" | "wav" | "ogg" | "flac" => "audio",
        "mp4" | "webm" | "mov" | "m4v" => "video",
        "vtt" | "srt" => "subtitle",
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "txt" | "csv" | "json" | "yaml" | "yml" | "log" => "text",
        "pdf" => "pdf",
        _ => "file",
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn encode_path(value: &str) -> String {
    let mut encoded = String::new();
    for character in value.chars() {
        if character == '/'
            || character.is_ascii_alphanumeric()
            || matches!(character, '-' | '_' | '.' | '~')
            || !character.is_ascii()
        {
            encoded.push(character);
        } else {
            for byte in character.encode_utf8(&mut [0; 4]).bytes() {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    encoded
}

fn mime_for(name: &str) -> &'static str {
    match name
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "txt" | "md" | "markdown" | "log" | "yaml" | "yml" | "srt" => "text/plain; charset=utf-8",
        "vtt" => "text/vtt; charset=utf-8",
        "json" => "application/json",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "csv" => "text/csv; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn status_of(
    revoked: bool,
    token: Option<&str>,
    expires_at: Option<i64>,
    now: i64,
) -> &'static str {
    if revoked {
        return "revoked";
    }
    match (token, expires_at) {
        (Some(token), Some(expires)) if valid_token(token) && expires > now => "active",
        (Some(_), Some(_)) => "expired",
        _ => "pending",
    }
}

fn clean_label(value: &str, name: &str) -> Result<String, ReviewFailure> {
    let text = value.trim();
    if text.is_empty() || text.chars().count() > MAX_TEXT || text.chars().any(char::is_control) {
        return Err(ReviewFailure::Invalid(format!(
            "{name}须为 1–{MAX_TEXT} 个字符，且不能包含控制字符"
        )));
    }
    Ok(text.to_owned())
}

fn parse_pack_id(value: &str) -> Option<&str> {
    let bytes = value.as_bytes();
    (bytes.len() == 18
        && bytes.starts_with(b"pk")
        && bytes[2..].iter().all(|byte| byte.is_ascii_hexdigit()))
    .then_some(value)
}

fn valid_token(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn random_hex(bytes: usize) -> Result<String, ReviewFailure> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|_| ReviewFailure::Busy)?;
    Ok(buffer.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn now_ms() -> i64 {
    i64::try_from(crate::model::unix_ms()).unwrap_or(i64::MAX)
}

fn db_error(error: rusqlite::Error) -> ReviewFailure {
    ReviewFailure::Invalid(format!("审阅包存储失败：{error}"))
}

fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn origin_from_host(host: &str, scheme: &str) -> Option<String> {
    let host = host.trim();
    if host.is_empty() || host.contains('/') || host.contains('\\') || host.contains('@') {
        return None;
    }
    let scheme = if matches!(scheme, "http" | "https") {
        scheme
    } else {
        "http"
    };
    normalize_origin(&format!("{scheme}://{host}"), "Host").ok()
}

fn normalize_origin(value: &str, label: &str) -> Result<String, String> {
    let mut url = reqwest::Url::parse(value).map_err(|_| format!("{label} 不是有效的 URL"))?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !(url.path() == "/" || url.path().is_empty())
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(format!("{label} 必须是不带路径和用户信息的 http(s) 源站"));
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    let mut text = url.as_str().to_owned();
    if !text.ends_with('/') {
        text.push('/');
    }
    Ok(text)
}

fn format_unix_ms(ms: i64) -> Option<String> {
    if ms < 0 {
        return None;
    }
    let seconds = ms.div_euclid(1000);
    let millis = u32::try_from(ms.rem_euclid(1000)).ok()?;
    let days = seconds.div_euclid(86_400);
    let tod = u32::try_from(seconds.rem_euclid(86_400)).ok()?;
    let (year, month, day) = civil_from_days(days);
    if !(1..=9999).contains(&year) {
        return None;
    }
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

fn civil_from_days(mut days: i64) -> (i32, u32, u32) {
    days += 719_468;
    let era = if days >= 0 { days } else { days - 146_096 } / 146_097;
    let day_of_era = u64::try_from(days - era * 146_097).unwrap_or(0);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let mut year = i64::try_from(year_of_era).unwrap_or(0) + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    if month <= 2 {
        year += 1;
    }
    (
        i32::try_from(year).unwrap_or(0),
        u32::try_from(month).unwrap_or(0),
        u32::try_from(day).unwrap_or(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_blocks_accidental_double_click_enlarge() {
        let html = render_viewer("图", &[scanned("shot.png", 10)], None);
        assert!(html.contains("touch-action:manipulation"));
        assert!(html.contains("addEventListener('dblclick'"));
        assert!(html.contains("video, audio, input, textarea, select"));
        assert!(html.contains("<img class=\"preview\""));
        assert!(!html.contains("zoomed"));
        assert!(!html.contains("zoom-in"));
        assert!(!html.contains("img.onclick"));
        assert!(!html.contains("user-scalable"));
        assert!(!html.contains("maximum-scale"));
        assert!(html.contains("class=\"rail collapsed\""));
        assert!(html.contains("class=\"drawer-toggle\""));
        assert!(html.contains("class=\"mobile-nav\""));
        assert!(html.contains("translateX(-100%)"));
        assert!(html.contains("let listOpen = false"));
    }

    #[test]
    fn viewer_file_list_stays_open_on_wide_screens_and_slides_in_on_narrow_ones() {
        let html = render_viewer(
            "多文件",
            &[scanned("episode.mp3", 1200), scanned("notes.md", 20)],
            None,
        );
        assert!(html.contains("class=\"rail collapsed\""));
        assert!(html.contains("class=\"drawer-scrim\""));
        assert!(html.contains("let listOpen = false"));
        assert!(html.contains("files.length > 1"));
        assert!(html.contains("narrowDrawer()"));
        assert!(html.contains("matchMedia('(max-width: 768px)')"));
        assert!(html.contains("const open = narrow && listOpen"));
        assert!(html.contains("idx = +btn.dataset.i; listOpen = false"));
        assert!(html.contains("打开文件列表"));
        assert!(!html.contains(">展开列表<"));
        assert!(!html.contains("flex-direction:row; gap:6px; overflow-x:auto"));
        let (wide, narrow) = html
            .split_once("@media (max-width: 768px)")
            .expect("narrow breakpoint");
        assert!(wide.contains("position:sticky"));
        assert!(wide.contains("width:300px"));
        assert!(!wide.contains("translateX(-100%)"));
        assert!(narrow.contains("position:fixed"));
        assert!(narrow.contains("translateX(-100%)"));
    }

    #[test]
    fn viewer_embeds_style3_manifest_and_escapes_title() {
        let html = render_viewer(
            "季度 <报告>",
            &[
                scanned("</script>.md", 3),
                scanned("报告.pdf", 2048),
                scanned("子目录/附录.txt", 12),
                scanned("a b.png", 10),
                scanned("notes.markdown", 4),
            ],
            Some("2026-10-28T00:00:00.000Z"),
        );
        assert!(html.contains("<title>季度 &lt;报告&gt;</title>"));
        assert!(!html.contains("季度 <报告>"));
        assert!(html.contains("class=\"rail collapsed\""));
        assert!(html.contains("class=\"drawer-toggle\""));
        assert!(html.contains("class=\"mobile-nav\""));
        assert!(html.contains("M4 7h16M4 12h16M4 17h16"));
        assert!(!html.contains("class=\"sidebar\""));
        assert!(!html.contains("class=\"mobile-list\""));
        assert!(!html.contains(">展开列表<"));
        assert_eq!(html.matches("</script>").count(), 2);
        assert!(!html.contains("__VMOPS_"));
        assert!(!html.contains("sourceMappingURL"));
        assert!(!html.contains("rendered_url"));
        assert!(!html.contains("f.rendered_url"));
        let manifest = manifest_json(&html);
        assert_eq!(manifest["title"], "季度 <报告>");
        assert_eq!(manifest["expires_at"], "2026-10-28T00:00:00.000Z");
        assert!(manifest.get("rendered_url").is_none());
        let files = manifest["files"].as_array().unwrap();
        assert_eq!(files.len(), 5);
        let by_name = |name: &str| {
            files
                .iter()
                .find(|file| file["name"] == name)
                .unwrap_or_else(|| panic!("missing {name}"))
        };
        let markdown = by_name("</script>.md");
        assert_eq!(markdown["type"], "markdown");
        assert_eq!(markdown["label"], "</script>.md");
        assert_eq!(markdown["url"], "%3C/script%3E.md");
        assert!(markdown.get("rendered_url").is_none());
        assert_eq!(by_name("报告.pdf")["type"], "pdf");
        assert_eq!(by_name("报告.pdf")["url"], "报告.pdf");
        assert_eq!(by_name("报告.pdf")["size_human"], "2.0 KB");
        assert_eq!(by_name("子目录/附录.txt")["type"], "text");
        assert_eq!(by_name("子目录/附录.txt")["url"], "子目录/附录.txt");
        assert_eq!(by_name("子目录/附录.txt")["size_human"], "12 B");
        assert_eq!(by_name("a b.png")["type"], "image");
        assert_eq!(by_name("a b.png")["url"], "a%20b.png");
        assert_eq!(by_name("notes.markdown")["type"], "markdown");
    }

    #[test]
    fn viewer_plays_audio_and_video_with_videojs() {
        let html = render_viewer(
            "样片",
            &[
                scanned("tip.mp3", 1200),
                scanned("clip.mp4", 4096),
                scanned("clip.vtt", 40),
            ],
            None,
        );
        let videojs_at = html.find("Video.js 10.3.0").expect("version marker");
        let skin_at = html.find("video-skin").expect("default skin");
        let shared_at = html
            .find("function mountMediaPlayer")
            .expect("shared player");
        let native_at = html
            .find("function vmopsNativeShell")
            .expect("native fallback");
        assert!(videojs_at < skin_at && skin_at < shared_at && shared_at < native_at);
        assert!(html.contains("previewApi.mountMediaPlayer"));
        assert!(html.contains("parseId3Cover"));
        assert!(html.contains("bytes=0-9"));
        assert!(html.contains("audio-cover"));
        assert!(html.contains("video-player"));
        assert!(html.contains("audio-player"));
        assert!(html.contains("audio-skin"));
        assert!(html.contains("media-i18n"));
        assert!(html.contains("window.__vmopsVideojs"));
        assert!(html.contains("zh-CN"));
        assert!(html.contains("Shift"));
        assert!(!html.contains("media-jump"));
        assert!(!html.contains(".media-controls"));
        assert!(!html.contains("media-chrome"));
        assert!(!html.contains("media-controller"));
        assert!(html.contains("bot-vm-ops.theme"));
        assert!(html.contains("data-theme-choice=\"system\""));
        assert!(html.contains("function resolveTheme"));
        let theme_at = html.find("bot-vm-ops.theme").expect("theme key");
        let style_at = html.find("<style>").expect("viewer style");
        assert!(theme_at < style_at, "theme boots before the first paint");
        assert!(html.contains("vmopsFallbackShell"));
        assert!(html.contains("onPlayBlocked"));
        assert!(html.contains("customElements"));
        assert!(html.contains(": '下载'"));
        assert!(html.contains("download=1"));
        assert!(html.contains("data-vmops-native"));
        assert!(html.contains("NotAllowedError"));
        assert!(html.contains("playsinline"));
        assert!(!html.contains("<video controls slot=\"media\""));
        assert!(html.contains("<video controls playsinline preload=\"metadata\""));
        assert!(html.contains("function unsupportedProven"));
        assert!(!html.contains("media.textContent = labels.videoUnsupported"));
        assert!(!html.contains(">当前浏览器不支持播放此视频。</video>"));
        assert!(html.contains("<audio controls preload=\"metadata\""));
        let vendor_at = html.find("try {").expect("vendor try");
        let flag_at = html.find("window.__vmopsVideojs = false").expect("flag");
        assert!(vendor_at < flag_at);
        assert!(!html.contains(" data-act="));
        assert!(!html.contains("class=\"controls\""));
        assert!(!html.contains("cdn.jsdelivr"));
        assert!(!html.contains("src=\"video.js"));
        assert!(!html.contains("sourceMappingURL"));
        assert!(!html.contains("__VMOPS_"));
        assert_eq!(html.matches("</script>").count(), 2);
        assert!(html.contains(
            "video-player, audio-player, video-skin, audio-skin, .media-preview, video, audio, input, textarea, select"
        ));
        assert!(html.contains(
            "target.closest('video-player, audio-player, video-skin, audio-skin, .media-preview')"
        ));
        assert!(FILE_CSP.contains("script-src 'none'"));
        assert!(!FILE_CSP.contains("video.js"));
        let manifest = manifest_json(&html);
        assert_eq!(manifest["files"][0]["type"], "audio");
        assert_eq!(manifest["files"][1]["type"], "video");
        assert_eq!(manifest["files"][2]["type"], "subtitle");
    }

    #[test]
    fn viewer_renders_markdown_in_the_page_and_leaves_pdf_iframes() {
        let html = render_viewer(
            "说明",
            &[scanned("说明.md", 32), scanned("图.pdf", 8)],
            None,
        );
        let marked_at = html.find("marked v18.1.1").expect("marked");
        let purify_at = html.find("DOMPurify 3.4.17").expect("dompurify");
        let render_at = html.find("function renderMarkdown").expect("renderer");
        assert!(marked_at < purify_at && purify_at < render_at);
        assert!(html.contains("marked.parse"));
        assert!(html.contains("DOMPurify.sanitize"));
        assert!(html.contains("DOMPurify.isSupported"));
        assert!(html.contains("safeMarkdownLink"));
        assert!(html.contains("safeMarkdownImage"));
        assert!(html.contains("无法渲染 Markdown，已显示源码"));
        assert!(html.contains("fetch(f.url)"));
        assert!(!html.contains("f.rendered_url"));
        assert!(html.contains("} else if (f.type === 'pdf')"));
        assert!(html.contains("title=\"pdf\""));
        assert!(html.contains("touch-action:manipulation"));
        assert!(html.contains("addEventListener('dblclick'"));
        assert!(!html.contains("img.onclick"));
        assert!(!html.contains("zoomed"));
        assert_eq!(html.matches("</script>").count(), 2);
        let manifest = manifest_json(&html);
        assert_eq!(manifest["files"][0]["type"], "markdown");
        assert!(manifest["files"][0].get("rendered_url").is_none());
        assert_eq!(manifest["files"][1]["type"], "pdf");
        assert!(FILE_CSP.contains("script-src 'none'"));
        assert!(!FILE_CSP.contains("script-src 'unsafe-inline'"));
    }

    #[test]
    fn viewer_download_survives_a_missing_videojs() {
        let html = render_viewer(
            "样片",
            &[scanned("clip.mp4", 32), scanned("tip.mp3", 8)],
            None,
        );
        let native = html
            .find("function vmopsNativeShell")
            .expect("native shell");
        let fallback = html.find("function vmopsFallbackShell").expect("fallback");
        assert!(native < fallback);
        assert!(html.contains("return vmopsNativeShell"));
        let mount_call = html
            .find("previewApi.mountMediaPlayer")
            .expect("shared mount");
        let fallback_call = html
            .find("host.innerHTML = vmopsFallbackShell")
            .expect("fallback call");
        assert!(mount_call < fallback_call);
        assert!(html.contains("window.__vmopsVideojs = false"));
        assert!(html.contains("target=\"_blank\""));
        assert!(html.contains("vmopsIos"));
        assert!(!html.contains("href=\"'+f.url+'\" download"));
    }

    #[test]
    fn download_query_switches_disposition_and_keeps_ascii_inline() {
        assert!(!download_requested(None));
        assert!(!download_requested(Some("")));
        assert!(!download_requested(Some("download=0")));
        assert!(!download_requested(Some("file=download")));
        assert!(download_requested(Some("download=1")));
        assert!(download_requested(Some("x=1&download=1")));
        assert_eq!(
            content_disposition("translated.mp4", false),
            "inline; filename=\"translated.mp4\""
        );
        assert_eq!(
            content_disposition("translated.mp4", true),
            "attachment; filename=\"translated.mp4\""
        );
        assert_eq!(
            content_disposition("片段.mp4", true),
            "attachment; filename=\"__.mp4\"; filename*=UTF-8''%E7%89%87%E6%AE%B5.mp4"
        );
        assert!(content_disposition("片段.mp4", false).starts_with("inline;"));
        assert!(HeaderValue::from_str(&content_disposition("片段.mp4", true)).is_ok());
    }

    #[test]
    fn embedded_vendor_script_cannot_close_the_viewer_script() {
        assert_eq!(
            neutralize_script_end_tag("alert(1)</ScRiPt>"),
            "alert(1)<\\/script>"
        );
        assert_eq!(
            embed_vendor_script("ok\n//# sourceMappingURL=marked.umd.js.map\n"),
            "ok\n"
        );
    }

    #[test]
    fn viewer_classifies_style3_extensions_and_media_types() {
        for (name, kind) in [
            ("a.jpg", "image"),
            ("a.JPEG", "image"),
            ("a.png", "image"),
            ("a.gif", "image"),
            ("a.webp", "image"),
            ("a.svg", "image"),
            ("a.avif", "image"),
            ("a.mp3", "audio"),
            ("a.m4a", "audio"),
            ("a.aac", "audio"),
            ("a.wav", "audio"),
            ("a.ogg", "audio"),
            ("a.flac", "audio"),
            ("a.mp4", "video"),
            ("a.webm", "video"),
            ("a.mov", "video"),
            ("a.m4v", "video"),
            ("a.vtt", "subtitle"),
            ("a.srt", "subtitle"),
            ("a.md", "markdown"),
            ("a.markdown", "markdown"),
            ("a.html", "html"),
            ("a.htm", "html"),
            ("a.txt", "text"),
            ("a.csv", "text"),
            ("a.json", "text"),
            ("a.yaml", "text"),
            ("a.yml", "text"),
            ("a.log", "text"),
            ("a.pdf", "pdf"),
            ("a.bin", "file"),
            ("README", "file"),
        ] {
            assert_eq!(file_kind(name), kind, "{name}");
        }
        assert_eq!(mime_for("a.mp3"), "audio/mpeg");
        assert_eq!(mime_for("a.m4a"), "audio/mp4");
        assert_eq!(mime_for("a.wav"), "audio/wav");
        assert_eq!(mime_for("a.ogg"), "audio/ogg");
        assert_eq!(mime_for("a.flac"), "audio/flac");
        assert_eq!(mime_for("a.mp4"), "video/mp4");
        assert_eq!(mime_for("a.mov"), "video/quicktime");
        assert_eq!(mime_for("a.vtt"), "text/vtt; charset=utf-8");
        assert_eq!(mime_for("a.png"), "image/png");
        assert_eq!(mime_for("a.avif"), "image/avif");
        assert_eq!(mime_for("a.md"), "text/plain; charset=utf-8");
        assert!(VIEWER_CSP.contains("script-src 'unsafe-inline'"));
        assert!(VIEWER_CSP.contains("style-src 'unsafe-inline'"));
        assert!(VIEWER_CSP.contains("img-src 'self' blob: data:"));
        assert!(VIEWER_CSP.contains("media-src 'self' blob:"));
        assert!(VIEWER_CSP.contains("connect-src 'self' blob:"));
        assert!(VIEWER_CSP.contains("frame-src 'self'"));
        assert!(FILE_CSP.contains("script-src 'none'"));
        assert!(!FILE_CSP.contains("script-src 'unsafe-inline'"));
    }

    fn scanned(relative: &str, size: u64) -> ScannedFile {
        ScannedFile {
            relative: relative.into(),
            size,
        }
    }

    fn manifest_json(html: &str) -> serde_json::Value {
        let marker = "const M = ";
        let start = html.find(marker).expect("manifest") + marker.len();
        let end = html[start..].find(";\n").expect("manifest end") + start;
        serde_json::from_str(&html[start..end]).expect("manifest json")
    }

    #[test]
    fn relative_paths_reject_traversal_and_the_viewer_name() {
        assert_eq!(normalize_relative("a/b.txt").as_deref(), Some("a/b.txt"));
        for value in [
            "",
            "index.html",
            "../a",
            "a/../b",
            "/a",
            "a\\b",
            ".hidden",
            "a/.secret",
        ] {
            assert!(normalize_relative(value).is_none(), "{value}");
        }
    }

    #[test]
    fn status_follows_revocation_and_token_expiry() {
        assert_eq!(status_of(true, Some("ab"), Some(10), 1), "revoked");
        assert_eq!(status_of(false, None, None, 1), "pending");
        assert_eq!(
            status_of(false, Some(&"ab".repeat(32)), Some(5), 10),
            "expired"
        );
        assert_eq!(
            status_of(false, Some(&"ab".repeat(32)), Some(20), 10),
            "active"
        );
    }

    #[cfg(unix)]
    #[test]
    fn open_pack_file_serves_hardlinked_regular_file() {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let publish = dir.path().join("publish");
        let pack = dir.path().join("pack");
        fs::create_dir(&publish).unwrap();
        fs::create_dir(&pack).unwrap();
        let source = publish.join("clip.mp4");
        fs::write(&source, b"video-bytes").unwrap();
        let linked = pack.join("clip.mp4");
        fs::hard_link(&source, &linked).unwrap();
        assert!(
            fs::metadata(&linked).unwrap().nlink() >= 2,
            "fixture must be a hard link"
        );

        let (mut file, size, mime, name) =
            open_pack_file(&pack, "clip.mp4", &PackFileGuard::default())
                .expect("hardlinked regular file");
        let mut body = Vec::new();
        file.read_to_end(&mut body).unwrap();
        assert_eq!(body, b"video-bytes");
        assert_eq!(size, body.len() as u64);
        assert_eq!(mime, "video/mp4");
        assert_eq!(name, "clip.mp4");
    }

    #[test]
    fn open_pack_file_serves_single_link_at_and_under_the_limit() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("note.txt"), b"ok").unwrap();
        let (mut file, size, mime, name) =
            open_pack_file(dir.path(), "note.txt", &PackFileGuard::default())
                .expect("nlink 1 under limit");
        let mut body = String::new();
        std::io::Read::read_to_string(&mut file, &mut body).unwrap();
        assert_eq!(body, "ok");
        assert_eq!(size, 2);
        assert_eq!(mime, "text/plain; charset=utf-8");
        assert_eq!(name, "note.txt");

        let at_limit = dir.path().join("at-limit.bin");
        fs::File::create(&at_limit)
            .unwrap()
            .set_len(FILE_LIMIT)
            .unwrap();
        let (_file, size, _, name) =
            open_pack_file(dir.path(), "at-limit.bin", &PackFileGuard::default())
                .expect("exactly 512 MiB");
        assert_eq!(name, "at-limit.bin");
        assert_eq!(size, FILE_LIMIT);
    }

    #[test]
    fn open_pack_file_oversize_is_invalid_413_not_not_found() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("big.mp4");
        fs::File::create(&path)
            .unwrap()
            .set_len(FILE_LIMIT + 1)
            .unwrap();

        let error =
            open_pack_file(dir.path(), "big.mp4", &PackFileGuard::default()).expect_err("oversize");
        assert!(
            !matches!(error, ReviewFailure::NotFound),
            "oversize must not look like a missing link"
        );
        let ReviewFailure::Invalid(message) = &error else {
            panic!("expected Invalid, got {error:?}");
        };
        assert_eq!(message, &preview_limit_message());
        assert!(message.contains("512 MiB"));

        let (status, message) = file_open_failure(error);
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let page = error_document(&message);
        assert!(page.contains("文件超过 512 MiB，无法预览"));
        assert!(!page.contains("链接无效或已失效"));
    }

    #[test]
    fn other_file_open_invalid_is_400_with_visible_message() {
        let (status, message) =
            file_open_failure(ReviewFailure::Invalid("无法读取文件信息 <详情>".into()));
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let page = error_document(&message);
        assert!(page.contains("无法读取文件信息 &lt;详情&gt;"));
        assert!(!page.contains("<详情>"));
        assert!(!page.contains("链接无效或已失效"));

        let (status, message) = file_open_failure(ReviewFailure::NotFound);
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(error_document(&message).contains("链接无效或已失效"));
    }

    #[cfg(unix)]
    #[test]
    fn open_pack_file_still_rejects_symlink_and_directory() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("clip.mp4"), b"video").unwrap();
        std::os::unix::fs::symlink("clip.mp4", dir.path().join("link.mp4")).unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();

        assert!(matches!(
            open_pack_file(dir.path(), "link.mp4", &PackFileGuard::default()),
            Err(ReviewFailure::NotFound)
        ));
        assert!(matches!(
            open_pack_file(dir.path(), "nested", &PackFileGuard::default()),
            Err(ReviewFailure::NotFound)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn open_pack_file_denies_hardlinked_protected_inode() {
        use std::os::unix::fs::MetadataExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let data = dir.path().join("data");
        let pack = dir.path().join("pack");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&pack).unwrap();
        let token = data.join("token");
        fs::write(&token, b"admin-token-value").unwrap();
        let linked = pack.join("hard-token.txt");
        fs::hard_link(&token, &linked).unwrap();
        assert!(fs::metadata(&linked).unwrap().nlink() >= 2);

        let guard = PackFileGuard::collect(std::slice::from_ref(&token), Some(&data));
        assert!(matches!(
            open_pack_file(&pack, "hard-token.txt", &guard),
            Err(ReviewFailure::NotFound)
        ));

        let media = pack.join("clip.mp4");
        fs::write(&media, b"video-bytes").unwrap();
        let ancestor = dir.path().to_path_buf();
        let guard = PackFileGuard::collect(&[token, ancestor], Some(&data));
        open_pack_file(&pack, "clip.mp4", &guard)
            .expect("ordinary pack file under a protected ancestor");
    }

    #[test]
    fn configured_public_base_never_falls_back_to_an_author_host() {
        assert_eq!(configured_public_base(None, None), None);
        assert_eq!(
            configured_public_base(Some("https://share.example.com"), None).as_deref(),
            Some("https://share.example.com")
        );
        assert_eq!(
            configured_public_base(None, Some("http://127.0.0.1:9876")).as_deref(),
            Some("http://127.0.0.1:9876")
        );
        let config = ReviewConfig::new(
            PathBuf::from("review.sqlite"),
            vec![PathBuf::from("/tmp")],
            Vec::new(),
            None,
        )
        .expect("config");
        assert!(config.public_base().is_none());
        let service = ReviewService::unconfigured("offline");
        assert_eq!(service.link_base(None), "/");
    }
}
