//! Bounded, normalized runtime observations. These are not billing receipts.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub enum CacheRetention {
    #[default]
    #[serde(rename = "inherit")]
    Inherit,
    #[serde(rename = "5m")]
    FiveMinutes,
    #[serde(rename = "1h")]
    OneHour,
}

impl CacheRetention {
    pub fn is_inherit(&self) -> bool {
        *self == Self::Inherit
    }
    pub fn env_value(self) -> Option<&'static str> {
        match self {
            Self::Inherit => None,
            Self::FiveMinutes => Some("5m"),
            Self::OneHour => Some("1h"),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct TokenUsage {
    #[ts(type = "number")]
    pub input_tokens: u64,
    #[ts(type = "number")]
    pub output_tokens: u64,
    #[ts(type = "number")]
    pub total_tokens: u64,
    #[ts(type = "number | null")]
    pub cache_read_tokens: Option<u64>,
    #[ts(type = "number | null")]
    pub cache_write_tokens: Option<u64>,
}

impl TokenUsage {
    pub const MAX: u64 = 9_007_199_254_740_991;
    pub fn valid(&self) -> bool {
        let parts = [
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens.unwrap_or(0),
            self.cache_write_tokens.unwrap_or(0),
        ];
        self.total_tokens <= Self::MAX
            && parts
                .into_iter()
                .try_fold(0u64, u64::checked_add)
                .is_some_and(|n| n <= self.total_tokens)
    }
    /// Unknown cache categories stay unknown across aggregation.
    pub fn add(&mut self, other: &Self) -> bool {
        let exact = self
            .total_tokens
            .checked_add(other.total_tokens)
            .is_some_and(|n| n <= Self::MAX);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens).min(Self::MAX);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens).min(Self::MAX);
        self.total_tokens = self.total_tokens.saturating_add(other.total_tokens).min(Self::MAX);
        self.cache_read_tokens = self
            .cache_read_tokens
            .zip(other.cache_read_tokens)
            .map(|(a, b)| a.saturating_add(b).min(Self::MAX));
        self.cache_write_tokens = self
            .cache_write_tokens
            .zip(other.cache_write_tokens)
            .map(|(a, b)| a.saturating_add(b).min(Self::MAX));
        exact
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct ModelUsage {
    pub model: String,
    pub tokens: TokenUsage,
}

/// How far a turn's count can be trusted (usage marks, 2026-12-27).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum Precision {
    /// The adapter's summary of the whole turn.
    #[default]
    Exact,
    /// Summed from the adapter's per-call reports; the turn had no summary.
    Approximate,
    /// The adapter's own summary, which it says covers only part of the turn.
    Incomplete,
}
impl Precision {
    pub fn is_exact(&self) -> bool {
        *self == Self::Exact
    }
}

/// Turns under one precision mark, and what they add to the total.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct TurnsSubtotal {
    #[ts(type = "number")]
    pub turns: u64,
    pub tokens: TokenUsage,
}
impl TurnsSubtotal {
    /// One more turn under this mark.
    pub fn add(&mut self, tokens: &TokenUsage) {
        if self.turns == 0 {
            self.tokens = tokens.clone();
        } else {
            self.tokens.add(tokens);
        }
        self.turns = self.turns.saturating_add(1).min(TokenUsage::MAX);
    }
    pub fn add_all(&mut self, other: &Self) {
        if other.turns == 0 {
            return;
        }
        if self.turns == 0 {
            self.tokens = other.tokens.clone();
        } else {
            self.tokens.add(&other.tokens);
        }
        self.turns = self.turns.saturating_add(other.turns).min(TokenUsage::MAX);
    }
}

/// What the runtime priced one turn or run at (Grok's `costUsdTicks`): its
/// own valuation, not a bill. `partial` is the runtime's own word that the
/// price covers only part of the work.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct TurnCost {
    pub amount: f64,
    pub currency: String,
    pub partial: bool,
}
impl TurnCost {
    pub fn valid(&self) -> bool {
        self.amount.is_finite()
            && (0.0..=1e12).contains(&self.amount)
            && self.currency.len() == 3
            && self.currency.bytes().all(|b| b.is_ascii_uppercase())
    }
}

fn models_valid(models: &[ModelUsage]) -> bool {
    models.len() <= 32
        && models
            .iter()
            .all(|m| !m.model.is_empty() && m.model.len() <= 128 && m.tokens.valid())
        && models
            .iter()
            .map(|m| &m.model)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            == models.len()
}

