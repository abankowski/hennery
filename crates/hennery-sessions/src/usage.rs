//! Durable usage observations. No prices, cache-residency guesses or invoice inference.
use crate::store::Store;
use anyhow::Result;
use hennery_proto::{frames::Indexed, usage::*};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// What `sessions.usage_totals` holds: the totals as the API shows them,
/// and the subagent calls staged for the turn that has not ended yet
/// (subagent usage design, 2026-12-26). Serde defaults read a row from
/// before the staging; an older collector ignores it.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct StoredTotals {
    #[serde(flatten)]
    pub(crate) totals: UsageTotals,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    staging: Option<Staging>,
    /// The runtime's own prices summed over the turns and runs that gave
    /// one (Grok's `costUsdTicks`); shown when no cumulative reading
    /// (`usage_update`) exists. `partial` once any of them said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cost_sum: Option<ReportedCost>,
    /// A turn or run that was counted gave no price: the sum is partial.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cost_missing: bool,
    /// What the wakes added to `tokens` and `models`: not in any turn row,
    /// so a rebuild of the totals from the rows adds this back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    wake_sum: Option<WakeSum>,
    /// Fields this collector does not know (a newer collector's, kept after
    /// a downgrade): read and written back as they are, never trimmed.
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
struct WakeSum {
    tokens: TokenUsage,
    #[serde(default)]
    models: Vec<ModelUsage>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
struct Staging {
    /// The open turn's calls, by the turn the host stamped on them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    turn: Option<StagedTurn>,
    /// Calls reported with no open turn: the next turn to end takes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<SubagentCalls>,
    /// Grok: the turn each background subagent was spawned in (none
    /// between turns), by its child session id, while it runs.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    started: BTreeMap<String, Option<String>>,
}
#[derive(Debug, Serialize, Deserialize)]
struct StagedTurn {
    turn_id: String,
    sum: SubagentCalls,
    /// Grok: a run of a subagent spawned in another turn, or unknown, is in
    /// the sum; the turn's count may or may not hold it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mixed: bool,
    /// The root session's own calls in the turn: the turn's approximate
    /// count, should its idle give none (turns without a summary,
    /// 2026-12-27).
    #[serde(default, skip_serializing_if = "no_calls")]
    root: SubagentCalls,
    /// The root's idle carried a summary (`usage` or a quota count): the
    /// turn is then never approximated.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    summary: bool,
}
fn no_calls(calls: &SubagentCalls) -> bool {
    calls.calls == 0
}
impl Staging {
    fn is_empty(&self) -> bool {
        self.turn.is_none() && self.pending.is_none() && self.started.is_empty()
    }
}
/// The most subagents a Grok session is remembered to have running.
const STARTED_MAX: usize = 64;

pub(crate) fn stored_in(conn: &Connection, owner: &str, id: &str) -> Result<StoredTotals> {
    let raw: Option<String> = conn.query_row(
        "SELECT usage_totals FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    Ok(raw
        .map(|s| serde_json::from_str(&s))
        .transpose()?
        .unwrap_or_else(empty_stored))
}
fn empty_stored() -> StoredTotals {
    StoredTotals {
        totals: empty_totals(),
        staging: None,
        cost_sum: None,
        cost_missing: false,
        wake_sum: None,
        extra: BTreeMap::new(),
    }
}
pub(crate) fn write_stored(conn: &Connection, owner: &str, id: &str, stored: &StoredTotals) -> Result<()> {
    conn.execute(
        "UPDATE sessions SET usage_totals=?3 WHERE owner_id = ?1 AND id=?2",
        params![owner, id, serde_json::to_string(stored)?],
    )?;
    Ok(())
}

pub(crate) fn retention_in(conn: &Connection, owner: &str, id: &str) -> Result<CacheRetention> {
    let value: String = conn.query_row(
        "SELECT cache_retention FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    Ok(serde_json::from_value(Value::String(value))?)
}

fn empty_totals() -> UsageTotals {
    UsageTotals {
        tokens: None,
        models: vec![],
        turns: 0,
        reported_turns: 0,
        since: None,
        cost: None,
        partial: false,
        subagents: None,
        reports_calls: false,
        approximate: None,
        incomplete: None,
        wakes: 0,
    }
}
fn add_tokens(total: &mut Option<TokenUsage>, tokens: &TokenUsage) -> bool {
    if let Some(total) = total {
        total.add(tokens)
    } else {
        *total = Some(tokens.clone());
        true
    }
}
fn add_calls(total: &mut Option<SubagentCalls>, calls: &SubagentCalls) {
    total.get_or_insert_with(Default::default).add_all(calls);
}
/// A member's (or a turn's) subagent calls into a total, bucket by bucket.
pub(crate) fn add_subagents(total: &mut Option<SubagentTotals>, part: &SubagentTotals) {
    total.get_or_insert_with(Default::default).add_all(part);
}
fn less(a: u64, b: u64) -> u64 {
    a.saturating_sub(b)
}
/// A turn's calls out of one bucket (saturating; an emptied bucket goes).
fn take_calls(bucket: &mut Option<SubagentCalls>, calls: &SubagentCalls) {
    let Some(have) = bucket else { return };
    have.calls = less(have.calls, calls.calls);
    if have.calls == 0 {
        *bucket = None;
        return;
    }
    let t = &mut have.tokens;
    t.input_tokens = less(t.input_tokens, calls.tokens.input_tokens);
    t.output_tokens = less(t.output_tokens, calls.tokens.output_tokens);
    t.total_tokens = less(t.total_tokens, calls.tokens.total_tokens);
    t.cache_read_tokens = t
        .cache_read_tokens
        .zip(calls.tokens.cache_read_tokens)
        .map(|(a, b)| less(a, b));
    t.cache_write_tokens = t
        .cache_write_tokens
        .zip(calls.tokens.cache_write_tokens)
        .map(|(a, b)| less(a, b));
}
fn bucket(totals: &mut SubagentTotals, how: SubagentCounted) -> &mut Option<SubagentCalls> {
    match how {
        SubagentCounted::Apart => &mut totals.apart,
        SubagentCounted::Within => &mut totals.within,
        SubagentCounted::Unknown => &mut totals.unknown,
    }
}
/// A turn's calls from one bucket of the session's total to another, when
/// a late exact count's shape says differently; the sum is unchanged.
fn move_calls(total: &mut Option<SubagentTotals>, calls: &SubagentCalls, from: SubagentCounted, to: SubagentCounted) {
    let Some(totals) = total else { return };
    take_calls(bucket(totals, from), calls);
    add_calls(bucket(totals, to), calls);
}
/// A turn's or a run's own price into the session's sum (one currency; a
/// second one makes the sum partial and is left out). None is a counted
/// turn without a price: the sum is partial.
fn add_cost(stored: &mut StoredTotals, cost: Option<&TurnCost>, ts: &str) {
    let Some(cost) = cost else {
        stored.cost_missing = true;
        return;
    };
    match &mut stored.cost_sum {
        Some(sum) if sum.currency == cost.currency => {
            sum.amount += cost.amount;
            sum.observed_at = ts.into();
            sum.partial |= cost.partial;
        }
        Some(sum) => sum.partial = true,
        None => {
            stored.cost_sum = Some(ReportedCost {
                amount: cost.amount,
                currency: cost.currency.clone(),
                observed_at: ts.into(),
                partial: cost.partial,
            });
        }
    }
}
/// The totals as the API shows them: the staged calls, not yet a turn's,
/// are pending, so a sum in progress is visible and never lost; the summed
/// prices stand in for a cumulative reading when there is none.
fn shown(stored: StoredTotals) -> UsageTotals {
    let mut totals = stored.totals;
    if let Some(mut sum) = stored.cost_sum {
        sum.partial |= stored.cost_missing;
        totals.cost = Some(sum);
    }
    if let Some(staging) = stored.staging.filter(|s| !s.is_empty()) {
        let mut staged = SubagentCalls::default();
        if let Some(turn) = &staging.turn {
            staged.add_all(&turn.sum);
        }
        if let Some(pending) = &staging.pending {
            staged.add_all(pending);
        }
        if staged.calls > 0 {
            add_subagents(&mut totals.subagents, &SubagentTotals::of(&staged, None));
        }
    }
    totals
}

/// How a turn's subagent calls (`sum`, `carried` when any came from before
/// the turn) relate to its count, by the idle's shape (design §"When the
/// subagents' tokens are outside the shown numbers"). `E` is what the
/// model rows exceed the count by.
pub(crate) fn counted(usage: &TurnUsage, sum: &SubagentCalls, carried: bool, mixed: bool) -> SubagentCounted {
    if usage.source == "grok" {
        // Grok's `_meta.usage` is the turn with the subagents that ended in
        // it (verified live, 2026-12-27): within, unless a run came from a
        // subagent of another turn, from between turns, or Grok itself
        // says the count is incomplete.
        return if carried || mixed || usage.precision == Precision::Incomplete {
            SubagentCounted::Unknown
        } else {
            SubagentCounted::Within
        };
    }
    if usage.models.is_empty() {
        return SubagentCounted::Unknown;
    }
    let rows = usage
        .models
        .iter()
        .map(|m| m.tokens.total_tokens)
        .try_fold(0u64, u64::checked_add);
    match rows.and_then(|rows| rows.checked_sub(usage.tokens.total_tokens)) {
        Some(0) if carried => SubagentCounted::Unknown,
        Some(0) => SubagentCounted::Apart,
        Some(excess) if excess >= sum.tokens.total_tokens => SubagentCounted::Within,
        _ => SubagentCounted::Unknown,
    }
}

/// A `token_usage` update (ACP v2), root's or a subagent's, or the root's
/// idle: the session reports calls from the first `token_usage`; a
/// subagent's call (a `sessionId` other than the root's) is staged for the
/// turn the host stamped on it, or as pending between turns; the root's
/// call is staged for its turn as the turn's approximate count, and one
/// with no open turn belongs to no turn; the root's idle with a summary
/// marks the turn as summarised. One read and, when anything changed, one
/// write of the session row, in the fact's transaction. Replayed history
/// (`early`) is not an update of this attachment.
pub(crate) fn observe_update_in(
    conn: &Connection,
    owner: &str,
    id: &str,
    indexed: &Indexed,
    payload: &Value,
    ts: &str,
) -> Result<()> {
    if indexed.early {
        return Ok(());
    }
    if let Some(update) = payload
        .get("update")
        .filter(|u| u["sessionUpdate"] == "grok_background_tasks")
    {
        return observe_grok_rows_in(conn, owner, id, indexed, update, ts);
    }
    let Some(update) = payload.get("update") else {
        return Ok(());
    };
    let kind = update["sessionUpdate"].as_str().unwrap_or_default();
    let idle = kind == "state_update" && update["state"] == "idle";
    if kind != "token_usage" && !idle {
        return Ok(());
    }
    let root: Option<String> = conn.query_row(
        "SELECT agent_session_id FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    // The recount's rule: an update that names no session, or one before
    // any root is known, is neither the root's nor a child's; skipped,
    // never guessed.
    let Some((session, root)) = payload.get("sessionId").and_then(Value::as_str).zip(root.as_deref()) else {
        return Ok(());
    };
    let child = session != root;
    if idle {
        if child || !idle_has_summary(update) {
            return Ok(());
        }
        let Some(turn) = indexed.turn_id.as_deref() else {
            return Ok(());
        };
        let mut stored = stored_in(conn, owner, id)?;
        let staging = stored.staging.get_or_insert_with(Default::default);
        let staged = staged_turn(staging, turn);
        if !staged.summary {
            staged.summary = true;
            write_stored(conn, owner, id, &stored)?;
        }
        return Ok(());
    }
    let mut stored = stored_in(conn, owner, id)?;
    let mut changed = false;
    if !stored.totals.reports_calls {
        stored.totals.reports_calls = true;
        changed = true;
    }
    if let Some(tokens) = subagent_call(&update["usage"]) {
        match (child, indexed.turn_id.as_deref()) {
            (true, Some(turn)) => {
                let staging = stored.staging.get_or_insert_with(Default::default);
                staged_turn(staging, turn).sum.add(&tokens);
                changed = true;
            }
            (true, None) => {
                let staging = stored.staging.get_or_insert_with(Default::default);
                add_calls(&mut staging.pending, &SubagentCalls { calls: 1, tokens });
                changed = true;
            }
            (false, Some(turn)) => {
                let staging = stored.staging.get_or_insert_with(Default::default);
                staged_turn(staging, turn).root.add(&tokens);
                changed = true;
            }
            // The root's call with no open turn: no turn's count.
            (false, None) => {}
        }
    }
    if changed {
        write_stored(conn, owner, id, &stored)?;
    }
    Ok(())
}

/// Grok's background rows (`grok_background_tasks`, Grok usage design
/// 2026-12-27), of a `grok` session only and never replayed ones: a
/// subagent's `running` row notes the turn it was spawned in; a subagent
/// row with `usage` is a run of it, within the turn it was spawned in and
/// ended in, apart when it ended between turns, of unknown relation when
/// spawned in another turn; a wake row with `usage` is the root's own work
/// after a subagent, in the totals and in no turn, unless a prompt's turn
/// was open, when whether that turn's count holds it is unknown and the
/// totals are partial. Nothing here reports calls one by one.
fn observe_grok_rows_in(
    conn: &Connection,
    owner: &str,
    id: &str,
    indexed: &Indexed,
    update: &Value,
    ts: &str,
) -> Result<()> {
    if update["replay"] == true {
        return Ok(());
    }
    let Some(rows) = update["tasks"].as_array() else {
        return Ok(());
    };
    let agent: String = conn.query_row(
        "SELECT agent FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    if agent != "grok" {
        return Ok(());
    }
    let mut stored = stored_in(conn, owner, id)?;
    let mut changed = false;
    for row in rows {
        let Some(child) = row["id"].as_str().filter(|s| !s.is_empty() && s.len() <= 512) else {
            continue;
        };
        let run = row
            .get("usage")
            .and_then(|u| serde_json::from_value::<RunUsage>(u.clone()).ok())
            .filter(RunUsage::valid);
        match (row["kind"].as_str(), run) {
            (Some("subagent"), None) => {
                let staging = stored.staging.get_or_insert_with(Default::default);
                if row["status"] == "running" {
                    if !staging.started.contains_key(child) {
                        if staging.started.len() >= STARTED_MAX {
                            staging.started.pop_first();
                        }
                        staging.started.insert(child.into(), indexed.turn_id.clone());
                        changed = true;
                    }
                } else if staging.started.remove(child).is_some() {
                    changed = true;
                }
            }
            (Some("subagent"), Some(run)) => {
                let calls = SubagentCalls {
                    calls: run.calls,
                    tokens: run.tokens.clone(),
                };
                match indexed.turn_id.as_deref() {
                    None => {
                        // Ended between turns: in no turn's count.
                        let mut apart = SubagentTotals::of(&calls, Some(SubagentCounted::Apart));
                        apart.turns = 0;
                        add_subagents(&mut stored.totals.subagents, &apart);
                        add_cost(&mut stored, run.cost.as_ref(), ts);
                    }
                    Some(turn) => {
                        let staging = stored.staging.get_or_insert_with(Default::default);
                        let same_turn = staging.started.get(child).is_some_and(|t| t.as_deref() == Some(turn));
                        let staged = staged_turn(staging, turn);
                        staged.sum.add_all(&calls);
                        staged.mixed |= !same_turn;
                        if !same_turn {
                            // Its price may or may not be in the turn's.
                            stored.cost_missing = true;
                        }
                    }
                }
                changed = true;
            }
            (Some("wake"), None) => {
                // The row that carries a wake turn's count, without one:
                // the turn's count did not fit. Never zero, never silent.
                if row["turn"] == true && row["status"] != "running" {
                    stored.totals.partial = true;
                    changed = true;
                }
            }
            (Some("wake"), Some(run)) => {
                // The host put the count on this row only for a turn it
                // told from the prompt's own (by id or by the answer's
                // count), so it enters inside an open prompt turn too:
                // Grok runs one turn at a time, and the prompt's has its
                // own count.
                {
                    let total = &mut stored.totals;
                    total.partial |= !add_tokens(&mut total.tokens, &run.tokens);
                    add_models(&mut total.models, &run.models);
                    total.wakes = total.wakes.saturating_add(1);
                    let wake_sum = stored.wake_sum.get_or_insert_with(Default::default);
                    if total.wakes == 1 {
                        wake_sum.tokens = run.tokens.clone();
                    } else {
                        wake_sum.tokens.add(&run.tokens);
                    }
                    add_models(&mut wake_sum.models, &run.models);
                    total.since.get_or_insert_with(|| ts.into());
                    if run.precision == Precision::Incomplete {
                        total.partial = true;
                    }
                    add_cost(&mut stored, run.cost.as_ref(), ts);
                }
                changed = true;
            }
            _ => {}
        }
    }
    if let Some(staging) = &stored.staging
        && staging.is_empty()
    {
        stored.staging = None;
    }
    if changed {
        write_stored(conn, owner, id, &stored)?;
    }
    Ok(())
}

/// The staged turn `turn`, started now if none is: a turn that ended
/// without taking its calls leaves its children's calls as pending (their
/// relation to any count is unknown now) and its root's calls behind.
fn staged_turn<'a>(staging: &'a mut Staging, turn: &str) -> &'a mut StagedTurn {
    if staging.turn.as_ref().is_some_and(|staged| staged.turn_id != turn)
        && let Some(stale) = staging.turn.take()
        && stale.sum.calls > 0
    {
        add_calls(&mut staging.pending, &stale.sum);
    }
    staging.turn.get_or_insert_with(|| StagedTurn {
        turn_id: turn.into(),
        sum: SubagentCalls::default(),
        mixed: false,
        root: SubagentCalls::default(),
        summary: false,
    })
}

fn add_models(total: &mut Vec<ModelUsage>, models: &[ModelUsage]) {
    for model in models {
        if let Some(row) = total.iter_mut().find(|row| row.model == model.model) {
            row.tokens.add(&model.tokens);
        } else if total.len() < 32 {
            total.push(model.clone());
        }
    }
    total.sort_by(|a, b| a.model.cmp(&b.model));
}

/// A `turn_ended`: the turn's first valid count, and its subagent calls.
/// `ended_now` is whether this fact moved the turn to `ended`: only then
/// does the turn take the pending calls (it is the next turn to end), and a
/// late duplicate moves nothing. The staged sum for this turn is taken
/// whenever the turn has ended, so a count that comes late (after a
/// detach) still names its subagents.
///
/// With no count from the host, and no summary in the root's idle, the
/// root's staged calls are the turn's approximate count (turns without a
/// summary, 2026-12-27); a late exact count replaces an approximate one,
/// never the reverse, and the totals are rebuilt from the rows.
pub(crate) fn record_turn_in(
    conn: &Connection,
    owner: &str,
    id: &str,
    turn: &str,
    usage: Option<&TurnUsage>,
    ended_now: bool,
    ts: &str,
) -> Result<()> {
    let usage = usage.filter(|u| u.valid());
    let ended: bool = conn
        .query_row(
            "SELECT state='ended' FROM turns WHERE owner_id = ?1 AND session_id=?2 AND turn_id=?3",
            params![owner, id, turn],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(false);
    let mut stored = stored_in(conn, owner, id)?;
    let mut changed = false;
    let mut sum = SubagentCalls::default();
    let mut root = SubagentCalls::default();
    let mut summary = false;
    let mut carried = false;
    let mut mixed = false;
    if let Some(staging) = &mut stored.staging {
        if ended
            && staging.turn.as_ref().is_some_and(|staged| staged.turn_id == turn)
            && let Some(staged) = staging.turn.take()
        {
            sum.add_all(&staged.sum);
            mixed = staged.mixed;
            root = staged.root;
            summary = staged.summary;
            changed = true;
        }
        if ended_now && let Some(pending) = staging.pending.take() {
            sum.add_all(&pending);
            carried = true;
            changed = true;
        }
        if staging.is_empty() {
            stored.staging = None;
        }
    }
    let subagents = (sum.calls > 0).then_some(sum);
    let mut counted_as = None;
    let record = match usage {
        Some(usage) => {
            let mut record = usage.clone();
            if let Some(sum) = &subagents {
                let how = counted(usage, sum, carried, mixed);
                counted_as = Some(how);
                record.subagents = Some(SubagentUsage {
                    calls: sum.calls,
                    tokens: sum.tokens.clone(),
                    counted: how,
                });
            }
            Some(record)
        }
        None if !summary && root.calls > 0 && ended => {
            let agent: String = conn.query_row(
                "SELECT agent FROM sessions WHERE owner_id = ?1 AND id=?2",
                params![owner, id],
                |r| r.get(0),
            )?;
            let (source, _) = session_source(conn, owner, id, &agent)?;
            let children = subagents.as_ref().map(|sum| {
                // The root's calls hold no child's: apart by construction,
                // unless some were carried from between turns.
                let how = if carried {
                    SubagentCounted::Unknown
                } else {
                    SubagentCounted::Apart
                };
                counted_as = Some(how);
                SubagentUsage {
                    calls: sum.calls,
                    tokens: sum.tokens.clone(),
                    counted: how,
                }
            });
            Some(approximate_turn(source, &root, children))
        }
        None => None,
    };
    let approximate = record.as_ref().is_some_and(|r| r.precision == Precision::Approximate);
    if let Some(mut record) = record {
        let first = conn.execute("UPDATE turns SET usage=?4,usage_at=?5 WHERE owner_id = ?1 AND session_id=?2 AND turn_id=?3 AND state='ended' AND usage IS NULL",
            params![owner,id,turn,serde_json::to_string(&record)?,ts])?;
        if first > 0 {
            let total = &mut stored.totals;
            total.partial |= !add_tokens(&mut total.tokens, &record.tokens);
            add_models(&mut total.models, &record.models);
            total.reported_turns += 1;
            total.since.get_or_insert_with(|| ts.into());
            match record.precision {
                Precision::Exact => {}
                Precision::Approximate => total
                    .approximate
                    .get_or_insert_with(Default::default)
                    .add(&record.tokens),
                Precision::Incomplete => total
                    .incomplete
                    .get_or_insert_with(Default::default)
                    .add(&record.tokens),
            }
            add_cost(&mut stored, record.cost.as_ref(), ts);
            changed = true;
        } else if !approximate {
            // An exact count for a turn counted approximately so far: it
            // replaces the approximation, keeps the turn's subagents, and
            // the totals are the sum of the rows again.
            let stored_row: Option<String> = conn
                .query_row(
                    "SELECT usage FROM turns WHERE owner_id = ?1 AND session_id=?2 AND turn_id=?3 AND state='ended'",
                    params![owner, id, turn],
                    |r| r.get(0),
                )
                .optional()?
                .flatten();
            let previous: Option<TurnUsage> = stored_row.map(|s| serde_json::from_str(&s)).transpose()?;
            if let Some(previous) = previous.filter(|p| p.precision == Precision::Approximate) {
                // The turn's subagents stay named on it. The approximation
                // had them apart by construction (or unknown, carried);
                // the exact count has a shape of its own to read them by,
                // except for carried calls, which no shape can tell.
                let mut moved = None;
                if record.subagents.is_none()
                    && let Some(theirs) = &previous.subagents
                {
                    let calls = SubagentCalls {
                        calls: theirs.calls,
                        tokens: theirs.tokens.clone(),
                    };
                    let how = match theirs.counted {
                        SubagentCounted::Unknown => SubagentCounted::Unknown,
                        _ => counted(&record, &calls, false, false),
                    };
                    if how != theirs.counted {
                        moved = Some((calls.clone(), theirs.counted, how));
                    }
                    record.subagents = Some(SubagentUsage {
                        calls: calls.calls,
                        tokens: calls.tokens,
                        counted: how,
                    });
                }
                // The least the rebuild may come to: the stored total less
                // the approximate count, plus the exact one. The row is
                // written only when the rebuild applies: the two change
                // together or not at all.
                let mut floor = Floor::stored(&stored.totals);
                floor.tokens = floor
                    .tokens
                    .saturating_sub(previous.tokens.total_tokens)
                    .saturating_add(record.tokens.total_tokens);
                let rebuilt = rebuild_totals(conn, owner, id, &mut stored, floor, &[(turn, &record)])?;
                if rebuilt.applied {
                    // The row keeps its `usage_at`: the order a rebuild
                    // sums the rows in stays the order the live path saw.
                    conn.execute(
                        "UPDATE turns SET usage=?4,usage_at=COALESCE(usage_at,?5) WHERE owner_id = ?1 AND session_id=?2 AND turn_id=?3 AND state='ended'",
                        params![owner, id, turn, serde_json::to_string(&record)?, ts],
                    )?;
                    if let Some((calls, from, to)) = moved {
                        move_calls(&mut stored.totals.subagents, &calls, from, to);
                    }
                    changed = true;
                } else {
                    tracing::warn!(
                        session = id,
                        turn,
                        reason = rebuilt.reason,
                        "an exact count kept out: the rebuild would lower the totals"
                    );
                }
            }
        }
    }
    if let Some(sum) = subagents {
        let how = counted_as.unwrap_or(SubagentCounted::Unknown);
        add_subagents(&mut stored.totals.subagents, &SubagentTotals::of(&sum, Some(how)));
        changed = true;
    }
    if changed {
        write_stored(conn, owner, id, &stored)?;
    }
    Ok(())
}

/// The turn as the root's calls count it: no summary, no model rows (Codex
/// names no model in `token_usage`), the session's profile as the source.
/// The source and trust of a session's counts, as the host stamps them:
/// `codex` and `claude` with a trusted `_meta.quota`, `acp` without. The
/// host trusts a Claude idle's quota for claude-agent-acp's own CLI only,
/// not for the user's (`ClaudeOwnCli`), whose counts it stores with
/// source `acp`; the stored data does not name the profile, so the
/// session's exact counts tell it when there are any (approximations
/// carry the source read here and are no evidence of their own). A
/// Claude session with no exact count yet is read as the agent's own CLI.
pub(crate) fn session_source(conn: &Connection, owner: &str, id: &str, agent: &str) -> Result<(&'static str, bool)> {
    Ok(match agent {
        "codex" => ("codex", true),
        "claude" => {
            let own_cli: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE owner_id = ?1 AND session_id = ?2 AND usage IS NOT NULL
                                AND json_extract(usage, '$.precision') IS NULL AND json_extract(usage, '$.source') = 'acp')
                    AND NOT EXISTS(SELECT 1 FROM turns WHERE owner_id = ?1 AND session_id = ?2 AND usage IS NOT NULL
                                AND json_extract(usage, '$.precision') IS NULL AND json_extract(usage, '$.source') = 'claude')",
                params![owner, id],
                |r| r.get(0),
            )?;
            if own_cli { ("acp", false) } else { ("claude", true) }
        }
        _ => ("acp", false),
    })
}

