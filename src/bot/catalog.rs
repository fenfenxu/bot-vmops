//! On-demand, read-only Grok agent cards.
//!
//! Discovery still registers agents once at startup. These fields are read
//! when the list or detail endpoint asks, with a short cache, so a profile or
//! settings change does not require a restart. The reader never follows a
//! symlink out of the granted agent root, and account-level files are limited
//! to an explicit whitelist next to that root.

use crate::model::unix_ms;
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROFILE_LIMIT: usize = 16 * 1024;
const SETTINGS_LIMIT: usize = 32 * 1024;
const ACCOUNT_SETTINGS_LIMIT: usize = 256 * 1024;
const AUTOMATION_LIMIT: usize = 64 * 1024;
const AVATAR_LIMIT: usize = 512 * 1024;
const DESCRIPTION_CHARS: usize = 160;
const MAX_ROUTINES: usize = 32;
const MAX_DISK_FILES: usize = 4_000;
const MAX_DISK_DEPTH: usize = 6;
const MAX_STORE_FILES: usize = 2_000;
const META_TTL: Duration = Duration::from_secs(15);
const DISK_TTL: Duration = Duration::from_secs(60);
const DISK_MIN_GAP: Duration = Duration::from_secs(30);

const ACCOUNT_WHITELIST: &[&str] = &["settings.json", "search-index.db"];
const DENIED_ACCOUNT_NAMES: &[&str] = &[
    "box-secrets.json",
    "host-secrets.json",
    "gateway.json",
    "teach-queue-key.json",
    "chrome-cookie-seed.json",
    "chrome-cookie-signouts.json",
    "source-map.json",
];

pub const ROUTINE_COMPLETENESS: &str = "disk_may_be_incomplete";
pub const ROUTINE_NOTICE: &str = "本地磁盘上的例程可能不完整，多数 App Routines 可能只在云端。Local routines on disk may be incomplete; most App Routines may exist only in the cloud.";

/// Files the catalog is willing to open beside the agents directory.
pub fn account_whitelist_allows(name: &str) -> bool {
    single_component(name)
        && ACCOUNT_WHITELIST.contains(&name)
        && !DENIED_ACCOUNT_NAMES.contains(&name)
}

#[derive(Clone, Debug, Serialize)]
pub struct BotCard {
    pub identity: IdentityCard,
    pub activity: ActivityCard,
    pub disk: DiskCard,
    pub routines: RoutineCard,
}

