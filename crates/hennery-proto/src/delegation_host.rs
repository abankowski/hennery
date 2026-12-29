//! Host-authored catalog and configuration evidence for delegated prompts.

use crate::frames::{ConfigValue, SessionConfig};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct PromptFence {
    #[ts(type = "number")]
    pub attach_generation: u64,
    #[ts(type = "number")]
    pub config_revision: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum ConfigCompleteness {
    Complete,
    Partial,
    Unknown,
}

/// Result of this attachment's own model selection. The observed value is
/// `ConfigEvidence.actual.model`; this never supplies catalogue-wide aliases.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct ModelRequestEvidence {
    pub requested: String,
    pub confirmed: bool,
    pub explicit_switch: bool,
}

/// Version-bearing selectors are pinned across attachments. Bare family
/// selectors and `default` continue to follow the adapter's existing policy.
pub fn is_model_pin(model: &str) -> bool {
    model
        .split(['-', '.'])
        .any(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct ConfigEvidence {
    #[ts(type = "number")]
    pub attach_generation: u64,
    #[ts(type = "number")]
    pub config_revision: u64,
    pub completeness: ConfigCompleteness,
    pub actual: SessionConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model_request: Option<ModelRequestEvidence>,
}

impl ConfigEvidence {
    pub fn confirms_model(&self, requested: &str) -> bool {
        if let Some(selection) = &self.model_request
            && selection.requested == requested
        {
            return selection.confirmed && self.actual.model.is_some();
        }
        self.actual.model.as_deref() == Some(requested)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum CatalogFreshness {
    Fresh,
    /// Persisted operator preview; never live delegation evidence.
    Cached,
    Stale,
    Unknown,
}

/// Profile-owned security axes and their baseline values for operator warnings. `mode`
/// means `SessionConfig.mode`; other keys name `SessionConfig.axes` entries.
/// Evidence must confirm these axes were applied; baseline values never narrow delegation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct SecurityClassification {
    pub known: bool,
    pub axes: BTreeMap<String, Vec<ConfigValue>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct HostCatalog {
    pub agent: String,
    /// Opaque digest of the configured adapter command/environment and security profile.
    pub adapter_revision: String,
    #[ts(type = "unknown[]")]
    pub config_options: Vec<Value>,
    /// Adapter values before hennery switches. Empty when no baseline is known.
    pub defaults: SessionConfig,
    pub security: SecurityClassification,
    pub freshness: CatalogFreshness,
    /// Collector observation time (Unix seconds), absent for a live host reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, type = "number")]
    pub saved_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct CatalogIdentity {
    pub adapter_revision: String,
    pub security: SecurityClassification,
    /// Only an operator's new attachment carries session/new's pre-switch values.
    /// Resume, restart and delegated attachments must leave this absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_defaults: Option<SessionConfig>,
}

/// Host-owned adapter identity for cross-runtime permission-mode inheritance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeProfile {
    Claude,
    Codex,
    ClaudeOwnCli,
    Generic,
    /// A newer host profile is unverified here and never maps permission modes.
    #[serde(other)]
    Unknown,
}