/// One run of a Grok session reported outside a prompt's response: a
/// subagent's turn or the root's wake after one (`turn_completed.usage`,
/// Grok usage design 2026-12-27). Carried in a `grok_background_tasks` row
/// as `usage`; the collector takes the numbers, never the row's text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct RunUsage {
    pub tokens: TokenUsage,
    #[serde(default)]
    pub models: Vec<ModelUsage>,
    /// Model calls in the run, at least one.
    #[ts(type = "number")]
    pub calls: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost: Option<TurnCost>,
    #[serde(default, skip_serializing_if = "Precision::is_exact")]
    pub precision: Precision,
}
impl RunUsage {
    pub fn valid(&self) -> bool {
        self.tokens.valid()
            && models_valid(&self.models)
            && (1..=TokenUsage::MAX).contains(&self.calls)
            && self.cost.as_ref().is_none_or(TurnCost::valid)
    }
}

/// Model calls of a turn's native subagents, as the `token_usage` updates
/// on their own ACP v2 sessions report them (codex-acp 2.18.0,
/// claude-agent-acp 0.120.1). A call without tokens is never reported, so
/// `calls` is at least one wherever this appears.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct SubagentCalls {
    #[ts(type = "number")]
    pub calls: u64,
    pub tokens: TokenUsage,
}
impl SubagentCalls {
    /// One more call. False when the sum passed the wire limit. The first
    /// call's cache counts are kept as they are, known or not.
    pub fn add(&mut self, tokens: &TokenUsage) -> bool {
        let exact = if self.calls == 0 {
            self.tokens = tokens.clone();
            true
        } else {
            self.tokens.add(tokens)
        };
        self.calls = self.calls.saturating_add(1).min(TokenUsage::MAX);
        exact
    }
    pub fn add_all(&mut self, other: &Self) -> bool {
        if other.calls == 0 {
            return true;
        }
        let exact = if self.calls == 0 {
            self.tokens = other.tokens.clone();
            true
        } else {
            self.tokens.add(&other.tokens)
        };
        self.calls = self.calls.saturating_add(other.calls).min(TokenUsage::MAX);
        exact
    }
    pub fn valid(&self) -> bool {
        (1..=TokenUsage::MAX).contains(&self.calls) && self.tokens.valid()
    }
}

/// How a turn's subagent calls relate to the turn's own numbers, read from
/// the idle's shape at the turn's end (subagent usage design, 2026-12-26).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum SubagentCounted {
    /// In neither `tokens` nor `models`: the rows add up to the count
    /// exactly (Codex: one row equal to `token_count`).
    Apart,
    /// Already in the `models` rows, which exceed the count by at least the
    /// calls (Claude: `result.modelUsage` counts its subagents).
    Within,
    /// The shape does not say: no rows, no count, rows exceeding the count
    /// by less than the calls, or calls carried from before the turn.
    Unknown,
}

/// A turn's subagent calls and how they relate to its count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct SubagentUsage {
    #[ts(type = "number")]
    pub calls: u64,
    pub tokens: TokenUsage,
    pub counted: SubagentCounted,
}
impl SubagentUsage {
    pub fn valid(&self) -> bool {
        (1..=TokenUsage::MAX).contains(&self.calls) && self.tokens.valid()
    }
}