/// The sum of the root's calls as a turn's count, under `source` (the
/// session's, `session_source`), approximate.
pub(crate) fn approximate_turn(source: &str, root: &SubagentCalls, children: Option<SubagentUsage>) -> TurnUsage {
    TurnUsage {
        source: source.into(),
        tokens: root.tokens.clone(),
        models: Vec::new(),
        subagents: children,
        precision: Precision::Approximate,
        cost: None,
    }
}

/// What a rebuild of the totals from the turn rows came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rebuilt {
    /// The rebuilt totals were taken; false when they would have lowered
    /// the stored ones and the stored ones stand.
    pub applied: bool,
    pub reason: Option<&'static str>,
}

/// The rebuilt model rows would miss a model the stored totals have.
pub const REBUILD_LOSES_MODEL: &str = "the rebuild would lose a stored model row";
/// The stored totals exceed what the turn rows add up to.
pub const REBUILD_EXCEEDS: &str = "the stored totals exceed the sum of the turns";

/// What the counted turn rows add up to, with the wakes added back from
/// `wake_sum`: the aggregate as it should be.
pub(crate) struct RowsSum {
    tokens: Option<TokenUsage>,
    models: Vec<ModelUsage>,
    reported_turns: u64,
    since: Option<String>,
    approximate: Option<TurnsSubtotal>,
    incomplete: Option<TurnsSubtotal>,
    exact: bool,
}
impl RowsSum {
    fn total(&self) -> u64 {
        self.tokens.as_ref().map_or(0, |t| t.total_tokens)
    }
}
/// The rows summed in the order the live path added them; `pending` are
/// counts not written yet, by turn: a replacement of a row's count, or a
/// count for a row without one (a recount's preview), each in the place
/// the write would give it.
pub(crate) fn sum_rows(
    conn: &Connection,
    owner: &str,
    id: &str,
    stored: &StoredTotals,
    pending: &[(&str, &TurnUsage)],
) -> Result<RowsSum> {
    let mut rows = conn.prepare(
        "SELECT turn_id, usage, usage_at FROM turns WHERE owner_id = ?1 AND session_id=?2 AND state='ended'
         ORDER BY COALESCE(usage_at, created_at), rowid",
    )?;
    let mut sum = RowsSum {
        tokens: None,
        models: Vec::new(),
        reported_turns: 0,
        since: None,
        approximate: None,
        incomplete: None,
        exact: true,
    };
    for row in rows.query_map(params![owner, id], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    })? {
        let (turn, raw, at) = row?;
        let usage: TurnUsage = match pending.iter().find(|(t, _)| *t == turn) {
            Some((_, next)) => (*next).clone(),
            None => match raw {
                Some(raw) => serde_json::from_str(&raw)?,
                None => continue,
            },
        };
        sum.exact &= add_tokens(&mut sum.tokens, &usage.tokens);
        add_models(&mut sum.models, &usage.models);
        sum.reported_turns += 1;
        if sum.since.is_none() {
            sum.since = at;
        }
        match usage.precision {
            Precision::Exact => {}
            Precision::Approximate => {
                sum.approximate.get_or_insert_with(Default::default).add(&usage.tokens);
            }
            Precision::Incomplete => {
                sum.incomplete.get_or_insert_with(Default::default).add(&usage.tokens);
            }
        }
    }
    if let Some(wake_sum) = &stored.wake_sum {
        sum.exact &= add_tokens(&mut sum.tokens, &wake_sum.tokens);
        add_models(&mut sum.models, &wake_sum.models);
    }
    Ok(sum)
}
fn by_model(models: &[ModelUsage]) -> BTreeMap<&str, u64> {
    models
        .iter()
        .map(|m| (m.model.as_str(), m.tokens.total_tokens))
        .collect()
}
/// The stored aggregate is what the rows (and the wakes) add up to: the
/// token total, the counted turns and the model rows. Checked before a
/// recount adds anything, so a count it recovers cannot stand in for a
/// turn the rows lost.
pub(crate) fn rows_match_stored(conn: &Connection, owner: &str, id: &str, stored: &StoredTotals) -> Result<bool> {
    let rows = sum_rows(conn, owner, id, stored, &[])?;
    let total = &stored.totals;
    Ok(rows.total() == total.tokens.as_ref().map_or(0, |t| t.total_tokens)
        && rows.reported_turns == total.reported_turns
        && by_model(&rows.models) == by_model(&total.models))
}

