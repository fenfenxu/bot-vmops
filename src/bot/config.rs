//! Validated, serializable Bot identity and matching configuration.

use crate::files::FileService;
use anyhow::{Context, ensure};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error as DeError};
use std::{
    collections::HashMap, fmt, fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path,
};

pub const MAX_BOTS: usize = 128;
pub const MAX_REGISTRY_BYTES: usize = 1024 * 1024;
pub const BOT_REGISTRY_FILE_NAME: &str = "bots.json";
const MAX_ID_BYTES: usize = 64;
const MAX_NAME_BYTES: usize = 128;
const MAX_ADAPTER_KIND_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 2048;
const MAX_MATCH_VALUE_BYTES: usize = 256;
const MAX_UNSUPPORTED_REASON_BYTES: usize = 512;
/// At most this many environment keys may be requested across the whole
/// registry; the collector reads only these keys from each process.
pub const MAX_ENV_MATCH_KEYS: usize = 8;
/// Maximum byte length of a single environment key or value.
pub const MAX_ENV_KEY_BYTES: usize = 64;
pub const MAX_ENV_VALUE_BYTES: usize = MAX_MATCH_VALUE_BYTES;

/// A stable, caller-assigned Bot identity. IDs are persisted as-is and are not
/// regenerated when a registry is loaded after a service restart.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BotId(String);

impl BotId {
    pub fn new(value: impl Into<String>) -> Result<Self, BotConfigError> {
        let value = value.into();
        if !valid_identifier(&value, MAX_ID_BYTES) {
            return Err(BotConfigError::InvalidField("id"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Serialize for BotId {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for BotId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(D::Error::custom)
    }
}

/// A capability is either available or explicitly unsupported with a reason.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum CapabilityStatus {
    Supported,
    Unsupported { reason: String },
}

impl CapabilityStatus {
    fn validate(&self, field: &'static str) -> Result<(), BotConfigError> {
        if let Self::Unsupported { reason } = self {
            validate_text(field, reason, 1, MAX_UNSUPPORTED_REASON_BYTES, true)?;
        }
        Ok(())
    }
}

/// Capability declarations are fixed fields so serialized configs cannot omit
/// a capability and leave its support state ambiguous.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterCapabilities {
    pub process_discovery: CapabilityStatus,
    pub resource_usage: CapabilityStatus,
    pub logs: CapabilityStatus,
    pub diagnostics: CapabilityStatus,
}

impl AdapterCapabilities {
    pub fn unsupported_all(reason: impl Into<String>) -> Self {
        let reason = reason.into();
        let unsupported = || CapabilityStatus::Unsupported {
            reason: reason.clone(),
        };
        Self {
            process_discovery: unsupported(),
            resource_usage: unsupported(),
            logs: unsupported(),
            diagnostics: unsupported(),
        }
    }

    fn validate(&self) -> Result<(), BotConfigError> {
        self.process_discovery
            .validate("capabilities.process_discovery")?;
        self.resource_usage
            .validate("capabilities.resource_usage")?;
        self.logs.validate("capabilities.logs")?;
        self.diagnostics.validate("capabilities.diagnostics")?;
        Ok(())
    }
}

/// Literal match conditions. Empty fields mean that the adapter does not use
/// that matching source; they do not launch or inspect arbitrary commands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotMatchConditions {
    pub process_name: Option<String>,
    pub systemd_unit: Option<String>,
    pub cgroup: Option<String>,
    /// Exact environment key/value equality matched against
    /// `/proc/<pid>/environ` on Linux. At most [`MAX_ENV_MATCH_KEYS`] keys.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
}

impl BotMatchConditions {
    fn validate(&self) -> Result<(), BotConfigError> {
        validate_optional_text("match_conditions.process_name", &self.process_name)?;
        validate_optional_text("match_conditions.systemd_unit", &self.systemd_unit)?;
        validate_optional_text("match_conditions.cgroup", &self.cgroup)?;
        if self.env.len() > MAX_ENV_MATCH_KEYS {
            return Err(BotConfigError::InvalidField("match_conditions.env"));
        }
        for (key, value) in &self.env {
            validate_env_key(key)?;
            validate_text("match_conditions.env", value, 1, MAX_ENV_VALUE_BYTES, true)?;
        }
        Ok(())
    }