/// A session's (or family's) subagent calls: everything reported, and by
/// how it relates to the counts. `pending` are the calls reported after
/// the last turn ended, which the next turn to end takes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct SubagentTotals {
    #[ts(type = "number")]
    pub calls: u64,
    /// Turns with any subagent call.
    #[ts(type = "number")]
    pub turns: u64,
    pub tokens: TokenUsage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub apart: Option<SubagentCalls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub within: Option<SubagentCalls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unknown: Option<SubagentCalls>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pending: Option<SubagentCalls>,
}
impl SubagentTotals {
    /// A turn's calls under `counted`, or none of a turn (pending).
    pub fn of(sum: &SubagentCalls, counted: Option<SubagentCounted>) -> Self {
        let mut totals = Self {
            calls: sum.calls,
            turns: u64::from(counted.is_some()),
            tokens: sum.tokens.clone(),
            ..Default::default()
        };
        *match counted {
            Some(SubagentCounted::Apart) => &mut totals.apart,
            Some(SubagentCounted::Within) => &mut totals.within,
            Some(SubagentCounted::Unknown) => &mut totals.unknown,
            None => &mut totals.pending,
        } = Some(sum.clone());
        totals
    }
    /// Another session's, or another turn's, calls into this total.
    pub fn add_all(&mut self, other: &Self) {
        if other.calls == 0 {
            return;
        }
        if self.calls == 0 {
            self.tokens = other.tokens.clone();
        } else {
            self.tokens.add(&other.tokens);
        }
        self.calls = self.calls.saturating_add(other.calls).min(TokenUsage::MAX);
        self.turns = self.turns.saturating_add(other.turns).min(TokenUsage::MAX);
        for (into, from) in [
            (&mut self.apart, &other.apart),
            (&mut self.within, &other.within),
            (&mut self.unknown, &other.unknown),
            (&mut self.pending, &other.pending),
        ] {
            if let Some(from) = from {
                into.get_or_insert_with(Default::default).add_all(from);
            }
        }
    }
}