/// The least a rebuild may come to: below it, something was lost.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Floor {
    pub tokens: u64,
    pub reported_turns: u64,
}
impl Floor {
    /// The stored aggregate itself: no loss at all.
    pub fn stored(totals: &UsageTotals) -> Self {
        Self {
            tokens: totals.tokens.as_ref().map_or(0, |t| t.total_tokens),
            reported_turns: totals.reported_turns,
        }
    }
}

/// Rebuild `tokens`, `models`, `reported_turns`, `since`, `approximate` and
/// `incomplete` from the session's counted turns, with the same additions
/// the live path makes. Never a loss: when the rebuilt `tokens.total_tokens`
/// or `reported_turns` would be below `floor` (the stored ones, or the
/// stored ones less a count the caller replaces plus its replacement), or
/// when a model the stored totals have would be missing (the 32-row cap
/// in another order), the stored totals stay. `pending` are rows' counts
/// not written yet: the caller writes them only when the rebuild applies,
/// so the rows and the aggregate change together or not at all, and a
/// preview can foresee the refusal. The wakes (Grok's runs in no
/// turn row) are added back from `wake_sum`. What is not computed here is
/// carried over: `subagents`, `reports_calls`, `partial` (true stays true),
/// `wakes`, the summed prices (`cost_sum`, `cost_missing`), the staging.
pub(crate) fn rebuild_totals(
    conn: &Connection,
    owner: &str,
    id: &str,
    stored: &mut StoredTotals,
    floor: Floor,
    pending: &[(&str, &TurnUsage)],
) -> Result<Rebuilt> {
    let rows = sum_rows(conn, owner, id, stored, pending)?;
    if rows.total() < floor.tokens || rows.reported_turns < floor.reported_turns {
        return Ok(Rebuilt {
            applied: false,
            reason: Some(REBUILD_EXCEEDS),
        });
    }
    // The totals keep the first 32 model rows the live path saw; the rows
    // are summed in `usage_at` order, which a row counted late may not
    // follow, and a stored model pushed out that way would be lost.
    if stored
        .totals
        .models
        .iter()
        .any(|stored| !rows.models.iter().any(|m| m.model == stored.model))
    {
        return Ok(Rebuilt {
            applied: false,
            reason: Some(REBUILD_LOSES_MODEL),
        });
    }
    let total = &mut stored.totals;
    total.tokens = rows.tokens;
    total.models = rows.models;
    total.reported_turns = rows.reported_turns;
    total.since = rows.since.or(total.since.take());
    total.approximate = rows.approximate;
    total.incomplete = rows.incomplete;
    total.partial |= !rows.exact;
    Ok(Rebuilt {
        applied: true,
        reason: None,
    })
}

