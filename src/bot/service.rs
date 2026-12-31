//! Application service for bounded Bot registry and resource-history queries.
//!
//! The service owns no sampler or database worker. It reads the immutable
//! startup registry and submits history requests through `HistoryService`'s
//! bounded asynchronous queue.

use crate::{
    bot::{
        BotDefinition, BotId, BotRegistry, CapabilityStatus,
        catalog::{self, BotCard, CatalogError, GrokCatalog},
        config::MAX_BOTS,
        diagnose::{BotDiagnosisResult, diagnose_bot_history},
        process::{BotResourceSample, MainDesktopSample},
    },
    files::{
        FileError, FileService,
        logs::{self, LogReadOptions, LogReadResult},
    },
    history::{
        BOT_HISTORY_QUERY_LIMIT, BotHistoryQuery, BotHistoryResult, DAY_MS, HistoryError,
        HistoryService,
    },
    model::unix_ms,
};
use serde::{Deserialize, Serialize};

pub const DEFAULT_BOT_PAGE_SIZE: usize = 50;
pub const MAX_BOT_PAGE_SIZE: usize = 50;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotLogQuery {
    pub path: String,
    #[serde(default = "default_tail_lines")]
    pub tail_lines: usize,
    #[serde(default = "default_log_bytes")]
    pub max_bytes: usize,
    #[serde(default)]
    pub since_unix_ms: Option<u64>,
    #[serde(default)]
    pub until_unix_ms: Option<u64>,
}

fn default_tail_lines() -> usize {
    LogReadOptions::default().tail_lines
}