/// An ACP v2 `token_usage.usage` as a `TokenUsage`. Both adapters count the
/// cache inside `inputTokens` (claude-agent-acp `acpUsage` adds the two
/// cache counts to it; codex-acp `toAcpUsage` requires `totalTokens ==
/// inputTokens + outputTokens`), so the cache is taken out of the input.
/// None for a shape that does not fit: never zero. `model` and
/// `thoughtTokens` are not read.
pub fn subagent_call(usage: &Value) -> Option<TokenUsage> {
    let count = |key: &str| usage.get(key)?.as_u64().filter(|n| *n <= TokenUsage::MAX);
    let cache = |key: &str| match usage.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(_) => count(key).map(Some),
    };
    let total = count("totalTokens")?;
    let input = count("inputTokens")?;
    let output = count("outputTokens")?;
    if total == 0 || input.checked_add(output)? != total {
        return None;
    }
    let cache_read = cache("cachedReadTokens")?;
    let cache_write = cache("cachedWriteTokens")?;
    let cached = cache_read.unwrap_or(0).checked_add(cache_write.unwrap_or(0))?;
    let tokens = TokenUsage {
        input_tokens: input.checked_sub(cached)?,
        output_tokens: output,
        total_tokens: total,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
    };
    tokens.valid().then_some(tokens)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct TurnUsage {
    /// Adapter profile, not an asserted billing identity; `grok` when the
    /// adapter advertised `grokShell` and the count is its `_meta.usage`.
    pub source: String,
    pub tokens: TokenUsage,
    pub models: Vec<ModelUsage>,
    /// The turn's subagent calls, when any were reported (ACP v2).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subagents: Option<SubagentUsage>,
    /// How far the count can be trusted; exact unless the adapter said
    /// otherwise.
    #[serde(default, skip_serializing_if = "Precision::is_exact")]
    pub precision: Precision,
    /// The runtime's own price for the turn, when it gave one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cost: Option<TurnCost>,
}
impl TurnUsage {
    pub fn valid(&self) -> bool {
        matches!(self.source.as_str(), "claude" | "codex" | "acp" | "grok")
            && self.tokens.valid()
            && self.subagents.as_ref().is_none_or(SubagentUsage::valid)
            && self.cost.as_ref().is_none_or(TurnCost::valid)
            && models_valid(&self.models)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct ContextUsage {
    #[ts(type = "number")]
    pub used: u64,
    #[ts(type = "number")]
    pub size: u64,
    pub observed_at: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct ReportedCost {
    pub amount: f64,
    pub currency: String,
    pub observed_at: String,
    /// A runtime's cumulative reading; whole-session coverage is not promised.
    pub partial: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct UsageTurn {
    pub turn_id: String,
    pub outcome: String,
    pub observed_at: String,
    pub usage: Option<TurnUsage>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct UsageTotals {
    pub tokens: Option<TokenUsage>,
    pub models: Vec<ModelUsage>,
    #[ts(type = "number")]
    pub turns: u64,
    #[ts(type = "number")]
    pub reported_turns: u64,
    pub since: Option<String>,
    pub cost: Option<ReportedCost>,
    pub partial: bool,
    /// Subagent calls, when any were reported; not in `tokens` or `models`
    /// when `apart`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub subagents: Option<SubagentTotals>,
    /// The adapter has reported model calls one by one (ACP v2
    /// `token_usage`, root or subagent). False: no `subagents` means
    /// unknown, not none.
    #[serde(default)]
    pub reports_calls: bool,
    /// Turns in `tokens` whose count was summed from per-call reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub approximate: Option<TurnsSubtotal>,
    /// Turns in `tokens` whose adapter said the count covers only part of
    /// the turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub incomplete: Option<TurnsSubtotal>,
    /// Runs the agent made on its own after a subagent woke it (Grok),
    /// counted in `tokens` and `models` but in no turn.
    #[serde(default)]
    #[ts(type = "number")]
    pub wakes: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct FamilyUsage {
    pub totals: UsageTotals,
    pub sessions: usize,
    pub reporting_sessions: usize,
    pub cost_reporting_sessions: usize,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct RetentionState {
    pub supported: bool,
    pub requested: CacheRetention,
    pub attached_request: Option<CacheRetention>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct SessionUsage {
    pub session_id: String,
    pub source: String,
    pub context: Option<ContextUsage>,
    pub last_turn: Option<UsageTurn>,
    pub session: UsageTotals,
    pub family: FamilyUsage,
    pub retention: RetentionState,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct SetCacheRetention {
    pub requested: CacheRetention,
}

/// The longest label, id, unit or time a quota report keeps.
pub const QUOTA_TEXT_MAX_BYTES: usize = 256;
/// The most pools a report keeps, and the most meters a pool keeps.
pub const QUOTA_MAX_POOLS: usize = 16;

/// The account an adapter's traffic bills, from the agent's `auth/status`
/// (ACP unstable; redesign 2026-12 §8). The host sends what the adapter
/// said; nothing here is verified by the collector beyond its shape.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct AgentAccount {
    /// The adapter's own name for the account, e.g. "Claude Max" or
    /// "ChatGPT Plus".
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub organization: Option<String>,
    /// The raw plan name when the adapter gives one (`max`, `team`, `plus`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub plan: Option<String>,
}

/// One window or balance of a quota pool (ACP unstable `QuotaMeter`).
/// Numbers are the adapter's; `used_percent` is a whole or tenth percent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct QuotaMeter {
    pub meter_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | undefined", optional)]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | undefined", optional)]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | undefined", optional)]
    pub limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | undefined", optional)]
    pub remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub unit: Option<String>,
    /// An ISO 8601 duration, e.g. `PT5H` or `P7D`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub window: Option<String>,
    /// RFC 3339.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub resets_at: Option<String>,
    /// `ok`, `warning`, `exceeded`, or a word this version does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub status: Option<String>,
}

/// A limit the account shares across its sessions (ACP unstable
/// `QuotaPool`): a plan's windows, a model's weekly window, credits.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct QuotaPool {
    pub pool_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub label: Option<String>,
    /// `available`, `exhausted`, `unavailable`, or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub state: Option<String>,
    #[serde(default)]
    pub meters: Vec<QuotaMeter>,
}

/// What a session's adapter last said about its account and its limits
/// (redesign 2026-12 §8, §11.8): the whole snapshot each time, so the
/// collector keeps the latest per session and nothing is merged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct QuotaReport {
    /// Absent while the adapter has not answered `auth/status`, or is not
    /// signed in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "AgentAccount | undefined", optional)]
    pub account: Option<AgentAccount>,
    /// Empty until the adapter has read a limit; a Claude adapter has none
    /// before its first turn.
    #[serde(default)]
    pub pools: Vec<QuotaPool>,
    /// When the host took this snapshot, RFC 3339.
    pub observed_at: String,
}

fn text_ok(text: &str) -> bool {
    !text.is_empty() && text.len() <= QUOTA_TEXT_MAX_BYTES && !text.chars().any(char::is_control)
}
fn opt_text_ok(text: Option<&String>) -> bool {
    text.is_none_or(|t| text_ok(t))
}
fn number_ok(n: Option<f64>) -> bool {
    n.is_none_or(|n| n.is_finite() && n >= 0.0)
}

impl AgentAccount {
    pub fn valid(&self) -> bool {
        text_ok(&self.label)
            && opt_text_ok(self.email.as_ref())
            && opt_text_ok(self.organization.as_ref())
            && opt_text_ok(self.plan.as_ref())
    }
}
impl QuotaMeter {
    pub fn valid(&self) -> bool {
        text_ok(&self.meter_id)
            && opt_text_ok(self.label.as_ref())
            && opt_text_ok(self.unit.as_ref())
            && opt_text_ok(self.window.as_ref())
            && opt_text_ok(self.resets_at.as_ref())
            && opt_text_ok(self.status.as_ref())
            && number_ok(self.used_percent)
            && number_ok(self.used)
            && number_ok(self.limit)
            && number_ok(self.remaining)
    }
}
impl QuotaPool {
    pub fn valid(&self) -> bool {
        text_ok(&self.pool_id)
            && opt_text_ok(self.label.as_ref())
            && opt_text_ok(self.state.as_ref())
            && self.meters.len() <= QUOTA_MAX_POOLS
            && self.meters.iter().all(QuotaMeter::valid)
            && self
                .meters
                .iter()
                .map(|m| &m.meter_id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.meters.len()
    }
}
impl QuotaReport {
    /// Bounded and well-formed: the collector stores a report that is, and
    /// drops one that is not.
    pub fn valid(&self) -> bool {
        self.account.as_ref().is_none_or(AgentAccount::valid)
            && text_ok(&self.observed_at)
            && self.pools.len() <= QUOTA_MAX_POOLS
            && self.pools.iter().all(QuotaPool::valid)
            && self
                .pools
                .iter()
                .map(|p| &p.pool_id)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.pools.len()
    }
}

/// A hat that uses an account, on which hosts (redesign 2026-12 §8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct AccountHat {
    pub hat_id: String,
    pub host_ids: Vec<String>,
}

/// One account of one agent, as `GET /api/usage/accounts` lists it: the
/// latest report of the sessions that bill it, and the hats that use it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct AccountUsage {
    /// `<agent>:<key>`; the key is the lowercased email, else the label.
    pub id: String,
    /// The adapter profile: `claude`, `codex`.
    pub agent: String,
    pub account: AgentAccount,
    pub pools: Vec<QuotaPool>,
    /// When the latest report was taken, RFC 3339.
    pub reported_at: String,
    pub hats: Vec<AccountHat>,
}

/// Which account a hat's sessions of one agent use on one host (redesign
/// 2026-12 §8): the newer of the host's own reading (usage on demand) and
/// the latest session of that hat, host and agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct HatAccount {
    pub hat_id: String,
    pub host_id: String,
    pub agent: String,
    /// An `AccountUsage.id`; absent when the reading named no account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub account_id: Option<String>,
    /// The session whose report this is; absent for the host's own reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub session_id: Option<String>,
    /// When it was reported, RFC 3339; absent when it never was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub observed_at: Option<String>,
}

/// How one host's reading of one agent went (`POST
/// /api/usage/accounts/refresh`, usage on demand).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(rename_all = "snake_case")]
pub enum QuotaReadOutcome {
    /// A new reading was stored.
    Read,
    /// Not read: the last reading is younger than asked, or than the
    /// minimum interval between reads.
    Fresh,
    /// The adapter reports no limits; nothing to read, nothing to show.
    Unsupported,
    /// The read failed (`code`); the last reading, if any, stands.
    Failed,
}

/// One host's reading of one agent, as a refresh answers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
pub struct QuotaRead {
    pub host_id: String,
    pub agent: String,
    pub outcome: QuotaReadOutcome,
    /// Why it failed: `timeout`, `host_offline`, `busy`, `empty`,
    /// `adapter_failed`, `unknown_agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "string | undefined", optional)]
    pub code: Option<String>,
}

/// `POST /api/usage/accounts/refresh`: read every host's agents whose
/// newest reading is older than `max_age_secs`; every one when absent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema, TS)]
#[serde(deny_unknown_fields)]
pub struct RefreshUsageRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(type = "number | undefined", optional)]
    pub max_age_secs: Option<u64>,
}

