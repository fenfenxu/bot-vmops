//! Bot adapter contracts and persistent Bot configuration.

pub mod adapters;
pub mod catalog;
pub mod config;
pub mod diagnose;
pub mod process;

pub use config::{
    AdapterCapabilities, BotConfigError, BotDefinition, BotId, BotMatchConditions, BotRegistry,
    CapabilityStatus,
};

/// A Bot adapter declares its stable kind and every capability it supports.
///
/// Implementations expose capability metadata only. Process control or arbitrary
/// command execution is deliberately outside this contract.
pub trait BotAdapter: Send + Sync {
    fn kind(&self) -> &'static str;
    fn capabilities(&self) -> AdapterCapabilities;
}