    /// Sorted list of configured environment keys; used by the collector to
    /// decide which keys to extract from each process's environ.
    pub fn env_keys(&self) -> Vec<String> {
        let mut keys = self.env.keys().cloned().collect::<Vec<_>>();
        keys.sort_unstable();
        keys
    }
}

/// Environment keys are a strict subset so they never carry shell syntax or
/// NUL separators into the procfs parser.
fn validate_env_key(key: &str) -> Result<(), BotConfigError> {
    if key.is_empty()
        || key.len() > MAX_ENV_KEY_BYTES
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
        || key.bytes().next().is_some_and(|byte| byte.is_ascii_digit())
    {
        return Err(BotConfigError::InvalidField("match_conditions.env"));
    }
    Ok(())
}

/// A persistent Bot record. `working_dir` and `log_root` are paths relative to
/// the configured FileService root; an empty path names that authorized root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotDefinition {
    pub id: BotId,
    pub name: String,
    pub adapter_kind: String,
    pub working_dir: String,
    #[serde(default)]
    pub log_root: Option<String>,
    #[serde(default)]
    pub match_conditions: BotMatchConditions,
    pub capabilities: AdapterCapabilities,
}

impl BotDefinition {
    pub fn validate(&self) -> Result<(), BotConfigError> {
        validate_text("name", &self.name, 1, MAX_NAME_BYTES, true)?;
        if !valid_identifier(&self.adapter_kind, MAX_ADAPTER_KIND_BYTES) {
            return Err(BotConfigError::InvalidField("adapter_kind"));
        }
        validate_file_path("working_dir", &self.working_dir)?;
        if let Some(log_root) = &self.log_root {
            validate_file_path("log_root", log_root)?;
        }
        self.match_conditions.validate()?;
        self.capabilities.validate()
    }

    /// Check both configured directories through the existing file capability.
    /// FileService enforces root containment and opens every path component
    /// without following symlinks.
    pub fn validate_file_authority(&self, files: &FileService) -> Result<(), BotConfigError> {
        self.validate()?;
        files
            .list(&self.working_dir)
            .map_err(|_| BotConfigError::PathNotAuthorized("working_dir"))?;
        if let Some(log_root) = &self.log_root {
            files
                .list(log_root)
                .map_err(|_| BotConfigError::PathNotAuthorized("log_root"))?;
        }
        Ok(())
    }
}

/// Validated list of Bot records used as the persistence boundary.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct BotRegistry {
    bots: Vec<BotDefinition>,
}

impl<'de> Deserialize<'de> for BotRegistry {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct RegistryDocument {
            bots: Vec<BotDefinition>,
        }

        let document = RegistryDocument::deserialize(deserializer)?;
        Self::new(document.bots).map_err(D::Error::custom)
    }
}

impl BotRegistry {
    pub fn new(bots: Vec<BotDefinition>) -> Result<Self, BotConfigError> {
        if bots.len() > MAX_BOTS {
            return Err(BotConfigError::TooManyBots);
        }
        let mut seen = HashMap::with_capacity(bots.len());
        for bot in &bots {
            bot.validate()?;
            if let Some(existing) = seen.insert(bot.id.clone(), bot) {
                return Err(if existing == bot {
                    BotConfigError::DuplicateId(bot.id.clone())
                } else {
                    BotConfigError::ConflictingId(bot.id.clone())
                });
            }
        }
        Ok(Self { bots })
    }

    pub fn bots(&self) -> &[BotDefinition] {
        &self.bots
    }

    pub fn get(&self, id: &BotId) -> Option<&BotDefinition> {
        self.bots.iter().find(|bot| &bot.id == id)
    }

    pub fn validate_file_authority(&self, files: &FileService) -> Result<(), BotConfigError> {
        for bot in &self.bots {
            bot.validate_file_authority(files)?;
        }
        Ok(())
    }

    pub fn insert(&mut self, bot: BotDefinition) -> Result<(), BotConfigError> {
        bot.validate()?;
        if let Some(existing) = self.get(&bot.id) {
            return Err(if existing == &bot {
                BotConfigError::DuplicateId(bot.id)
            } else {
                BotConfigError::ConflictingId(bot.id)
            });
        }
        if self.bots.len() >= MAX_BOTS {
            return Err(BotConfigError::TooManyBots);
        }
        self.bots.push(bot);
        Ok(())
    }