/// `GET /api/usage/accounts` and `POST /api/usage/accounts/refresh`
/// (redesign 2026-12 §11.8; usage on demand).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, TS)]
pub struct UsageAccounts {
    pub accounts: Vec<AccountUsage>,
    pub hats: Vec<HatAccount>,
    /// Hosts whose version reports no account limits (no `unstable_quota`
    /// capability), by id.
    pub hosts_without_quota: Vec<String>,
    pub generated_at: String,
    /// What a refresh read, host by host and agent by agent; empty for a
    /// plain read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(type = "QuotaRead[] | undefined", optional)]
    pub reads: Vec<QuotaRead>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aggregation_preserves_unknown_categories_and_marks_wire_limit_overflow() {
        let mut total = TokenUsage {
            input_tokens: TokenUsage::MAX,
            total_tokens: TokenUsage::MAX,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            ..Default::default()
        };
        let next = TokenUsage {
            input_tokens: 1,
            total_tokens: 1,
            cache_read_tokens: None,
            cache_write_tokens: Some(0),
            ..Default::default()
        };
        assert!(!total.add(&next));
        assert_eq!(total.total_tokens, TokenUsage::MAX);
        assert_eq!(total.cache_read_tokens, None);
        assert_eq!(total.cache_write_tokens, Some(0));
    }

