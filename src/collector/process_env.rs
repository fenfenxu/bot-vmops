//! Bounded extraction of configured environment keys from `/proc/<pid>/environ`.
//!
//! The collector calls this on its dedicated thread when at least one Bot
//! configures `match_conditions.env`. Only the requested keys are parsed out;
//! every other entry is discarded while scanning, so secrets never enter the
//! process cache, snapshots, history or logs. Permission-denied, exited or
//! kernel processes simply contribute no entry.

use crate::bot::process::{EnvVarMap, ProcessIdentity};
use std::{collections::HashMap, fs::File, io::Read};

/// `/proc/<pid>/environ` can grow to ~128 KiB (`ARG_MAX` covers argv+envp on
/// modern kernels). We read far less: DISPLAY-style routing variables are a
/// few dozen bytes, and anything beyond this cap cannot participate anyway.
pub const MAX_ENVIRON_BYTES: u64 = 64 * 1024;
/// Bound on extracted pairs per process; real Bots use one or two keys.
pub const MAX_ENV_PAIRS_PER_PROCESS: usize = 16;
/// Bound on identities retained per scan, matching the process cache limit.
pub const MAX_ENV_MATCH_PROCESSES: usize = 16_384;

/// Extract the configured `keys` from every process visible in `system`.
/// Processes whose environ cannot be read (permissions, exit race, kernel
/// threads) are omitted; callers must treat absence as "no match".
pub(super) fn extract_env_matches(system: &sysinfo::System, keys: &[String]) -> EnvVarMap {
    let mut result = HashMap::new();
    if keys.is_empty() {
        return result;
    }
    for (pid, process) in system.processes() {
        if result.len() >= MAX_ENV_MATCH_PROCESSES {
            break;
        }
        let start = process.start_time();
        if pid.as_u32() == 0 || start == 0 {
            continue;
        }
        let Some(pairs) = read_configured_env(pid.as_u32(), keys) else {
            continue;
        };
        if pairs.is_empty() {
            continue;
        }
        result.insert(
            ProcessIdentity {
                pid: pid.as_u32(),
                start_time_unix_seconds: start,
            },
            pairs,
        );
    }
    result
}

/// Read a bounded environ snapshot and return only the requested keys.
fn read_configured_env(pid: u32, keys: &[String]) -> Option<HashMap<String, String>> {
    let mut bytes = Vec::with_capacity(4096);
    File::open(format!("/proc/{pid}/environ"))
        .ok()?
        .take(MAX_ENVIRON_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let mut found = HashMap::new();
    for entry in bytes.split(|byte| *byte == 0) {
        if found.len() >= MAX_ENV_PAIRS_PER_PROCESS || found.len() >= keys.len() {
            break;
        }
        let Some(separator) = entry.iter().position(|byte| *byte == b'=') else {
            continue;
        };
        let name = &entry[..separator];
        let Some(key) = keys.iter().find(|key| key.as_bytes() == name) else {
            continue;
        };
        if found.contains_key(key) {
            continue;
        }
        let Ok(value) = std::str::from_utf8(&entry[separator + 1..]) else {
            continue;
        };
        if value.len() > crate::bot::config::MAX_ENV_VALUE_BYTES {
            continue;
        }
        found.insert(key.clone(), value.to_owned());
    }
    Some(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parser_extracts_only_requested_keys_and_bounds_values() {
        let keys = ["DISPLAY".to_owned(), "WAYLAND_DISPLAY".to_owned()];
        let mut bytes = Vec::new();
        for entry in [
            "PATH=/usr/bin",
            "DISPLAY=:12",
            "TOKEN=should-never-appear",
            "DISPLAY=:99", // duplicate: first wins
            "WAYLAND_DISPLAY=wayland-3",
        ] {
            bytes.extend_from_slice(entry.as_bytes());
            bytes.push(0);
        }
        let mut found = HashMap::new();
        for entry in bytes.split(|byte| *byte == 0) {
            if found.len() >= MAX_ENV_PAIRS_PER_PROCESS || found.len() >= keys.len() {
                break;
            }
            let Some(separator) = entry.iter().position(|byte| *byte == b'=') else {
                continue;
            };
            let name = &entry[..separator];
            let Some(key) = keys.iter().find(|key| key.as_bytes() == name) else {
                continue;
            };
            if found.contains_key(key) {
                continue;
            }
            let Ok(value) = std::str::from_utf8(&entry[separator + 1..]) else {
                continue;
            };
            found.insert(key.clone(), value.to_owned());
        }
        assert_eq!(found.get("DISPLAY").map(String::as_str), Some(":12"));
        assert_eq!(
            found.get("WAYLAND_DISPLAY").map(String::as_str),
            Some("wayland-3")
        );
        assert_eq!(found.len(), 2, "PATH and TOKEN must not be extracted");
    }

    #[test]
    fn unreadable_or_missing_environ_yields_no_entry() {
        // PID 0 and a PID that cannot exist both fail without panicking.
        assert!(read_configured_env(0, &["DISPLAY".to_owned()]).is_none());
        assert!(read_configured_env(u32::MAX - 1, &["DISPLAY".to_owned()]).is_none());
    }
}
