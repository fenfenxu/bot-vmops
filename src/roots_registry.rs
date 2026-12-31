//! Multi-root file authorization registry.
//!
//! Each authorized root gets its own FileService instance. The registry maps
//! root IDs to services and enforces per-root read-only mode and purpose.

use crate::{
    files::{FileResult, FileService},
    roots::{RootConfig, RootMode, RootPurpose, RootsDocument},
};
use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

/// A registry of authorized roots, each with its own FileService.
/// The registry is hot-reloadable: `reload` replaces the inner map atomically.
#[derive(Clone)]
pub struct RootsRegistry {
    inner: Arc<RwLock<RootsRegistryInner>>,
}

struct RootsRegistryInner {
    services: HashMap<String, FileService>,
    configs: HashMap<String, RootConfig>,
    /// The startup --file-root, if any. Marked locked and cannot be removed.
    startup_root: Option<String>,
    /// Kept separately so a hot reload of roots.json cannot drop the startup
    /// root from `configs` (which would hide it from the API).
    startup_config: Option<RootConfig>,
}

impl RootsRegistry {
    /// Create a registry from the roots document and optional startup root.
    /// Roots with purpose=grok-agents only are not exposed to file operations.
    pub fn new(
        document: &RootsDocument,
        startup_root: Option<(&str, FileService)>,
    ) -> FileResult<Self> {
        let mut services = HashMap::new();
        let mut configs = HashMap::new();
        let mut startup_id = None;

        if let Some((id, service)) = startup_root {
            startup_id = Some(id.to_owned());
            services.insert(id.to_owned(), service);
        }

        for root in &document.roots {
            configs.insert(root.id.clone(), root.clone());
        }

        Ok(Self {
            inner: Arc::new(RwLock::new(RootsRegistryInner {
                services,
                configs,
                startup_root: startup_id,
                startup_config: None,
            })),
        })
    }

    /// Register a FileService for a root ID.
    /// This is called by the serve loop after creating the service.
    pub fn register_service(&self, root_id: &str, service: FileService) -> FileResult<()> {
        let mut inner = self
            .inner
            .write()
            .map_err(|_| crate::files::FileError::invalid("registry lock poisoned"))?;
        inner.services.insert(root_id.to_owned(), service);
        Ok(())
    }

    /// Whether `root_id` is registered, including roots that are not browsable.
    pub fn contains(&self, root_id: &str) -> bool {
        self.inner
            .read()
            .ok()
            .is_some_and(|inner| inner.configs.contains_key(root_id))
    }

    /// Get the FileService for a root ID, only if the root grants the files purpose.
    pub fn service(&self, root_id: &str) -> Option<FileService> {
        let inner = self.inner.read().ok()?;
        let config = inner.configs.get(root_id)?;
        if !config.purposes.contains(&RootPurpose::Files) {
            return None;
        }
        inner.services.get(root_id).cloned()
    }

    /// List all roots with metadata.
    pub fn list(&self) -> Vec<RootInfo> {
        let inner = match self.inner.read() {
            Ok(inner) => inner,
            Err(_) => return Vec::new(),
        };
        let mut roots = Vec::new();
        for (id, config) in &inner.configs {
            let locked = inner.startup_root.as_ref() == Some(id) || config.added_by == "builtin";
            roots.push(RootInfo {
                id: id.clone(),
                path: config.path.display().to_string(),
                label: config.label.clone(),
                mode: config.mode,
                purposes: config.purposes.iter().copied().collect(),
                locked,
                added_at_unix_ms: config.added_at_unix_ms,
                added_by: config.added_by.clone(),
            });
        }
        roots.sort_by(|a, b| a.path.cmp(&b.path));
        roots
    }

    /// Hot-reload roots from a new document. Preserves the startup root.
    /// Returns the list of root IDs that need FileService registration.
    pub fn reload(&self, document: &RootsDocument) -> FileResult<Vec<String>> {
        let mut inner = self
            .inner
            .write()
            .map_err(|_| crate::files::FileError::invalid("registry lock poisoned"))?;

        let startup_id = inner.startup_root.clone();
        let mut to_register = Vec::new();

        let mut configs = HashMap::new();
        for root in &document.roots {
            configs.insert(root.id.clone(), root.clone());
            if root.purposes.contains(&RootPurpose::Files)
                && !inner.services.contains_key(&root.id)
                && startup_id.as_ref() != Some(&root.id)
            {
                to_register.push(root.id.clone());
            }
        }

        // Remove services for roots that no longer exist or are no longer for files
        let to_remove: Vec<String> = inner
            .services
            .keys()
            .filter(|id| {
                startup_id.as_ref() != Some(*id)
                    && !configs
                        .get(*id)
                        .is_some_and(|c| c.purposes.contains(&RootPurpose::Files))
            })
            .cloned()
            .collect();
        for id in to_remove {
            inner.services.remove(&id);
        }

        inner.configs = configs;
        // Re-attach the startup root's metadata. `reload` rebuilds `configs`
        // from roots.json, which never contains the in-memory startup root;
        // without this the startup service would survive but its config (and
        // therefore `/api/roots` and `service()`) would disappear.
        if let (Some(id), Some(config)) = (startup_id, inner.startup_config.clone()) {
            inner.configs.insert(id, config);
        }
        Ok(to_register)
    }

    /// Check if a root is read-only.
    pub fn is_read_only(&self, root_id: &str) -> bool {
        self.inner
            .read()
            .ok()
            .and_then(|inner| {
                inner
                    .configs
                    .get(root_id)
                    .map(|c| c.mode == RootMode::ReadOnly)
            })
            .unwrap_or(true)
    }

    /// Mark a root as the locked startup root (--file-root).
    pub fn set_startup_root(&self, root_id: &str, config: RootConfig) -> FileResult<()> {
        let mut inner = self
            .inner
            .write()
            .map_err(|_| crate::files::FileError::invalid("registry lock poisoned"))?;
        inner.startup_root = Some(root_id.to_owned());
        inner.startup_config = Some(config.clone());
        inner.configs.insert(root_id.to_owned(), config);
        Ok(())
    }
}

/// Public metadata for one root, returned by GET /api/roots.
#[derive(Clone, Debug, serde::Serialize)]
pub struct RootInfo {
    pub id: String,
    pub path: String,
    pub label: String,
    pub mode: RootMode,
    pub purposes: Vec<RootPurpose>,
    pub locked: bool,
    pub added_at_unix_ms: u64,
    pub added_by: String,
}

/// Parse a path into (root_id, relative_path).
/// The first path component is the root ID; the rest is the relative path.
/// Returns None if the path is empty or has no root prefix.
pub fn parse_path(path: &str) -> Option<(&str, &str)> {
    let mut parts = path.splitn(2, '/');
    let root_id = parts.next()?;
    let relative = parts.next().unwrap_or("");
    if root_id.is_empty() {
        return None;
    }
    Some((root_id, relative))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_path_splits_root_and_relative() {
        assert_eq!(parse_path("root1/sub/dir"), Some(("root1", "sub/dir")));
        assert_eq!(parse_path("root1"), Some(("root1", "")));
        assert_eq!(parse_path(""), None);
        assert_eq!(parse_path("/"), None);
    }
}