pub(crate) fn observe_context_in(
    conn: &Connection,
    owner: &str,
    id: &str,
    payload: &Value,
    early: bool,
    ts: &str,
) -> Result<()> {
    // session/load replay must not make historical observations look fresh.
    if early {
        return Ok(());
    }
    let Some(update) = payload.get("update").filter(|v| v["sessionUpdate"] == "usage_update") else {
        return Ok(());
    };
    if let Some((used, size)) = update["used"]
        .as_u64()
        .zip(update["size"].as_u64())
        .filter(|(used, size)| *used <= TokenUsage::MAX && *size > 0 && *size <= TokenUsage::MAX)
    {
        let context = ContextUsage {
            used,
            size,
            observed_at: ts.into(),
        };
        conn.execute(
            "UPDATE sessions SET usage_context=?3 WHERE owner_id = ?1 AND id=?2",
            params![owner, id, serde_json::to_string(&context)?],
        )?;
    }
    if let Some(amount) = update
        .pointer("/cost/amount")
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 1e12)
        && let Some(currency) = update
            .pointer("/cost/currency")
            .and_then(Value::as_str)
            .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()))
    {
        // Retain the latest runtime total. Never sum cumulative snapshots, or
        // promise that a restarted runtime's total includes previous attachments.
        let cost = ReportedCost {
            amount,
            currency: currency.into(),
            observed_at: ts.into(),
            partial: true,
        };
        conn.execute(
            "UPDATE sessions SET usage_cost=?3 WHERE owner_id = ?1 AND id=?2",
            params![owner, id, serde_json::to_string(&cost)?],
        )?;
    }
    Ok(())
}