    pub fn from_json(input: &str) -> Result<Self, BotConfigError> {
        if input.len() > MAX_REGISTRY_BYTES {
            return Err(BotConfigError::RegistryTooLarge);
        }
        serde_json::from_str(input).map_err(|error| BotConfigError::InvalidJson(error.to_string()))
    }

    pub fn to_json(&self) -> Result<String, BotConfigError> {
        serde_json::to_string(self).map_err(|error| BotConfigError::InvalidJson(error.to_string()))
    }
}

/// Load the optional Bot registry from the runtime configuration directory.
/// The read is capped before JSON parsing, and only a regular, non-symlink
/// file is accepted so an unexpected special file cannot block service start.
pub fn load_registry_file(path: &Path) -> anyhow::Result<BotRegistry> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BotRegistry::default());
        }
        Err(error) => {
            return Err(error)
                .with_context(|| format!("cannot open Bot registry at {}", path.display()));
        }
    };
    let metadata = file
        .metadata()
        .with_context(|| format!("cannot inspect Bot registry at {}", path.display()))?;
    ensure!(
        metadata.is_file(),
        "Bot registry at {} must be a regular file",
        path.display()
    );

    let mut bytes = Vec::with_capacity(MAX_REGISTRY_BYTES + 1);
    file.take((MAX_REGISTRY_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .with_context(|| format!("cannot read Bot registry at {}", path.display()))?;
    ensure!(
        bytes.len() <= MAX_REGISTRY_BYTES,
        "Bot registry at {} exceeds {MAX_REGISTRY_BYTES} bytes",
        path.display()
    );
    let json = String::from_utf8(bytes)
        .with_context(|| format!("Bot registry at {} must be UTF-8 JSON", path.display()))?;
    BotRegistry::from_json(&json)
        .with_context(|| format!("invalid Bot registry at {}", path.display()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BotConfigError {
    InvalidField(&'static str),
    DuplicateId(BotId),
    ConflictingId(BotId),
    TooManyBots,
    RegistryTooLarge,
    InvalidJson(String),
    PathNotAuthorized(&'static str),
}

impl fmt::Display for BotConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidField(field) => write!(f, "invalid Bot configuration field: {field}"),
            Self::DuplicateId(id) => write!(f, "duplicate Bot ID: {}", id.as_str()),
            Self::ConflictingId(id) => {
                write!(f, "conflicting Bot configuration for ID: {}", id.as_str())
            }
            Self::TooManyBots => write!(f, "Bot registry exceeds the limit of {MAX_BOTS}"),
            Self::RegistryTooLarge => write!(f, "Bot registry exceeds {MAX_REGISTRY_BYTES} bytes"),
            Self::InvalidJson(message) => write!(f, "invalid Bot registry JSON: {message}"),
            Self::PathNotAuthorized(field) => {
                write!(
                    f,
                    "Bot configuration field is outside the authorized file root or unavailable: {field}"
                )
            }
        }
    }
}

impl std::error::Error for BotConfigError {}

fn valid_identifier(value: &str, max_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= max_bytes
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn validate_text(
    field: &'static str,
    value: &str,
    min_bytes: usize,
    max_bytes: usize,
    require_trimmed: bool,
) -> Result<(), BotConfigError> {
    if value.len() < min_bytes
        || value.len() > max_bytes
        || value.chars().any(char::is_control)
        || (require_trimmed && value.trim() != value)
    {
        return Err(BotConfigError::InvalidField(field));
    }
    Ok(())
}

fn validate_optional_text(
    field: &'static str,
    value: &Option<String>,
) -> Result<(), BotConfigError> {
    if let Some(value) = value {
        validate_text(field, value, 1, MAX_MATCH_VALUE_BYTES, true)?;
    }
    Ok(())
}

fn validate_file_path(field: &'static str, value: &str) -> Result<(), BotConfigError> {
    if value.len() > MAX_PATH_BYTES || value.contains(['\0', '\\']) {
        return Err(BotConfigError::InvalidField(field));
    }
    Ok(())
}