#[derive(Clone, Debug, Serialize)]
pub struct IdentityCard {
    pub name: Option<String>,
    pub description: Option<String>,
    pub description_truncated: bool,
    pub has_avatar: bool,
    pub group: Option<String>,
    pub group_unavailable: bool,
    pub pinned: Option<bool>,
    pub hidden_from_sidebar: Option<bool>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ActivityCard {
    pub unavailable_reason: Option<String>,
    pub last_message_unix_ms: Option<u64>,
    pub user_messages: Option<u64>,
    pub assistant_messages: Option<u64>,
    pub total_messages: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DiskCard {
    pub unavailable_reason: Option<String>,
    pub total_bytes: Option<u64>,
    pub attachments_bytes: Option<u64>,
    pub assets_bytes: Option<u64>,
    pub blobs_bytes: Option<u64>,
    pub cursor_store_bytes: Option<u64>,
    pub truncated: bool,
    pub sampled_at_unix_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoutineCard {
    pub completeness: &'static str,
    pub notice: &'static str,
    pub unavailable_reason: Option<String>,
    pub routines: Vec<RoutineRecord>,
    pub routines_truncated: bool,
    pub completion_inbox_count: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RoutineRecord {
    pub name: String,
    pub cron: Option<String>,
    pub enabled: Option<bool>,
    pub last_run_at: Option<String>,
    pub recent_run_status: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AvatarImage {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub enum CatalogError {
    NotFound,
}

pub struct GrokCatalog {
    agent_root: PathBuf,
    account_settings: Option<PathBuf>,
    search_index: Option<PathBuf>,
    cursor_stores: Option<PathBuf>,
    meta: std::sync::Mutex<MetaCache>,
    disk: std::sync::Mutex<DiskCache>,
}

struct MetaCache {
    loaded_at: Option<Instant>,
    account: AccountIndex,
    activity_reason: Option<String>,
    activity: HashMap<String, ActivityNumbers>,
    cards: HashMap<String, (Instant, BotCard)>,
}

struct DiskCache {
    last_sweep: Option<Instant>,
    entries: HashMap<String, (Instant, DiskCard)>,
}

#[derive(Clone, Debug, Default)]
struct AccountIndex {
    available: bool,
    groups: HashMap<String, String>,
    pinned: HashSet<String>,
}

#[derive(Clone, Copy, Debug)]
struct ActivityNumbers {
    last_message_unix_ms: Option<u64>,
    user_messages: u64,
    assistant_messages: u64,
    total_messages: u64,
}

impl GrokCatalog {
    /// Open a catalog for an absolute agents directory. Account files are
    /// granted only when they are regular, non-symlink children of that
    /// directory's parent and their names are on the whitelist.
    pub fn open(agent_root: &Path, cursor_stores: Option<PathBuf>) -> Result<Self, String> {
        if !agent_root.is_absolute() {
            return Err("grok agent root must be absolute".into());
        }
        let agent_root = agent_root
            .canonicalize()
            .map_err(|error| format!("cannot resolve agent root: {error}"))?;
        if !agent_root.is_dir() {
            return Err("grok agent root is not a directory".into());
        }
        let account_dir = agent_root
            .parent()
            .ok_or_else(|| "grok agent root has no parent".to_owned())?;
        let account_settings = grant_file(account_dir, "settings.json");
        let search_index = grant_file(account_dir, "search-index.db");
        let cursor_stores = cursor_stores.and_then(|path| {
            let canon = path.canonicalize().ok()?;
            canon.is_dir().then_some(canon)
        });
        Ok(Self {
            agent_root,
            account_settings,
            search_index,
            cursor_stores,
            meta: std::sync::Mutex::new(MetaCache {
                loaded_at: None,
                account: AccountIndex::default(),
                activity_reason: Some("search_index_unavailable".into()),
                activity: HashMap::new(),
                cards: HashMap::new(),
            }),
            disk: std::sync::Mutex::new(DiskCache {
                last_sweep: None,
                entries: HashMap::new(),
            }),
        })
    }

    /// Whitelist files that passed the regular-file check. Secret names are
    /// never included, even when they sit in the same directory.
    pub fn granted_files(&self) -> Vec<PathBuf> {
        [self.account_settings.clone(), self.search_index.clone()]
            .into_iter()
            .flatten()
            .collect()
    }

    pub fn cards(&self, ids: &[crate::bot::BotId]) -> Vec<BotCard> {
        let mut slots: Vec<Option<BotCard>> = Vec::with_capacity(ids.len());
        let mut missing = Vec::new();
        {
            let guard = lock(&self.meta);
            for id in ids {
                match guard.cards.get(id.as_str()) {
                    Some((at, card)) if at.elapsed() < META_TTL => slots.push(Some(card.clone())),
                    _ => {
                        missing.push(id.clone());
                        slots.push(None);
                    }
                }
            }
        }
        if !missing.is_empty() {
            let loaded = self.load_cards(&missing);
            let mut guard = lock(&self.meta);
            let now = Instant::now();
            for (id, card) in &loaded {
                guard
                    .cards
                    .insert(id.as_str().to_owned(), (now, card.clone()));
            }
            if guard.cards.len() > 256 {
                guard.cards.clear();
                for (id, card) in &loaded {
                    guard
                        .cards
                        .insert(id.as_str().to_owned(), (now, card.clone()));
                }
            }
            let mut loaded = loaded.into_iter();
            for slot in &mut slots {
                if slot.is_none()
                    && let Some((_, card)) = loaded.next()
                {
                    *slot = Some(card);
                }
            }
        }
        let mut cards = slots
            .into_iter()
            .map(|card| card.unwrap_or_else(|| blank_card("not_a_grok_agent")))
            .collect::<Vec<_>>();
        let disks = self.disks_for(ids);
        for (card, disk) in cards.iter_mut().zip(disks) {
            card.disk = disk;
        }
        cards
    }

    pub fn avatar(&self, id: &crate::bot::BotId) -> Result<AvatarImage, CatalogError> {
        let uuid = agent_uuid(id).ok_or(CatalogError::NotFound)?;
        let root = Dir::open_ambient_dir(&self.agent_root, ambient_authority())
            .map_err(|_| CatalogError::NotFound)?;
        let agent = root
            .open_dir_nofollow(uuid)
            .map_err(|_| CatalogError::NotFound)?;
        for (name, forced) in [("avatar.png", "image/png"), ("avatar.jpg", "image/jpeg")] {
            let Ok(bytes) = read_limited(&agent, name, AVATAR_LIMIT) else {
                continue;
            };
            if image_kind(&bytes) == Some(forced) {
                return Ok(AvatarImage {
                    content_type: forced,
                    bytes,
                });
            }
        }
        Err(CatalogError::NotFound)
    }

    fn load_cards(&self, ids: &[crate::bot::BotId]) -> Vec<(crate::bot::BotId, BotCard)> {
        let account = self.load_account();
        let (activity_reason, activity) = self.load_activity();
        let root = Dir::open_ambient_dir(&self.agent_root, ambient_authority()).ok();
        let mut loaded = Vec::with_capacity(ids.len());
        for id in ids {
            let card = match (agent_uuid(id), root.as_ref()) {
                (Some(uuid), Some(root)) => {
                    self.card_for_agent(uuid, root, &account, activity_reason.as_deref(), &activity)
                }
                (Some(_), None) => blank_card("agent_directory_missing"),
                (None, _) => blank_card("not_a_grok_agent"),
            };
            loaded.push((id.clone(), card));
        }
        let mut guard = lock(&self.meta);
        guard.account = account;
        guard.activity_reason = activity_reason;
        guard.activity = activity;
        guard.loaded_at = Some(Instant::now());
        loaded
    }

    fn card_for_agent(
        &self,
        uuid: &str,
        root: &Dir,
        account: &AccountIndex,
        activity_reason: Option<&str>,
        activity: &HashMap<String, ActivityNumbers>,
    ) -> BotCard {
        let Ok(agent) = root.open_dir_nofollow(uuid) else {
            let mut card = blank_card("agent_directory_missing");
            apply_account(&mut card.identity, uuid, account);
            card.activity = activity_card(uuid, activity_reason, activity);
            return card;
        };
        let mut identity = identity_from_dir(&agent);
        apply_account(&mut identity, uuid, account);
        identity.hidden_from_sidebar = hidden_flag(&agent);
        identity.has_avatar = avatar_present(&agent);
        BotCard {
            identity,
            activity: activity_card(uuid, activity_reason, activity),
            disk: disk_unavailable("disk_pending"),
            routines: routines_from_dir(&agent),
        }
    }

    fn load_account(&self) -> AccountIndex {
        let Some(path) = &self.account_settings else {
            return AccountIndex::default();
        };
        let Ok(bytes) = read_path_limited(path, ACCOUNT_SETTINGS_LIMIT) else {
            return AccountIndex::default();
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            return AccountIndex::default();
        };
        let mut index = AccountIndex {
            available: true,
            ..AccountIndex::default()
        };
        let mut nodes = 0usize;
        ingest_settings(&value, 0, &mut index, &mut nodes);
        index
    }

    fn load_activity(&self) -> (Option<String>, HashMap<String, ActivityNumbers>) {
        let Some(path) = &self.search_index else {
            return (Some("search_index_unavailable".into()), HashMap::new());
        };
        match query_activity(path) {
            Ok(map) => (None, map),
            Err(_) => (Some("search_index_unavailable".into()), HashMap::new()),
        }
    }

    fn disks_for(&self, ids: &[crate::bot::BotId]) -> Vec<DiskCard> {
        let mut guard = lock(&self.disk);
        let now = Instant::now();
        let sweep_blocked = guard
            .last_sweep
            .is_some_and(|at| at.elapsed() < DISK_MIN_GAP);
        let mut pending: Vec<String> = Vec::new();
        for id in ids {
            let Some(uuid) = agent_uuid(id) else {
                continue;
            };
            let fresh = guard
                .entries
                .get(uuid)
                .is_some_and(|(at, _)| at.elapsed() < DISK_TTL);
            if !fresh && !sweep_blocked {
                pending.push(uuid.to_owned());
            }
        }
        if !pending.is_empty() {
            guard.last_sweep = Some(now);
            drop(guard);
            let mut scanned = Vec::with_capacity(pending.len());
            let root = Dir::open_ambient_dir(&self.agent_root, ambient_authority()).ok();
            for uuid in &pending {
                let card = match root.as_ref() {
                    Some(root) => disk_for_agent(root, uuid, self.cursor_stores.as_deref()),
                    None => disk_unavailable("agent_directory_missing"),
                };
                scanned.push((uuid.clone(), card));
            }
            guard = lock(&self.disk);
            let stamped = Instant::now();
            for (uuid, card) in scanned {
                guard.entries.insert(uuid, (stamped, card));
            }
        }
        ids.iter()
            .map(|id| {
                let Some(uuid) = agent_uuid(id) else {
                    return disk_unavailable("not_a_grok_agent");
                };
                guard
                    .entries
                    .get(uuid)
                    .filter(|(at, _)| at.elapsed() < DISK_TTL || sweep_blocked)
                    .map(|(_, card)| card.clone())
                    .unwrap_or_else(|| disk_unavailable("disk_rate_limited"))
            })
            .collect()
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn blank_card(reason: &str) -> BotCard {
    BotCard {
        identity: IdentityCard {
            name: None,
            description: None,
            description_truncated: false,
            has_avatar: false,
            group: None,
            group_unavailable: true,
            pinned: None,
            hidden_from_sidebar: None,
        },
        activity: ActivityCard {
            unavailable_reason: Some(reason.into()),
            last_message_unix_ms: None,
            user_messages: None,
            assistant_messages: None,
            total_messages: None,
        },
        disk: disk_unavailable(reason),
        routines: RoutineCard {
            completeness: ROUTINE_COMPLETENESS,
            notice: ROUTINE_NOTICE,
            unavailable_reason: Some(reason.into()),
            routines: Vec::new(),
            routines_truncated: false,
            completion_inbox_count: None,
        },
    }
}

fn disk_unavailable(reason: &str) -> DiskCard {
    DiskCard {
        unavailable_reason: Some(reason.into()),
        total_bytes: None,
        attachments_bytes: None,
        assets_bytes: None,
        blobs_bytes: None,
        cursor_store_bytes: None,
        truncated: false,
        sampled_at_unix_ms: None,
    }
}

fn apply_account(identity: &mut IdentityCard, uuid: &str, account: &AccountIndex) {
    if !account.available {
        identity.group = None;
        identity.group_unavailable = true;
        identity.pinned = None;
        return;
    }
    identity.group_unavailable = false;
    identity.group = account.groups.get(uuid).cloned();
    identity.pinned = Some(account.pinned.contains(uuid));
}

fn activity_card(
    uuid: &str,
    reason: Option<&str>,
    activity: &HashMap<String, ActivityNumbers>,
) -> ActivityCard {
    if let Some(reason) = reason {
        return ActivityCard {
            unavailable_reason: Some(reason.to_owned()),
            last_message_unix_ms: None,
            user_messages: None,
            assistant_messages: None,
            total_messages: None,
        };
    }
    let numbers = activity
        .get(uuid)
        .or_else(|| activity.get(&format!("grok-agent-{uuid}")));
    match numbers {
        Some(numbers) => ActivityCard {
            unavailable_reason: None,
            last_message_unix_ms: numbers.last_message_unix_ms,
            user_messages: Some(numbers.user_messages),
            assistant_messages: Some(numbers.assistant_messages),
            total_messages: Some(numbers.total_messages),
        },
        None => ActivityCard {
            unavailable_reason: None,
            last_message_unix_ms: None,
            user_messages: Some(0),
            assistant_messages: Some(0),
            total_messages: Some(0),
        },
    }
}

fn identity_from_dir(agent: &Dir) -> IdentityCard {
    let mut identity = IdentityCard {
        name: None,
        description: None,
        description_truncated: false,
        has_avatar: false,
        group: None,
        group_unavailable: true,
        pinned: None,
        hidden_from_sidebar: None,
    };
    let Ok(bytes) = read_limited(agent, "profile.json", PROFILE_LIMIT) else {
        return identity;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return identity;
    };
    identity.name = value
        .get("name")
        .and_then(Value::as_str)
        .and_then(clean_name);
    if let Some(description) = value.get("description").and_then(Value::as_str) {
        let (text, truncated) = truncate_description(description);
        if !text.is_empty() {
            identity.description = Some(text);
            identity.description_truncated = truncated;
        }
    }
    identity
}

fn hidden_flag(agent: &Dir) -> Option<bool> {
    let bytes = read_limited(agent, "settings.json", SETTINGS_LIMIT).ok()?;
    let value = serde_json::from_slice::<Value>(&bytes).ok()?;
    match value.get("hiddenFromSidebar") {
        Some(Value::Bool(hidden)) => Some(*hidden),
        Some(_) => None,
        None => Some(false),
    }
}

fn avatar_present(agent: &Dir) -> bool {
    for (name, kind) in [("avatar.png", "image/png"), ("avatar.jpg", "image/jpeg")] {
        if let Ok(bytes) = read_limited(agent, name, AVATAR_LIMIT)
            && image_kind(&bytes) == Some(kind)
        {
            return true;
        }
    }
    false
}

fn routines_from_dir(agent: &Dir) -> RoutineCard {
    let mut card = RoutineCard {
        completeness: ROUTINE_COMPLETENESS,
        notice: ROUTINE_NOTICE,
        unavailable_reason: None,
        routines: Vec::new(),
        routines_truncated: false,
        completion_inbox_count: inbox_count(agent),
    };
    let Ok(automations) = agent.open_dir_nofollow("automations") else {
        return card;
    };
    let Ok(entries) = automations.entries() else {
        card.unavailable_reason = Some("automations_unreadable".into());
        return card;
    };
    let mut names = Vec::new();
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !single_component(&name) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.is_symlink() || !metadata.is_dir() {
            continue;
        }
        names.push(name);
    }
    names.sort();
    if names.len() > MAX_ROUTINES {
        card.routines_truncated = true;
        names.truncate(MAX_ROUTINES);
    }
    for name in names {
        let Ok(dir) = automations.open_dir_nofollow(&name) else {
            continue;
        };
        if let Some(record) = routine_record(&dir, &name) {
            card.routines.push(record);
        }
    }
    card
}

fn routine_record(dir: &Dir, fallback: &str) -> Option<RoutineRecord> {
    let bytes = read_limited(dir, "automation.json", AUTOMATION_LIMIT).ok()?;
    let value = serde_json::from_slice::<Value>(&bytes).ok()?;
    let name = value
        .get("name")
        .and_then(Value::as_str)
        .and_then(|text| clean_token(text, 128))
        .or_else(|| clean_token(fallback, 64))?;
    let cron = value
        .get("cron")
        .or_else(|| value.get("schedule"))
        .and_then(Value::as_str)
        .and_then(|text| clean_token(text, 80));
    let enabled = value.get("enabled").and_then(parse_bool);
    let last_run_at = value
        .get("lastRunAt")
        .or_else(|| value.get("last_run_at"))
        .and_then(short_scalar);
    let recent_run_status = read_limited(dir, "runs.json", AUTOMATION_LIMIT)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| recent_status(&value));
    Some(RoutineRecord {
        name,
        cron,
        enabled,
        last_run_at,
        recent_run_status,
    })
}

fn recent_status(value: &Value) -> Option<String> {
    let item = match value {
        Value::Array(items) => items.last(),
        Value::Object(map) => map
            .get("runs")
            .and_then(Value::as_array)
            .and_then(|items| items.last())
            .or(Some(value)),
        _ => None,
    }?;
    ["status", "state", "outcome"]
        .iter()
        .find_map(|key| item.get(*key).and_then(Value::as_str))
        .and_then(clean_status)
}

fn inbox_count(agent: &Dir) -> Option<u64> {
    let _file = read_limited(agent, "store.db", 0).ok()?;
    // `read_limited` with 0 still rejects non-files and symlinks, then we
    // reopen by the verified relative name only after that check. The bytes
    // themselves are not parsed.
    let path = agent_store_path(agent)?;
    let conn = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.pragma_update(None, "query_only", 1_i32).ok()?;
    conn.busy_timeout(Duration::from_millis(200)).ok()?;
    let present: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'automation_completion_inbox'",
            [],
            |row| row.get(0),
        )
        .ok();
    if present != Some(1) {
        return None;
    }
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM automation_completion_inbox",
            [],
            |row| row.get(0),
        )
        .ok()?;
    u64::try_from(count).ok()
}

fn agent_store_path(agent: &Dir) -> Option<PathBuf> {
    // cap_std directories do not expose their path. Callers open store.db
    // only after `read_limited` has rejected a symlink. The sqlite path is
    // recovered from the directory file descriptor via /proc/self/fd when
    // available, so a swapped path cannot point somewhere else.
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let fd_path = format!("/proc/self/fd/{}", agent.as_raw_fd());
        let dir = fs::read_link(fd_path).ok()?;
        let path = dir.join("store.db");
        let meta = fs::symlink_metadata(&path).ok()?;
        if !meta.is_file() {
            return None;
        }
        let parent = path.canonicalize().ok()?.parent()?.to_path_buf();
        let dir_canon = dir.canonicalize().ok()?;
        (parent == dir_canon).then_some(path)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = agent;
        None
    }
}

fn disk_for_agent(root: &Dir, uuid: &str, cursor_stores: Option<&Path>) -> DiskCard {
    let Ok(agent) = root.open_dir_nofollow(uuid) else {
        return disk_unavailable("agent_directory_missing");
    };
    let mut usage = DiskUsage::default();
    walk_dir(&agent, 0, None, &mut usage);
    let cursor_store_bytes = cursor_stores.and_then(|root| cursor_store_usage(root, uuid));
    DiskCard {
        unavailable_reason: None,
        total_bytes: Some(usage.total),
        attachments_bytes: Some(usage.attachments),
        assets_bytes: Some(usage.assets),
        blobs_bytes: Some(usage.blobs),
        cursor_store_bytes,
        truncated: usage.truncated,
        sampled_at_unix_ms: Some(unix_ms()),
    }
}

#[derive(Default)]
struct DiskUsage {
    total: u64,
    attachments: u64,
    assets: u64,
    blobs: u64,
    files: usize,
    truncated: bool,
}

fn walk_dir(dir: &Dir, depth: usize, bucket: Option<Bucket>, usage: &mut DiskUsage) {
    if usage.files >= MAX_DISK_FILES {
        usage.truncated = true;
        return;
    }
    let Ok(entries) = dir.entries() else {
        usage.truncated = true;
        return;
    };
    for entry in entries.flatten() {
        if usage.files >= MAX_DISK_FILES {
            usage.truncated = true;
            return;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !single_component(&name) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            usage.truncated = true;
            continue;
        };
        if metadata.is_symlink() {
            continue;
        }
        if metadata.is_file() {
            usage.files += 1;
            let len = metadata.len();
            usage.total = usage.total.saturating_add(len);
            add_bucket(usage, bucket.unwrap_or_else(|| classify_file(&name)), len);
        } else if metadata.is_dir() {
            usage.files += 1;
            if depth + 1 >= MAX_DISK_DEPTH {
                usage.truncated = true;
                continue;
            }
            let next = bucket.or_else(|| classify_dir(&name));
            if let Ok(child) = dir.open_dir_nofollow(&name) {
                walk_dir(&child, depth + 1, next, usage);
            } else {
                usage.truncated = true;
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Bucket {
    Attachments,
    Assets,
    Blobs,
    Other,
}

fn classify_dir(name: &str) -> Option<Bucket> {
    match name {
        "attachments" => Some(Bucket::Attachments),
        "assets" => Some(Bucket::Assets),
        "blobs" => Some(Bucket::Blobs),
        _ => None,
    }
}

fn classify_file(name: &str) -> Bucket {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".db") && lower.contains("blob") {
        Bucket::Blobs
    } else {
        Bucket::Other
    }
}

fn add_bucket(usage: &mut DiskUsage, bucket: Bucket, len: u64) {
    match bucket {
        Bucket::Attachments => usage.attachments = usage.attachments.saturating_add(len),
        Bucket::Assets => usage.assets = usage.assets.saturating_add(len),
        Bucket::Blobs => usage.blobs = usage.blobs.saturating_add(len),
        Bucket::Other => {}
    }
}

fn cursor_store_usage(root: &Path, uuid: &str) -> Option<u64> {
    if !is_uuid(uuid) {
        return None;
    }
    let candidates = [
        root.join("user").join("grok-bot").join("agents").join(uuid),
        root.join(format!("store-{uuid}")),
    ];
    let mut total = 0u64;
    let mut any = false;
    for candidate in candidates {
        let Ok(metadata) = fs::symlink_metadata(&candidate) else {
            continue;
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            continue;
        }
        let Ok(canon) = candidate.canonicalize() else {
            continue;
        };
        if !canon.starts_with(root) {
            continue;
        }
        any = true;
        let mut usage = DiskUsage {
            files: MAX_DISK_FILES.saturating_sub(MAX_STORE_FILES),
            ..DiskUsage::default()
        };
        if let Ok(dir) = Dir::open_ambient_dir(&canon, ambient_authority()) {
            walk_dir(&dir, MAX_DISK_DEPTH.saturating_sub(4), None, &mut usage);
            total = total.saturating_add(usage.total);
        }
    }
    any.then_some(total)
}

fn query_activity(path: &Path) -> Result<HashMap<String, ActivityNumbers>, ()> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|_| ())?;
    conn.pragma_update(None, "query_only", 1_i32)
        .map_err(|_| ())?;
    conn.busy_timeout(Duration::from_millis(200))
        .map_err(|_| ())?;
    let columns = message_columns(&conn).map_err(|_| ())?;
    let agent_col = ["agent_id", "agentId", "bot_id"]
        .into_iter()
        .find(|name| columns.contains(*name))
        .ok_or(())?;
    let role_col = ["role", "author", "sender"]
        .into_iter()
        .find(|name| columns.contains(*name))
        .ok_or(())?;
    if !columns.contains("timestamp_ms") {
        return Err(());
    }
    let sql = activity_sql(agent_col, role_col).ok_or(())?;
    let mut statement = conn.prepare(&sql).map_err(|_| ())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .map_err(|_| ())?;
    let mut map = HashMap::new();
    for row in rows {
        let (agent, last, user, assistant, total) = row.map_err(|_| ())?;
        if map.len() >= 1024 {
            break;
        }
        let Ok(total) = u64::try_from(total) else {
            continue;
        };
        map.insert(
            agent,
            ActivityNumbers {
                last_message_unix_ms: last.and_then(|value| u64::try_from(value).ok()),
                user_messages: user
                    .and_then(|value| u64::try_from(value).ok())
                    .unwrap_or(0),
                assistant_messages: assistant
                    .and_then(|value| u64::try_from(value).ok())
                    .unwrap_or(0),
                total_messages: total,
            },
        );
    }
    Ok(map)
}

fn message_columns(conn: &Connection) -> Result<HashSet<String>, rusqlite::Error> {
    let mut statement = conn.prepare("PRAGMA table_info(messages)")?;
    let names = statement.query_map([], |row| row.get::<_, String>(1))?;
    let mut columns = HashSet::new();
    for name in names {
        columns.insert(name?);
    }
    Ok(columns)
}

fn activity_sql(agent_col: &str, role_col: &str) -> Option<String> {
    const AGENTS: &[&str] = &["agent_id", "agentId", "bot_id"];
    const ROLES: &[&str] = &["role", "author", "sender"];
    if !AGENTS.contains(&agent_col) || !ROLES.contains(&role_col) {
        return None;
    }
    if agent_col.eq_ignore_ascii_case("body") || role_col.eq_ignore_ascii_case("body") {
        return None;
    }
    // The selected expressions are counts and a timestamp only. The body
    // column is intentionally absent from this statement.
    Some(format!(
        "SELECT {agent_col}, MAX(timestamp_ms), \
         SUM(CASE WHEN lower(CAST({role_col} AS TEXT)) = 'user' THEN 1 ELSE 0 END), \
         SUM(CASE WHEN lower(CAST({role_col} AS TEXT)) = 'assistant' THEN 1 ELSE 0 END), \
         COUNT(*) FROM messages GROUP BY {agent_col}"
    ))
}

fn ingest_settings(value: &Value, depth: usize, index: &mut AccountIndex, nodes: &mut usize) {
    if depth > 6 || *nodes > 400 {
        return;
    }
    *nodes += 1;
    let Value::Object(map) = value else {
        if let Value::Array(items) = value {
            for item in items.iter().take(64) {
                ingest_settings(item, depth + 1, index, nodes);
            }
        }
        return;
    };
    for (key, child) in map {
        if is_pin_key(key) {
            collect_uuids(child, &mut index.pinned);
        }
        if is_group_key(key) {
            ingest_groups(child, index);
        }
        ingest_settings(child, depth + 1, index, nodes);
    }
}

fn is_pin_key(key: &str) -> bool {
    matches!(
        key,
        "pinned"
            | "pins"
            | "pinnedAgents"
            | "pinnedAgentIds"
            | "pinnedIds"
            | "pinned_agents"
            | "pinned_ids"
    )
}

fn is_group_key(key: &str) -> bool {
    matches!(
        key,
        "groups" | "sidebarGroups" | "agentGroups" | "sidebar_groups"
    )
}

fn ingest_groups(value: &Value, index: &mut AccountIndex) {
    match value {
        Value::Array(items) => {
            for item in items.iter().take(32) {
                let Some(name) = group_name(item) else {
                    continue;
                };
                if is_unassigned(&name) || index.groups.len() >= 32 {
                    continue;
                }
                for uuid in member_uuids(item) {
                    index.groups.entry(uuid).or_insert_with(|| name.clone());
                }
            }
        }
        Value::Object(map) => {
            for (name, child) in map.iter().take(32) {
                let Some(name) = clean_token(name, 64) else {
                    continue;
                };
                if is_unassigned(&name) {
                    continue;
                }
                let mut members = Vec::new();
                collect_uuid_list(child, &mut members);
                for uuid in members {
                    if index.groups.len() >= 128 {
                        break;
                    }
                    index.groups.entry(uuid).or_insert_with(|| name.clone());
                }
            }
        }
        _ => {}
    }
}

fn group_name(value: &Value) -> Option<String> {
    ["name", "label", "title"]
        .iter()
        .find_map(|key| value.get(*key).and_then(Value::as_str))
        .and_then(|text| clean_token(text, 64))
}

fn member_uuids(value: &Value) -> Vec<String> {
    let mut members = Vec::new();
    for key in ["agentIds", "members", "agents", "ids", "botIds"] {
        if let Some(child) = value.get(key) {
            collect_uuid_list(child, &mut members);
        }
    }
    members
}

fn collect_uuids(value: &Value, pinned: &mut HashSet<String>) {
    let mut list = Vec::new();
    collect_uuid_list(value, &mut list);
    for uuid in list {
        if pinned.len() >= 128 {
            break;
        }
        pinned.insert(uuid);
    }
}

fn collect_uuid_list(value: &Value, out: &mut Vec<String>) {
    let Value::Array(items) = value else {
        return;
    };
    for item in items.iter().take(128) {
        let Some(text) = item.as_str() else {
            continue;
        };
        if is_uuid(text) {
            out.push(text.to_ascii_lowercase());
        }
    }
}

fn is_unassigned(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "unassigned" | "ungrouped" | "none" | "未分组"
    )
}

fn grant_file(account: &Path, name: &str) -> Option<PathBuf> {
    if !account_whitelist_allows(name) {
        return None;
    }
    let path = account.join(name);
    let metadata = fs::symlink_metadata(&path).ok()?;
    metadata.is_file().then_some(path)
}

fn read_path_limited(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut options = fs::OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    let file = options.open(path)?;
    read_std_file(file, limit)
}

fn read_limited(dir: &Dir, name: &str, limit: usize) -> io::Result<Vec<u8>> {
    if !single_component(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path component rejected",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let file = dir.open_with(name, &options)?;
    read_cap_file(file, limit)
}

fn read_cap_file(file: cap_std::fs::File, limit: usize) -> io::Result<Vec<u8>> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("probe requires a regular file"));
    }
    if limit == 0 {
        return Ok(Vec::new());
    }
    if metadata.len() > limit as u64 {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    let mut bytes = Vec::new();
    file.take((limit as u64) + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    Ok(bytes)
}

fn read_std_file(file: fs::File, limit: usize) -> io::Result<Vec<u8>> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("probe requires a regular file"));
    }
    if metadata.len() > limit as u64 {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    let mut bytes = Vec::new();
    file.take((limit as u64) + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::other("probe byte limit exceeded"));
    }
    Ok(bytes)
}