fn default_log_bytes() -> usize {
    LogReadOptions::default().max_bytes
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotListQuery {
    pub page: usize,
    pub per_page: usize,
}

impl Default for BotListQuery {
    fn default() -> Self {
        Self {
            page: 1,
            per_page: DEFAULT_BOT_PAGE_SIZE,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotResourceHistoryQuery {
    pub from: u64,
    pub to: u64,
    pub limit: usize,
}

impl Default for BotResourceHistoryQuery {
    fn default() -> Self {
        Self {
            from: 0,
            to: 0,
            limit: 1000,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BotListPage {
    pub page: usize,
    pub per_page: usize,
    pub total: usize,
    pub total_pages: usize,
    pub bots: Vec<BotDefinition>,
}

/// A Bot definition paired with its latest runtime sample, when the collector
/// has produced one. `runtime` is `None` before the first Bot sample (the
/// service just started) or when no sampler has run yet.
#[derive(Clone, Debug, Serialize)]
pub struct BotListItem {
    #[serde(flatten)]
    pub definition: BotDefinition,
    pub runtime: Option<BotResourceSample>,
    /// Read-only management card. Absent when Grok agent discovery is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub card: Option<BotCard>,
}

/// Shared DISPLAY=:1 desktop. Present only when a Grok catalog is configured.
#[derive(Clone, Debug, Serialize)]
pub struct MainDesktopCard {
    pub label: String,
    pub display: String,
    pub unavailable_reason: Option<String>,
    pub online: Option<bool>,
    pub xvfb: Option<bool>,
    pub x11vnc: Option<bool>,
    pub exec_daemon: Option<bool>,
    pub process_count: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub cpu_percent: Option<f64>,
    pub note: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct BotListItemPage {
    pub page: usize,
    pub per_page: usize,
    pub total: usize,
    pub total_pages: usize,
    pub bots: Vec<BotListItem>,
    /// Shared box desktop. Omitted when this service has no Grok catalog.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub main_desktop: Option<MainDesktopCard>,
}

#[derive(Clone)]
pub struct BotService {
    registry: BotRegistry,
    history: HistoryService,
    files: Option<FileService>,
    catalog: Option<std::sync::Arc<GrokCatalog>>,
}

#[derive(Debug)]
pub enum BotServiceError {
    InvalidQuery(String),
    NotFound,
    History(HistoryError),
    File(FileError),
    Unavailable(&'static str),
}

impl BotService {
    /// Use the registry loaded once during startup and the existing history
    /// worker. Constructing this service never creates a collector or thread.
    pub fn new(registry: BotRegistry, history: HistoryService) -> Self {
        Self {
            registry,
            history,
            files: None,
            catalog: None,
        }
    }

    pub fn with_files(mut self, files: Option<FileService>) -> Self {
        self.files = files;
        self
    }

    pub fn with_catalog(mut self, catalog: Option<std::sync::Arc<GrokCatalog>>) -> Self {
        self.catalog = catalog;
        self
    }

    pub(crate) fn history_service(&self) -> HistoryService {
        self.history.clone()
    }

    pub async fn logs(
        &self,
        id: &BotId,
        query: BotLogQuery,
    ) -> Result<LogReadResult, BotServiceError> {
        let bot = self.get(id)?;
        if !matches!(bot.capabilities.logs, CapabilityStatus::Supported) {
            return Err(BotServiceError::Unavailable(
                "Bot log capability is unsupported",
            ));
        }
        let root = bot.log_root.as_deref().ok_or(BotServiceError::Unavailable(
            "Bot log root is not configured",
        ))?;
        let files = self.files.as_ref().ok_or(BotServiceError::Unavailable(
            "Bot file service is unavailable",
        ))?;
        logs::read_log(
            files,
            root,
            &query.path,
            LogReadOptions {
                tail_lines: query.tail_lines,
                max_bytes: query.max_bytes,
                since_unix_ms: query.since_unix_ms,
                until_unix_ms: query.until_unix_ms,
            },
        )
        .await
        .map_err(BotServiceError::File)
    }

    pub async fn diagnose(
        &self,
        id: &BotId,
        query: BotResourceHistoryQuery,
    ) -> Result<BotDiagnosisResult, BotServiceError> {
        let bot = self.get(id)?;
        if !matches!(bot.capabilities.diagnostics, CapabilityStatus::Supported) {
            return Err(BotServiceError::Unavailable(
                "Bot diagnosis capability is unsupported",
            ));
        }
        let history = self.resource_history(id, query).await?;
        let now = unix_ms();
        tokio::task::spawn_blocking(move || diagnose_bot_history(&history, now))
            .await
            .map_err(|_| BotServiceError::Unavailable("Bot diagnosis worker failed"))
    }

    pub fn list(&self, query: BotListQuery) -> Result<BotListPage, BotServiceError> {
        if !(1..=MAX_BOTS).contains(&query.page) {
            return Err(BotServiceError::InvalidQuery(format!(
                "page must be between 1 and {MAX_BOTS}"
            )));
        }
        if !(1..=MAX_BOT_PAGE_SIZE).contains(&query.per_page) {
            return Err(BotServiceError::InvalidQuery(format!(
                "per_page must be between 1 and {MAX_BOT_PAGE_SIZE}"
            )));
        }
        let offset = (query.page - 1)
            .checked_mul(query.per_page)
            .ok_or_else(|| BotServiceError::InvalidQuery("page is too large".into()))?;
        let total = self.registry.bots().len();
        let total_pages = total.div_ceil(query.per_page);
        let bots = self
            .registry
            .bots()
            .iter()
            .skip(offset)
            .take(query.per_page)
            .cloned()
            .collect();

        Ok(BotListPage {
            page: query.page,
            per_page: query.per_page,
            total,
            total_pages,
            bots,
        })
    }

    /// Like [`Self::list`], but pairs each Bot with its latest runtime sample.
    /// `runtime_samples` comes from the collector's most recent Snapshot and
    /// may be empty before the first Bot sample; unmatched Bots get `None`.
    pub fn list_items(
        &self,
        query: BotListQuery,
        runtime_samples: &[BotResourceSample],
        main_desktop: Option<&MainDesktopSample>,
    ) -> Result<BotListItemPage, BotServiceError> {
        let page = self.list(query)?;
        let mut bots = attach_runtime(page.bots, runtime_samples);
        let main_desktop = self
            .catalog
            .as_ref()
            .map(|_| main_desktop_card(main_desktop));
        if let Some(catalog) = &self.catalog {
            let ids = bots
                .iter()
                .map(|bot| bot.definition.id.clone())
                .collect::<Vec<_>>();
            let cards = catalog.cards(&ids);
            for (bot, card) in bots.iter_mut().zip(cards) {
                bot.card = Some(card);
            }
        }
        Ok(BotListItemPage {
            page: page.page,
            per_page: page.per_page,
            total: page.total,
            total_pages: page.total_pages,
            bots,
            main_desktop,
        })
    }

    pub fn detail_item(
        &self,
        id: &BotId,
        runtime_samples: &[BotResourceSample],
    ) -> Result<BotListItem, BotServiceError> {
        let definition = self.get(id)?;
        let mut item = attach_runtime(vec![definition], runtime_samples)
            .into_iter()
            .next()
            .ok_or(BotServiceError::NotFound)?;
        if let Some(catalog) = &self.catalog {
            item.card = catalog.cards(std::slice::from_ref(id)).into_iter().next();
        }
        Ok(item)
    }

    pub fn avatar(&self, id: &BotId) -> Result<catalog::AvatarImage, BotServiceError> {
        let catalog = self.catalog.as_ref().ok_or(BotServiceError::NotFound)?;
        if self.registry.get(id).is_none() {
            return Err(BotServiceError::NotFound);
        }
        catalog.avatar(id).map_err(|error| match error {
            CatalogError::NotFound => BotServiceError::NotFound,
        })
    }

    pub fn get(&self, id: &BotId) -> Result<BotDefinition, BotServiceError> {
        self.registry
            .get(id)
            .cloned()
            .ok_or(BotServiceError::NotFound)
    }

    pub async fn resource_history(
        &self,
        id: &BotId,
        request: BotResourceHistoryQuery,
    ) -> Result<BotHistoryResult, BotServiceError> {
        if self.registry.get(id).is_none() {
            return Err(BotServiceError::NotFound);
        }

        let query = BotHistoryQuery {
            bot_id: id.clone(),
            from: request.from,
            to: request.to,
            limit: request.limit,
        };
        let now = unix_ms();
        query
            .validate(now)
            .map_err(|error| BotServiceError::InvalidQuery(error.into()))?;

        let retention_ms = u64::from(self.history.retention_days()).saturating_mul(DAY_MS);
        if query.to - query.from > retention_ms || query.from < now.saturating_sub(retention_ms) {
            return Err(BotServiceError::InvalidQuery(format!(
                "history range must fit within the {} day retention period",
                self.history.retention_days()
            )));
        }
        if !(1..=BOT_HISTORY_QUERY_LIMIT).contains(&query.limit) {
            return Err(BotServiceError::InvalidQuery(format!(
                "limit must be between 1 and {BOT_HISTORY_QUERY_LIMIT}"
            )));
        }

        self.history
            .query_bots(query)
            .await
            .map_err(BotServiceError::History)
    }
}

/// Pair each Bot definition with its latest runtime sample by Bot ID. Samples
/// that name an unregistered Bot are ignored; Bots without a sample get `None`.
fn main_desktop_card(sample: Option<&MainDesktopSample>) -> MainDesktopCard {
    const NOTE: &str = "这是共享主桌面 DISPLAY=:1，不属于任何用户 Bot，其 RSS 不会记到用户 Bot 上。This is the shared main desktop, not a user bot.";
    match sample {
        Some(sample) => MainDesktopCard {
            label: sample.label.clone(),
            display: sample.display.clone(),
            unavailable_reason: None,
            online: Some(sample.online),
            xvfb: Some(sample.xvfb),
            x11vnc: Some(sample.x11vnc),
            exec_daemon: Some(sample.exec_daemon),
            process_count: Some(sample.process_count),
            rss_bytes: Some(sample.rss_bytes),
            cpu_percent: sample.cpu_percent,
            note: NOTE.into(),
        },
        None => MainDesktopCard {
            label: "box 主桌面".into(),
            display: ":1".into(),
            unavailable_reason: Some("desktop_sample_unavailable".into()),
            online: None,
            xvfb: None,
            x11vnc: None,
            exec_daemon: None,
            process_count: None,
            rss_bytes: None,
            cpu_percent: None,
            note: NOTE.into(),
        },
    }
}

fn attach_runtime(
    definitions: Vec<BotDefinition>,
    runtime_samples: &[BotResourceSample],
) -> Vec<BotListItem> {
    definitions
        .into_iter()
        .map(|definition| {
            let runtime = runtime_samples
                .iter()
                .find(|sample| sample.bot_id == definition.id)
                .cloned();
            BotListItem {
                definition,
                runtime,
                card: None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::config::AdapterCapabilities;
    use crate::bot::process::{AssociationStatus, ProcessIdentity, RssAccounting};
    use crate::model::{CgroupResourceUsage, CgroupUnavailableReason};

    fn definition(id: &str) -> BotDefinition {
        BotDefinition {
            id: BotId::new(id).unwrap(),
            name: format!("Bot {id}"),
            adapter_kind: "test".into(),
            working_dir: String::new(),
            log_root: None,
            match_conditions: Default::default(),
            capabilities: AdapterCapabilities::unsupported_all("test fixture"),
        }
    }

    fn sample(id: &str) -> BotResourceSample {
        BotResourceSample {
            bot_id: BotId::new(id).unwrap(),
            sampled_at_unix_ms: 1000,
            generation: Some(ProcessIdentity {
                pid: 7,
                start_time_unix_seconds: 9,
            }),
            association: AssociationStatus::Associated,
            cgroup: CgroupResourceUsage::Unavailable {
                reason: CgroupUnavailableReason::MissingData,
            },
            tree_rss_bytes: Some(128),
            rss_accounting: Some(RssAccounting::ProcessTreeSum {
                shared_memory_may_be_counted_multiple_times: true,
            }),
            tree_rss_sampled_at_unix_ms: Some(900),
            process_count: Some(1),
            desktop: crate::bot::process::DesktopStack::default(),
        }
    }

    #[test]
    fn attach_runtime_pairs_by_bot_id() {
        let mut first = sample("a");
        first.generation.as_mut().unwrap().start_time_unix_seconds = 10;
        first.tree_rss_sampled_at_unix_ms = Some(800);
        let items = attach_runtime(
            vec![definition("a"), definition("b")],
            &[sample("b"), first],
        );
        let runtime = items[1].runtime.as_ref().expect("b has a sample");
        assert_eq!(runtime.bot_id.as_str(), "b");
        assert_eq!(runtime.tree_rss_bytes, Some(128));
        let json = serde_json::to_value(items).unwrap();
        for (index, id, start, rss_at) in [(0, "a", 10, 800), (1, "b", 9, 900)] {
            assert_eq!(json[index]["id"], id);
            let runtime = &json[index]["runtime"];
            assert_eq!(runtime["bot_id"], id);
            assert_eq!(runtime["generation"]["pid"], 7);
            assert_eq!(runtime["generation"]["start_time_unix_seconds"], start);
            assert_eq!(runtime["tree_rss_sampled_at_unix_ms"], rss_at);
            assert_eq!(
                runtime["rss_accounting"]["process_tree_sum"]["shared_memory_may_be_counted_multiple_times"],
                true
            );
        }
    }

    #[test]
    fn attach_runtime_ignores_unregistered_samples() {
        let items = attach_runtime(vec![definition("a")], &[sample("ghost")]);
        assert!(items[0].runtime.is_none());
    }
}