pub(crate) fn totals_in(conn: &Connection, owner: &str, id: &str) -> Result<UsageTotals> {
    let (raw, cost): (Option<String>, Option<String>) = conn.query_row(
        "SELECT usage_totals,usage_cost FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut total = shown(
        raw.map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_else(empty_stored),
    );
    // A cumulative reading stands over the summed prices.
    if let Some(cost) = cost {
        total.cost = Some(serde_json::from_str(&cost)?);
    }
    total.turns = conn.query_row(
        "SELECT COUNT(*) FROM turns WHERE owner_id = ?1 AND session_id=?2 AND state='ended'",
        params![owner, id],
        |r| r.get::<_, i64>(0),
    )? as u64;
    total.partial |= total.tokens.is_none() || total.reported_turns < total.turns;
    Ok(total)
}

impl Store {
    pub(crate) fn requested_retention(&self, id: &str) -> Result<CacheRetention> {
        retention_in(&self.conn(), self.owner_id(), id)
    }
    pub(crate) fn initial_retention(&self, id: &str, value: CacheRetention) -> Result<()> {
        self.conn().execute(
            "UPDATE sessions SET cache_retention=?3 WHERE owner_id = ?1 AND id=?2 AND lifecycle='starting'",
            params![self.owner_id(), id, serde_json::to_value(value)?.as_str()],
        )?;
        Ok(())
    }
    /// Rebuild a session's token totals from its turn rows
    /// (`rebuild_totals`), under the no-loss guard: never below the stored.
    pub fn recompute_usage_totals(&self, id: &str) -> Result<Rebuilt> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let owner = self.owner_id();
        let mut stored = stored_in(&tx, owner, id)?;
        let floor = Floor::stored(&stored.totals);
        let rebuilt = rebuild_totals(&tx, owner, id, &mut stored, floor, &[])?;
        if rebuilt.applied {
            write_stored(&tx, owner, id, &stored)?;
        }
        tx.commit()?;
        Ok(rebuilt)
    }
    pub fn session_usage(&self, id: &str) -> Result<Option<SessionUsage>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
        let owner = self.owner_id();
        let row: Option<(String, String, Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT agent,hat_id,usage_context,cache_retention_attached FROM sessions s
             WHERE owner_id = ?1 AND id=?2 AND lifecycle<>'deleted'
             AND NOT EXISTS(SELECT 1 FROM purged_hats h WHERE h.owner_id = ?1 AND h.hat_id=s.hat_id)",
                params![owner, id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((source, hat, context, attached)) = row else {
            return Ok(None);
        };
        let session = totals_in(&tx, owner, id)?;
        let last_turn = tx
            .query_row(
                "SELECT turn_id,COALESCE(outcome,'interrupted'),COALESCE(usage_at,created_at),usage FROM turns
             WHERE owner_id = ?1 AND session_id=?2 AND state='ended' ORDER BY created_at DESC,rowid DESC LIMIT 1",
                params![owner, id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
            .map(|(turn_id, outcome, observed_at, raw)| -> Result<_> {
                Ok(UsageTurn {
                    turn_id,
                    outcome,
                    observed_at,
                    usage: raw.map(|s| serde_json::from_str(&s)).transpose()?,
                })
            })
            .transpose()?;
        // Match the existing family reader's owner, hat and deletion boundaries.
        let root: Option<String> = tx.query_row(
            "SELECT f.root_id FROM session_families f JOIN sessions r ON r.owner_id = ?1 AND r.id=f.root_id AND r.hat_id=?3 AND r.lifecycle<>'deleted'
             WHERE f.owner_id = ?1 AND f.child_id=?2 AND f.hat_id=?3",params![owner,id,hat],|r|r.get(0)).optional()?;
        let root = root.as_deref().unwrap_or(id);
        let mut stmt = tx.prepare(
            "SELECT s.id FROM (SELECT ?2 AS id UNION ALL SELECT f.child_id FROM session_families f
                 WHERE f.owner_id = ?1 AND f.root_id=?2 AND f.hat_id=?3) members
             JOIN sessions s ON s.id=members.id AND s.owner_id = ?1 AND s.hat_id=?3 AND s.lifecycle<>'deleted'
             ORDER BY s.id LIMIT 257",
        )?;
        let ids = stmt
            .query_map(params![owner, root, hat], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let truncated = ids.len() > 256;
        let mut family = FamilyUsage {
            totals: empty_totals(),
            sessions: ids.len(),
            reporting_sessions: 0,
            cost_reporting_sessions: 0,
            truncated,
        };
        for member in ids.iter().take(256) {
            let t = if member == id {
                session.clone()
            } else {
                totals_in(&tx, owner, member)?
            };
            family.totals.turns += t.turns;
            family.totals.reported_turns += t.reported_turns;
            if let Some(tokens) = t.tokens {
                family.totals.partial |= !add_tokens(&mut family.totals.tokens, &tokens);
                family.reporting_sessions += 1;
            }
            family.totals.partial |= t.partial;
            if let Some(subagents) = &t.subagents {
                add_subagents(&mut family.totals.subagents, subagents);
            }
            for (into, from) in [
                (&mut family.totals.approximate, &t.approximate),
                (&mut family.totals.incomplete, &t.incomplete),
            ] {
                if let Some(from) = from {
                    into.get_or_insert_with(Default::default).add_all(from);
                }
            }
            family.totals.wakes = family.totals.wakes.saturating_add(t.wakes);
            if let Some(cost) = t.cost
                && family.totals.cost.as_ref().is_none_or(|c| c.currency == cost.currency)
            {
                if let Some(sum) = &mut family.totals.cost {
                    sum.amount += cost.amount;
                } else {
                    family.totals.cost = Some(cost);
                }
                family.cost_reporting_sessions += 1;
            }
            if let Some(since) = t.since
                && family.totals.since.as_ref().is_none_or(|s| since < *s)
            {
                family.totals.since = Some(since);
            }
        }
        family.totals.partial |= truncated
            || family.reporting_sessions < family.sessions
            || family.totals.reported_turns < family.totals.turns;
        if let Some(cost) = &mut family.totals.cost {
            cost.partial = true;
        }
        Ok(Some(SessionUsage {
            session_id: id.into(),
            source,
            context: context.map(|s| serde_json::from_str(&s)).transpose()?,
            last_turn,
            session,
            family,
            retention: RetentionState {
                supported: attached.is_some(),
                requested: retention_in(&tx, owner, id)?,
                attached_request: attached.map(|s| serde_json::from_str(&s)).transpose()?,
            },
        }))
    }

    /// Returns false for unknown/deleted/unsupported sessions.
    pub fn set_cache_retention(&self, id: &str, requested: CacheRetention) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let value = serde_json::to_value(requested)?;
        let changed = tx.execute(
            "UPDATE sessions SET cache_retention=?3 WHERE owner_id = ?1 AND id=?2 AND lifecycle<>'deleted'
             AND (cache_retention_attached IS NOT NULL OR ?3='inherit')
             AND NOT EXISTS(SELECT 1 FROM purged_hats h WHERE h.owner_id = ?1 AND h.hat_id=sessions.hat_id)",
            params![self.owner_id(), id, value.as_str()],
        )?;
        tx.commit()?;
        Ok(changed > 0)
    }
}
