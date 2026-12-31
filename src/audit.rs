//! Bounded, content-free audit events shared by file operations and storage.

use serde::{Deserialize, Serialize};

pub const MAX_AUDIT_PATH_BYTES: usize = 2048;
pub const MAX_AUDIT_OPERATION_BYTES: usize = 32;
pub const MAX_AUDIT_OUTCOME_BYTES: usize = 16;
pub const AUDIT_RETENTION_ROWS: usize = 50_000;
pub const DEFAULT_AUDIT_QUERY_LIMIT: usize = 100;
pub const MAX_AUDIT_QUERY_LIMIT: usize = 200;

const AUDIT_OPERATIONS: &[&str] = &[
    "mkdir",
    "delete",
    "move",
    "upload",
    "edit",
    "download",
    "process_signal",
    "login",
];
const AUDIT_OUTCOMES: &[&str] = &["attempt", "allowed", "failure", "denied", "success"];

/// Filters and cursor for reading the bounded operation audit log.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditQuery {
    pub from: u64,
    pub to: u64,
    #[serde(default = "default_audit_query_limit")]
    pub limit: usize,
    #[serde(default)]
    pub cursor: Option<u64>,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub outcome: Option<String>,
}

impl AuditQuery {
    pub fn validate(&self, now: u64) -> Result<(), &'static str> {
        if self.from > self.to {
            return Err("from must not be greater than to");
        }
        if self.to > now.saturating_add(120_000) {
            return Err("to must not be in the future");
        }
        if self.from > i64::MAX as u64 || self.to > i64::MAX as u64 {
            return Err("audit timestamps are out of range");
        }
        if !(1..=MAX_AUDIT_QUERY_LIMIT).contains(&self.limit) {
            return Err("limit must be between 1 and 200");
        }
        if self
            .cursor
            .is_some_and(|cursor| cursor == 0 || cursor > i64::MAX as u64)
        {
            return Err("cursor must be a positive audit sequence");
        }
        if let Some(operation) = &self.operation
            && (operation.is_empty()
                || operation.len() > MAX_AUDIT_OPERATION_BYTES
                || !AUDIT_OPERATIONS.contains(&operation.as_str()))
        {
            return Err("operation must be a supported audit operation");
        }
        if let Some(outcome) = &self.outcome
            && (outcome.is_empty()
                || outcome.len() > MAX_AUDIT_OUTCOME_BYTES
                || !AUDIT_OUTCOMES.contains(&outcome.as_str()))
        {
            return Err("outcome must be a supported audit result");
        }
        Ok(())
    }

    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = vec![
            ("from".into(), self.from.to_string()),
            ("to".into(), self.to.to_string()),
            ("limit".into(), self.limit.to_string()),
        ];
        if let Some(cursor) = self.cursor {
            pairs.push(("cursor".into(), cursor.to_string()));
        }
        if let Some(operation) = &self.operation {
            pairs.push(("operation".into(), operation.clone()));
        }
        if let Some(outcome) = &self.outcome {
            pairs.push(("outcome".into(), outcome.clone()));
        }
        pairs
    }
}

fn default_audit_query_limit() -> usize {
    DEFAULT_AUDIT_QUERY_LIMIT
}

/// A public audit row deliberately omits correlation IDs.
/// Path and actor fields are included; the caller is responsible for presentation redaction.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditItem {
    pub sequence: u64,
    pub at_unix_ms: u64,
    pub operation: String,
    pub outcome: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination: Option<String>,
    pub actor: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AuditResult {
    pub from_unix_ms: u64,
    pub to_unix_ms: u64,
    pub limit: usize,
    pub next_cursor: Option<u64>,
    pub items: Vec<AuditItem>,
}

#[derive(Clone, Debug)]
pub struct AuditEvent {
    pub at_unix_ms: u64,
    pub correlation_id: String,
    pub operation: String,
    pub path: String,
    pub destination: Option<String>,
    pub outcome: String,
    pub actor: String,
}

impl AuditEvent {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.correlation_id.is_empty() || self.correlation_id.len() > 64 {
            return Err("invalid audit correlation id");
        }
        if self.operation.is_empty() || self.operation.len() > MAX_AUDIT_OPERATION_BYTES {
            return Err("invalid audit operation");
        }
        if self.path.len() > MAX_AUDIT_PATH_BYTES
            || self
                .destination
                .as_ref()
                .is_some_and(|v| v.len() > MAX_AUDIT_PATH_BYTES)
        {
            return Err("audit path exceeds limit");
        }
        if self.outcome.is_empty() || self.outcome.len() > MAX_AUDIT_OUTCOME_BYTES {
            return Err("invalid audit outcome");
        }
        if self.actor.is_empty() || self.actor.len() > 32 {
            return Err("invalid audit actor");
        }
        Ok(())
    }
}