fn image_kind(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        Some("image/jpeg")
    } else {
        None
    }
}

fn agent_uuid(id: &crate::bot::BotId) -> Option<&str> {
    let uuid = id.as_str().strip_prefix("grok-agent-")?;
    is_uuid(uuid).then_some(uuid)
}

fn is_uuid(name: &str) -> bool {
    name.len() == 36
        && name.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

fn single_component(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

fn clean_name(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn clean_token(text: &str, max: usize) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > max || trimmed.chars().any(char::is_control)
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn clean_status(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if (1..=32).contains(&trimmed.len())
        && trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn truncate_description(input: &str) -> (String, bool) {
    let mut cleaned = String::new();
    for ch in input.chars() {
        if ch.is_control() && ch != '\n' && ch != '\t' {
            cleaned.push(' ');
        } else {
            cleaned.push(ch);
        }
    }
    let trimmed = cleaned.trim();
    for (count, (index, _)) in trimmed.char_indices().enumerate() {
        if count == DESCRIPTION_CHARS {
            return (trimmed[..index].trim_end().to_owned(), true);
        }
    }
    (trimmed.to_owned(), false)
}

fn parse_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::String(text) if text == "true" => Some(true),
        Value::String(text) if text == "false" => Some(false),
        _ => None,
    }
}

fn short_scalar(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    clean_token(&text, 40)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::BotId;

    const UUID_A: &str = "11111111-1111-4111-8111-111111111111";
    const UUID_B: &str = "22222222-2222-4222-8222-222222222222";
    const BODY_SENTINEL: &str = "BODY_SENTINEL_MUST_NOT_LEAK";
    const PROMPT_SENTINEL: &str = "PROMPT_SENTINEL_MUST_NOT_LEAK";
    const SECRET_SENTINEL: &str = "MACHINE_SECRET_SENTINEL";

    fn bot_id(uuid: &str) -> BotId {
        BotId::new(format!("grok-agent-{uuid}")).unwrap()
    }

    fn write_fixture(root: &Path) {
        let account = root.join("agent-data");
        let agents = account.join("agents");
        fs::create_dir_all(agents.join(UUID_A).join("attachments")).unwrap();
        fs::create_dir_all(agents.join(UUID_A).join("assets")).unwrap();
        fs::create_dir_all(agents.join(UUID_A).join("automations").join("keep-alive")).unwrap();
        fs::create_dir_all(agents.join(UUID_B)).unwrap();
        fs::write(
            agents.join(UUID_A).join("attachments").join("note.bin"),
            vec![1u8; 40],
        )
        .unwrap();
        fs::write(
            agents.join(UUID_A).join("assets").join("clip.bin"),
            vec![2u8; 25],
        )
        .unwrap();
        fs::write(
            agents.join(UUID_A).join("conversation-blobs.db"),
            vec![3u8; 15],
        )
        .unwrap();
        let description = format!("{}{}", "简介".repeat(80), "TAIL_SHOULD_BE_CUT");
        fs::write(
            agents.join(UUID_A).join("profile.json"),
            serde_json::json!({
                "name": "Demo Bot",
                "description": description,
                "title": ""
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            agents.join(UUID_A).join("settings.json"),
            r#"{"notifyOnAgentUpdates":true}"#,
        )
        .unwrap();
        fs::write(
            agents.join(UUID_A).join("avatar.png"),
            b"\x89PNG\r\n\x1a\nnot-a-full-png",
        )
        .unwrap();
        fs::write(
            agents.join(UUID_B).join("profile.json"),
            r#"{"name":"已退役","description":"短介绍"}"#,
        )
        .unwrap();
        fs::write(
            agents.join(UUID_B).join("settings.json"),
            r#"{"hiddenFromSidebar":true}"#,
        )
        .unwrap();
        fs::write(
            agents
                .join(UUID_A)
                .join("automations")
                .join("keep-alive")
                .join("automation.json"),
            serde_json::json!({
                "name": "Daily check",
                "prompt": PROMPT_SENTINEL,
                "cron": "*/5 * * * *",
                "enabled": false,
                "lastRunAt": "2026-10-29T00:00:00Z"
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            agents
                .join(UUID_A)
                .join("automations")
                .join("keep-alive")
                .join("runs.json"),
            serde_json::json!([{
                "status": "failed",
                "output": "RUN_OUTPUT_SENTINEL"
            }])
            .to_string(),
        )
        .unwrap();
        let outside = root.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(
            outside.join("profile.json"),
            r#"{"name":"ESCAPED_PROFILE_NAME","description":"ESCAPED_DESCRIPTION"}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink(
            &outside,
            agents.join("99999999-9999-4999-8999-999999999999"),
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("nope"), account.join("settings-link.json")).ok();
        fs::write(
            account.join("settings.json"),
            serde_json::json!({
                "machineId": SECRET_SENTINEL,
                "timezone": "Asia/Shanghai",
                "sidebar": {
                    "pinned": [UUID_A],
                    "groups": [
                        {"name": "demo-group", "agentIds": [UUID_A]},
                        {"name": "demo-group-b", "agentIds": [UUID_B]},
                        {"name": "Unassigned", "agentIds": []}
                    ]
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            account.join("box-secrets.json"),
            r#"{"token":"BOX_SECRET_SENTINEL"}"#,
        )
        .unwrap();
        let db_path = account.join("search-index.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE messages (agent_id TEXT, role TEXT, timestamp_ms INTEGER, body TEXT);
             INSERT INTO messages VALUES ('11111111-1111-4111-8111-111111111111', 'user', 1000, 'BODY_SENTINEL_MUST_NOT_LEAK');
             INSERT INTO messages VALUES ('11111111-1111-4111-8111-111111111111', 'assistant', 2500, 'BODY_SENTINEL_MUST_NOT_LEAK assistant');
             INSERT INTO messages VALUES ('22222222-2222-4222-8222-222222222222', 'user', 500, 'other body');",
        )
        .unwrap();
        let store = agents.join(UUID_A).join("store.db");
        let store_conn = Connection::open(&store).unwrap();
        store_conn
            .execute_batch(
                "CREATE TABLE automation_completion_inbox (id INTEGER, prompt TEXT);
                 INSERT INTO automation_completion_inbox VALUES (1, 'INBOX_PROMPT_SENTINEL');",
            )
            .unwrap();
    }

    #[test]
    fn whitelist_rejects_secret_names_and_traversal() {
        assert!(account_whitelist_allows("settings.json"));
        assert!(account_whitelist_allows("search-index.db"));
        for name in [
            "box-secrets.json",
            "host-secrets.json",
            "gateway.json",
            "teach-queue-key.json",
            "chrome-cookie-seed.json",
            "../settings.json",
            "settings.json/../../etc/passwd",
            "connector-secrets",
        ] {
            assert!(!account_whitelist_allows(name), "{name}");
        }
    }

    #[test]
    fn activity_sql_never_selects_body() {
        let sql = activity_sql("agent_id", "role").unwrap();
        assert!(!sql.to_ascii_lowercase().contains("body"));
        assert!(activity_sql("body", "role").is_none());
        assert!(activity_sql("agent_id", "body").is_none());
        assert!(activity_sql("agent_id;drop", "role").is_none());
    }

    #[test]
    fn cards_hide_bodies_prompts_and_escape_paths() {
        let temp = tempfile::tempdir().unwrap();
        write_fixture(temp.path());
        let agents = temp.path().join("agent-data").join("agents");
        let catalog = GrokCatalog::open(&agents, None).unwrap();
        let grants = catalog.granted_files();
        assert!(grants.iter().any(|path| path.ends_with("settings.json")));
        assert!(grants.iter().any(|path| path.ends_with("search-index.db")));
        assert!(
            grants
                .iter()
                .all(|path| !path.ends_with("box-secrets.json"))
        );

        let ids = [
            bot_id(UUID_A),
            bot_id(UUID_B),
            BotId::new("grok-box-test").unwrap(),
        ];
        let cards = catalog.cards(&ids);
        let json = serde_json::to_string(&cards).unwrap();
        for sentinel in [
            BODY_SENTINEL,
            PROMPT_SENTINEL,
            "RUN_OUTPUT_SENTINEL",
            "INBOX_PROMPT_SENTINEL",
            SECRET_SENTINEL,
            "BOX_SECRET_SENTINEL",
            "ESCAPED_PROFILE_NAME",
            "TAIL_SHOULD_BE_CUT",
        ] {
            assert!(!json.contains(sentinel), "{sentinel} leaked into {json}");
        }
        assert_eq!(cards[0].identity.name.as_deref(), Some("Demo Bot"));
        assert_eq!(cards[0].identity.group.as_deref(), Some("demo-group"));
        assert_eq!(cards[0].identity.pinned, Some(true));
        assert_eq!(cards[0].identity.hidden_from_sidebar, Some(false));
        assert!(cards[0].identity.description_truncated);
        assert!(cards[0].identity.has_avatar);
        assert_eq!(cards[0].activity.user_messages, Some(1));
        assert_eq!(cards[0].activity.assistant_messages, Some(1));
        assert_eq!(cards[0].activity.total_messages, Some(2));
        assert_eq!(cards[0].activity.last_message_unix_ms, Some(2500));
        assert!(cards[0].activity.unavailable_reason.is_none());
        assert!(cards[0].disk.total_bytes.unwrap_or(0) >= 80);
        let escaped_id = BotId::new("grok-agent-99999999-9999-4999-8999-999999999999").unwrap();
        let escaped = catalog.cards(&[escaped_id]);
        assert!(escaped[0].identity.name.is_none());
        assert!(
            !serde_json::to_string(&escaped)
                .unwrap()
                .contains("ESCAPED_")
        );
        assert_eq!(cards[0].disk.attachments_bytes, Some(40));
        assert_eq!(cards[0].disk.assets_bytes, Some(25));
        assert_eq!(cards[0].disk.blobs_bytes, Some(15));
        assert_eq!(cards[0].routines.routines.len(), 1);
        assert_eq!(cards[0].routines.routines[0].name, "Daily check");
        assert_eq!(
            cards[0].routines.routines[0].cron.as_deref(),
            Some("*/5 * * * *")
        );
        assert_eq!(cards[0].routines.routines[0].enabled, Some(false));
        assert_eq!(
            cards[0].routines.routines[0].recent_run_status.as_deref(),
            Some("failed")
        );
        assert_eq!(cards[0].routines.completion_inbox_count, Some(1));
        assert_eq!(cards[0].routines.completeness, ROUTINE_COMPLETENESS);
        assert!(cards[0].routines.notice.contains("可能不完整"));

        assert_eq!(cards[1].identity.group.as_deref(), Some("demo-group-b"));
        assert_eq!(cards[1].identity.pinned, Some(false));
        assert_eq!(cards[1].identity.hidden_from_sidebar, Some(true));
        assert_eq!(cards[1].activity.user_messages, Some(1));
        assert_eq!(cards[1].activity.assistant_messages, Some(0));

        assert_eq!(
            cards[2].activity.unavailable_reason.as_deref(),
            Some("not_a_grok_agent")
        );
        assert!(cards[2].disk.total_bytes.is_none());

        let avatar = catalog.avatar(&bot_id(UUID_A)).unwrap();
        assert_eq!(avatar.content_type, "image/png");
        assert!(
            catalog
                .avatar(&BotId::new("grok-box-test").unwrap())
                .is_err()
        );
    }

    #[test]
    fn wrong_root_and_symlink_settings_do_not_grant_other_files() {
        let temp = tempfile::tempdir().unwrap();
        write_fixture(temp.path());
        let other = temp.path().join("other-agents");
        fs::create_dir_all(&other).unwrap();
        let catalog = GrokCatalog::open(&other, None).unwrap();
        assert!(catalog.granted_files().is_empty());
        let cards = catalog.cards(&[bot_id(UUID_A)]);
        let json = serde_json::to_string(&cards).unwrap();
        assert!(!json.contains("Demo Bot"));
        assert!(cards[0].disk.total_bytes.is_none());
        assert!(cards[0].identity.group_unavailable);
        assert!(cards[0].activity.user_messages.is_none());

        let linked_account = temp.path().join("linked");
        let linked_agents = linked_account.join("agents");
        fs::create_dir_all(&linked_agents).unwrap();
        std::os::unix::fs::symlink(
            temp.path().join("agent-data").join("settings.json"),
            linked_account.join("settings.json"),
        )
        .unwrap();
        let linked = GrokCatalog::open(&linked_agents, None).unwrap();
        assert!(
            linked
                .granted_files()
                .iter()
                .all(|path| !path.ends_with("settings.json"))
        );
        let cards = linked.cards(&[bot_id(UUID_A)]);
        assert!(cards[0].identity.group_unavailable);
        assert!(
            !serde_json::to_string(&cards)
                .unwrap()
                .contains(SECRET_SENTINEL)
        );
    }

    #[test]
    fn cursor_store_symlink_is_not_followed() {
        let temp = tempfile::tempdir().unwrap();
        write_fixture(temp.path());
        let stores = temp.path().join("stores");
        let outside = temp.path().join("store-outside");
        fs::create_dir_all(outside.join("big")).unwrap();
        fs::write(outside.join("big").join("blob.bin"), vec![9u8; 500]).unwrap();
        let link = stores.join(format!("store-{UUID_A}"));
        fs::create_dir_all(&stores).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let real = stores
            .join("user")
            .join("grok-bot")
            .join("agents")
            .join(UUID_A);
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("note.txt"), b"abcd").unwrap();
        let catalog =
            GrokCatalog::open(&temp.path().join("agent-data").join("agents"), Some(stores))
                .unwrap();
        let cards = catalog.cards(&[bot_id(UUID_A)]);
        assert_eq!(cards[0].disk.cursor_store_bytes, Some(4));
    }

    #[test]
    fn missing_sources_are_unavailable_not_zero() {
        let temp = tempfile::tempdir().unwrap();
        let agents = temp.path().join("agents");
        fs::create_dir_all(agents.join(UUID_A)).unwrap();
        let catalog = GrokCatalog::open(&agents, None).unwrap();
        let cards = catalog.cards(&[bot_id(UUID_A)]);
        assert!(cards[0].activity.unavailable_reason.is_some());
        assert!(cards[0].activity.total_messages.is_none());
        assert!(cards[0].identity.group_unavailable);
        assert!(cards[0].identity.pinned.is_none());
        assert!(cards[0].identity.hidden_from_sidebar.is_none());
        assert_eq!(cards[0].disk.total_bytes, Some(0));
        assert!(cards[0].routines.completion_inbox_count.is_none());
        assert!(cards[0].routines.notice.contains("云端"));
    }
}