    #[test]
    fn inconsistent_counts_and_duplicate_model_rows_are_rejected() {
        let tokens = TokenUsage {
            input_tokens: 10,
            total_tokens: 9,
            ..Default::default()
        };
        assert!(!tokens.valid());
        let row = ModelUsage {
            model: "model".into(),
            tokens: TokenUsage::default(),
        };
        let report = TurnUsage {
            source: "claude".into(),
            tokens: TokenUsage::default(),
            models: vec![row.clone(), row],
            subagents: None,
            precision: Default::default(),
            cost: None,
        };
        assert!(!report.valid());
    }

    /// codex-acp 2.18.0 and claude-agent-acp 0.120.1 both count the cache
    /// inside a `token_usage`'s `inputTokens`; the call fits `TokenUsage`
    /// once it is taken out. A shape that does not fit is none, not zero.
    #[test]
    fn a_token_usage_call_takes_the_cache_out_of_its_input() {
        let codex = json!({"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":4000,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0});
        assert_eq!(
            subagent_call(&codex),
            Some(TokenUsage {
                input_tokens: 900,
                output_tokens: 100,
                total_tokens: 5000,
                cache_read_tokens: Some(4000),
                cache_write_tokens: Some(0),
            })
        );
        let claude = json!({"totalTokens":1500,"inputTokens":1400,"outputTokens":100,"cachedReadTokens":1000,"cachedWriteTokens":200,"thoughtTokens":10});
        let call = subagent_call(&claude).unwrap();
        assert_eq!((call.input_tokens, call.cache_write_tokens), (200, Some(200)));
        let bare = subagent_call(&json!({"totalTokens":5000,"inputTokens":4900,"outputTokens":100})).unwrap();
        assert_eq!(
            (bare.input_tokens, bare.cache_read_tokens, bare.cache_write_tokens),
            (4900, None, None)
        );
        for shape in [
            json!({"totalTokens":5001,"inputTokens":4900,"outputTokens":100}),
            json!({"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":4901,"outputTokens":100}),
            json!({"totalTokens":0,"inputTokens":0,"outputTokens":0}),
            json!({"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":"many","outputTokens":100}),
            json!({"totalTokens":5000,"inputTokens":-4900,"outputTokens":100}),
            json!({}),
        ] {
            assert_eq!(subagent_call(&shape), None, "{shape}");
        }
        let mut sum = SubagentCalls::default();
        assert!(sum.add(&call) && sum.add(&bare));
        assert_eq!(
            (sum.calls, sum.tokens.total_tokens, sum.tokens.cache_read_tokens),
            (2, 6500, None)
        );
        assert!(sum.valid() && !SubagentCalls::default().valid());
    }

    #[test]
    fn a_quota_report_is_bounded_and_its_ids_are_distinct() {
        let meter = QuotaMeter {
            meter_id: "five_hour".into(),
            used_percent: Some(62.5),
            ..Default::default()
        };
        let pool = QuotaPool {
            pool_id: "plan".into(),
            meters: vec![meter.clone()],
            ..Default::default()
        };
        let report = QuotaReport {
            account: Some(AgentAccount {
                label: "Claude Max".into(),
                ..Default::default()
            }),
            pools: vec![pool.clone()],
            observed_at: "2026-12-22T10:00:00Z".into(),
        };
        assert!(report.valid());
        let twice = QuotaReport {
            pools: vec![pool.clone(), pool.clone()],
            ..report.clone()
        };
        assert!(!twice.valid());
        let nan = QuotaReport {
            pools: vec![QuotaPool {
                meters: vec![QuotaMeter {
                    used_percent: Some(f64::NAN),
                    ..meter.clone()
                }],
                ..pool.clone()
            }],
            ..report.clone()
        };
        assert!(!nan.valid());
        let long = QuotaReport {
            account: Some(AgentAccount {
                label: "x".repeat(QUOTA_TEXT_MAX_BYTES + 1),
                ..Default::default()
            }),
            ..report.clone()
        };
        assert!(!long.valid());
        let many = QuotaReport {
            pools: (0..=QUOTA_MAX_POOLS)
                .map(|i| QuotaPool {
                    pool_id: format!("p{i}"),
                    ..Default::default()
                })
                .collect(),
            ..report
        };
        assert!(!many.valid());
    }

    /// A Grok turn is a valid source with its runtime's price; the price
    /// and the mark are bounded like the counts.
    #[test]
    fn a_grok_turn_is_a_valid_source_with_a_cost() {
        let mut turn = TurnUsage {
            source: "grok".into(),
            tokens: TokenUsage {
                input_tokens: 10_802,
                output_tokens: 406,
                total_tokens: 72_136,
                cache_read_tokens: Some(60_928),
                cache_write_tokens: Some(0),
            },
            models: vec![],
            subagents: None,
            precision: Precision::Incomplete,
            cost: Some(TurnCost {
                amount: 0.054_504,
                currency: "USD".into(),
                partial: false,
            }),
        };
        assert!(turn.valid());
        let wire = serde_json::to_value(&turn).unwrap();
        assert_eq!(wire["precision"], "incomplete");
        assert_eq!(wire["cost"]["amount"], 0.054_504);
        turn.precision = Precision::Exact;
        let wire = serde_json::to_value(&turn).unwrap();
        assert!(
            wire.get("precision").is_none(),
            "exact is the default and stays off the wire"
        );
        let old: TurnUsage =
            serde_json::from_value(json!({"source":"codex","tokens":turn.tokens,"models":[]})).unwrap();
        assert_eq!(old.precision, Precision::Exact);
        assert!(old.cost.is_none());
        turn.cost = Some(TurnCost {
            amount: -1.0,
            currency: "USD".into(),
            partial: false,
        });
        assert!(!turn.valid());
        turn.cost = Some(TurnCost {
            amount: 1.0,
            currency: "usd".into(),
            partial: false,
        });
        assert!(!turn.valid());
        turn.cost = None;
        turn.source = "gemini".into();
        assert!(!turn.valid());
    }

    #[test]
    fn a_run_usage_needs_a_call_and_a_bounded_cost() {
        let tokens = TokenUsage {
            input_tokens: 10_016,
            output_tokens: 93,
            total_tokens: 23_421,
            cache_read_tokens: Some(13_312),
            cache_write_tokens: Some(0),
        };
        let run = RunUsage {
            tokens: tokens.clone(),
            models: vec![ModelUsage {
                model: "grok-4.7-build".into(),
                tokens: tokens.clone(),
            }],
            calls: 2,
            cost: None,
            precision: Precision::Exact,
        };
        assert!(run.valid());
        let wire = serde_json::to_value(&run).unwrap();
        assert!(wire.get("cost").is_none() && wire.get("precision").is_none());
        let back: RunUsage = serde_json::from_value(json!({"tokens":tokens,"calls":1})).unwrap();
        assert!(back.valid() && back.models.is_empty());
        assert!(
            !RunUsage {
                calls: 0,
                ..run.clone()
            }
            .valid()
        );
        assert!(
            !RunUsage {
                cost: Some(TurnCost {
                    amount: f64::NAN,
                    currency: "USD".into(),
                    partial: true
                }),
                ..run.clone()
            }
            .valid()
        );
        let mut subtotal = TurnsSubtotal::default();
        subtotal.add(&tokens);
        subtotal.add(&tokens);
        assert_eq!((subtotal.turns, subtotal.tokens.total_tokens), (2, 46_842));
        let totals: UsageTotals = serde_json::from_value(
            json!({"tokens":null,"models":[],"turns":0,"reported_turns":0,"since":null,"cost":null,"partial":false}),
        )
        .unwrap();
        assert!(totals.incomplete.is_none() && totals.approximate.is_none() && totals.wakes == 0);
    }
}
