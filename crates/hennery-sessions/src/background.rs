//! Persisted background groups. Applied inside the host event transaction.
use anyhow::Result;
use hennery_proto::{
    frames::AcpProtocolPreference,
    rest::{BackgroundInfo, BackgroundItem, EventDto},
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default, Serialize, Deserialize)]
struct State {
    idle: bool,
    #[serde(default)]
    adapter_idle: bool,
    reported: bool,
    members: BTreeMap<String, Entry>,
    retired: BTreeSet<String>,
    entities: BTreeMap<String, Entry>,
    group: u64,
}
#[derive(Default, Clone, Serialize, Deserialize)]
struct Entry {
    title: String,
    kind: String,
    status: String,
    outcome: Option<String>,
    active: bool,
    #[serde(default)]
    terminal_ids: BTreeSet<String>,
    /// A subagent whose run ended in a closed group. Listed again, it is a
    /// fresh run under the same key: the agent reuses a subagent's session.
    #[serde(default)]
    closed: bool,
}

const SUBAGENT: &str = "subagent:";
/// The wake Grok owes its root after a background subagent (Grok usage
/// design 2026-12-27), keyed by the subagent's child session.
const WAKE: &str = "wake:";

/// A subagent's outcome is the stop reason of its idle (`subagent_update`),
/// as its adapter reads it: Claude's ends a run that was not completed or
/// stopped as failed. A stop reason not understood is no evidence either way.
fn subagent_outcome(stop_reason: &str) -> Option<&'static str> {
    match stop_reason {
        "end_turn" => Some("succeeded"),
        "cancelled" => Some("cancelled"),
        "error" | "refusal" | "max_tokens" | "max_turn_requests" => Some("failed"),
        _ => None,
    }
}

/// A collector before subagents were known filed them under `other:<json>`.
/// Such a stored state is read as if it had known them: the member goes on
/// under the subagent key, and the key is no longer retired.
fn subagent_key_of_other(key: &str) -> Option<String> {
    let item: Value = serde_json::from_str(key.strip_prefix("other:")?).ok()?;
    (item["type"].as_str() == Some("subagent"))
        .then(|| item["sessionId"].as_str().map(|id| format!("{SUBAGENT}{id}")))
        .flatten()
}

fn load(raw: Option<String>) -> Result<State> {
    let mut state: State = raw.map(|s| serde_json::from_str(&s)).transpose()?.unwrap_or_default();
    for entries in [&mut state.members, &mut state.entities] {
        let renamed: Vec<(String, String)> = entries
            .keys()
            .filter_map(|key| subagent_key_of_other(key).map(|new| (key.clone(), new)))
            .collect();
        for (old, new) in renamed {
            if let Some(mut entry) = entries.remove(&old) {
                if entry.title == old {
                    entry.title.clear();
                }
                entries.entry(new).or_insert(entry);
            }
        }
    }
    state.retired.retain(|key| subagent_key_of_other(key).is_none());
    Ok(state)
}

/// Share counts only: task labels and identifiers can contain transcript data.
pub(crate) fn work_in(conn: &Connection, owner: &str, session: &str) -> Result<hennery_view::work::BackgroundWork> {
    use hennery_view::work::BackgroundWork;
    let (state, info): (Option<String>, Option<String>) = conn.query_row(
        "SELECT background_state,background_info FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, session],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if let Some(info) = info {
        let info: BackgroundInfo = serde_json::from_str(&info)?;
        return Ok(BackgroundWork::Reported {
            active: info.active,
            done: info.done,
            all: info.all,
            stale: info.stale,
        });
    }
    if let Some(state) = state {
        let state: State = serde_json::from_str(&state)?;
        if state.reported {
            return Ok(BackgroundWork::Reported {
                active: 0,
                done: 0,
                all: 0,
                stale: false,
            });
        }
    }
    Ok(BackgroundWork::NotReported)
}

fn terminal_links(kind: &str, content: Option<&Value>, terminals: &mut BTreeSet<String>) {
    let terminal = |item: &Value| {
        (item["type"].as_str() == Some("terminal"))
            .then(|| item["terminalId"].as_str().map(str::to_owned))
            .flatten()
    };
    if kind == "tool_call_content_chunk" {
        if let Some(id) = content.and_then(terminal) {
            terminals.insert(id);
        }
    } else if let Some(content) = content {
        if content.is_null() {
            terminals.clear();
        } else if let Some(items) = content.as_array() {
            *terminals = items.iter().filter_map(terminal).collect();
        }
    }
}

fn merge_outcome(previous: &mut Option<String>, next: &str) {
    // Once explicit failure/cancellation evidence is seen, a later generic
    // completion or missing Claude exit code must not turn it into success.
    if previous.as_deref() == Some("cancelled") {
        return;
    }
    if previous.as_deref() == Some("failed") && next != "cancelled" {
        return;
    }
    *previous = Some(next.into());
}

/// Whether an update's payload is the root's: its `sessionId` is the one
/// the session holds, or it has none. (At ingest the current root is the
/// right one: a child's update arrives under the root in use.)
pub(crate) fn root_payload(conn: &Connection, owner: &str, id: &str, payload: &Value) -> Result<bool> {
    let root: Option<String> = conn.query_row(
        "SELECT agent_session_id FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    Ok(!payload
        .get("sessionId")
        .and_then(Value::as_str)
        .zip(root.as_deref())
        .is_some_and(|(actual, root)| actual != root))
}

pub(crate) fn requested_protocol(conn: &Connection, owner: &str, id: &str) -> Result<AcpProtocolPreference> {
    let config: Option<String> = conn
        .query_row(
            "SELECT requested_config FROM session_attach_evidence WHERE owner_id = ?1 AND session_id=?2",
            params![owner, id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(config
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| serde_json::from_value(v.get("protocol")?.clone()).ok())
        .unwrap_or_default())
}

/// Grok v1 reports work independently of foreground turns. Snapshots can
/// repeat tasks already seen in the incremental notifications. A row's
/// `kind` (Grok usage design 2026-12-27) tells a background subagent
/// (`subagent:<child session>`, the shared shape) and the wake Grok owes
/// after one (`wake:<child session>`) from a command: a `full` snapshot
/// lists commands only, so it resolves commands only; a subagent or wake
/// listed `running` after its outcome is a fresh run; `unknown` is the
/// host giving the work up after its ceiling.
fn grok_tasks(state: &mut State, update: &Value, open_turn: bool) -> Option<()> {
    let replay = update["replay"].as_bool()?;
    let full = update["full"].as_bool()? && !replay;
    let mut seen = BTreeSet::new();
    for row in update["tasks"].as_array()? {
        let id = row["id"].as_str().filter(|id| !id.is_empty() && id.len() <= 512)?;
        let kind = match row["kind"].as_str() {
            None | Some("terminal") => "terminal",
            Some(kind @ ("subagent" | "wake")) => kind,
            Some(_) => continue,
        };
        let key = match kind {
            "subagent" => format!("{SUBAGENT}{id}"),
            "wake" => format!("{WAKE}{id}"),
            _ => format!("grok:{id}"),
        };
        let status = match row["status"].as_str()? {
            s @ ("running" | "succeeded" | "failed" | "cancelled" | "unknown") => s,
            _ => return None,
        };
        seen.insert(key.clone());
        if state.retired.contains(&key) {
            continue;
        }
        // Historical rows may resolve work left open before a disconnect.
        // Never announce old tasks or restart them from a replay.
        if (replay || status != "running") && !state.members.contains_key(&key) {
            continue;
        }
        let entry = match state.members.remove(&key) {
            Some(entry) => entry,
            // A subagent's session, or the wake after it, keeps its title
            // across its closed runs (`entities`, as the v2 path).
            None if kind != "terminal" => state.entities.get(&key).cloned().unwrap_or_default(),
            None => Entry::default(),
        };
        let entry = state.members.entry(key).or_insert(entry);
        if status == "running" && kind != "terminal" {
            // A new run of it: whatever the last one came to.
            entry.outcome = None;
            entry.closed = false;
        } else if entry.outcome.is_some() && status == "running" {
            continue;
        }
        if let Some(title) = row["title"].as_str().filter(|s| !s.is_empty())
            && (entry.title.is_empty() || status == "running")
        {
            entry.title = title.chars().take(512).collect();
        }
        entry.kind = kind.into();
        entry.status = status.into();
        entry.active = status == "running";
        if !entry.active {
            merge_outcome(&mut entry.outcome, status);
        }
    }
    if full {
        for (key, entry) in &mut state.members {
            if entry.active && entry.kind == "terminal" && !seen.contains(key) {
                entry.active = false;
                entry.outcome = Some("unknown".into());
            }
        }
    }
    if !replay {
        state.reported = true;
        state.adapter_idle = true;
        state.idle = !open_turn;
    }
    Some(())
}

pub(crate) fn apply(tx: &Transaction<'_>, owner: &str, id: &str, payload: &Value, ts: &str) -> Result<Vec<EventDto>> {
    if !root_payload(tx, owner, id, payload)? {
        return Ok(vec![]);
    }
    let u = payload.get("update").unwrap_or(payload);
    let kind = u["sessionUpdate"].as_str().unwrap_or("");
    if !matches!(
        kind,
        "state_update"
            | "terminal_update"
            | "tool_call_update"
            | "tool_call_content_chunk"
            | "subagent_update"
            | "grok_background_tasks"
    ) {
        return Ok(vec![]);
    }
    let (raw, agent, version): (Option<String>, String, Option<u16>) = tx.query_row(
        "SELECT background_state,agent,acp_protocol FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    if kind == "grok_background_tasks" {
        if agent != "grok" || version != Some(1) {
            return Ok(vec![]);
        }
        let open = tx.query_row(
            "SELECT open_turn_id IS NOT NULL FROM sessions WHERE owner_id=?1 AND id=?2",
            params![owner, id],
            |row| row.get(0),
        )?;
        let mut state = load(raw)?;
        if grok_tasks(&mut state, u, open).is_none() {
            return Ok(vec![]);
        }
        return persist(tx, owner, id, state, ts);
    }
    if agent == "grok" && version == Some(1) {
        return Ok(vec![]);
    }
    if raw.is_none() && kind != "state_update" && version != Some(2) {
        return Ok(vec![]);
    }
    let mut state = load(raw)?;
    if kind == "state_update" {
        let activity = match u["state"].as_str() {
            Some("running") => "running",
            Some("requires_action") => "blocked",
            Some("idle") => "idle",
            _ => "running",
        };
        state.adapter_idle = activity == "idle";
        let open: bool = tx.query_row(
            "SELECT open_turn_id IS NOT NULL FROM sessions WHERE owner_id = ?1 AND id=?2",
            params![owner, id],
            |r| r.get(0),
        )?;
        state.idle = state.adapter_idle && !open;
        let activity = if state.adapter_idle && open {
            "running"
        } else {
            activity
        };
        tx.execute(
            "UPDATE sessions SET activity=?3 WHERE owner_id = ?1 AND id=?2 AND lifecycle='active'",
            params![owner, id, activity],
        )?;
        state.reported = false;
        if let Some(list) = u.get("background").and_then(Value::as_array) {
            let parsed: Option<Vec<(String, String)>> = list
                .iter()
                .map(|v| {
                    let kind = v["type"].as_str()?;
                    let key = match kind {
                        "terminal" => format!("terminal:{}", v["terminalId"].as_str()?),
                        "tool_call" => format!("tool_call:{}", v["toolCallId"].as_str()?),
                        "subagent" => format!("{SUBAGENT}{}", v["sessionId"].as_str()?),
                        _ => format!("other:{}", serde_json::to_string(v).ok()?),
                    };
                    Some((key, kind.into()))
                })
                .collect();
            if let Some(mut parsed) = parsed {
                state.reported = true;
                let keys: BTreeSet<_> = parsed.iter().map(|(key, _)| key.clone()).collect();
                let duplicate_tools: BTreeSet<_> = state
                    .entities
                    .iter()
                    .chain(state.members.iter())
                    .filter(|&(key, entry)| {
                        key.starts_with("tool_call:")
                            && entry
                                .terminal_ids
                                .iter()
                                .any(|terminal| keys.contains(&format!("terminal:{terminal}")))
                    })
                    .map(|(key, _)| key.clone())
                    .collect();
                parsed.retain(|(key, _)| !duplicate_tools.contains(key));
                // A launching tool and its still-running terminal are one
                // process, even if an earlier snapshot only listed the tool.
                state.members.retain(|key, _| !duplicate_tools.contains(key));
                for entry in state.members.values_mut() {
                    entry.active = false;
                }
                for (key, kind) in parsed {
                    if state.retired.contains(&key) {
                        continue;
                    }
                    let mut entry = state
                        .members
                        .remove(&key)
                        .or_else(|| state.entities.get(&key).cloned())
                        .unwrap_or_default();
                    entry.kind = kind;
                    entry.active = true;
                    if entry.closed {
                        // The same subagent, run again: its earlier end is not this run's.
                        entry.closed = false;
                        entry.outcome = None;
                        entry.status = "running".into();
                        state.entities.insert(key.clone(), entry.clone());
                    }
                    if entry.title.is_empty() && !key.starts_with(SUBAGENT) {
                        entry.title = key.clone();
                    }
                    if entry.status.is_empty() {
                        entry.status = "running".into();
                    }
                    state.members.insert(key, entry);
                }
                for entry in state.members.values_mut() {
                    // Work the list dropped without a word of its end: a subagent's
                    // idle may have said how it ended; other kinds have no updates.
                    if !entry.active
                        && entry.outcome.is_none()
                        && !matches!(entry.kind.as_str(), "terminal" | "tool_call")
                    {
                        merge_outcome(&mut entry.outcome, "unknown");
                    }
                }
            }
        }
    } else if kind == "subagent_update" {
        if let Some(child) = u["sessionId"].as_str() {
            let key = format!("{SUBAGENT}{child}");
            let previous = state.members.get(&key).cloned().unwrap_or_default();
            let entry = state.entities.entry(key.clone()).or_insert(previous);
            entry.kind = "subagent".into();
            if let Some(title) = u["title"].as_str().filter(|s| !s.is_empty()) {
                entry.title = title.chars().take(512).collect();
            }
            // The mirror of the child's own state; its list is the child's, not the root's.
            match u["state"]["state"].as_str() {
                Some("running") => {
                    // A run in progress has no outcome yet, whatever an earlier run's
                    // was; it is the new run, so a late list must not reset its end.
                    entry.status = "running".into();
                    entry.outcome = None;
                    entry.closed = false;
                }
                Some("requires_action") => entry.status = "pending".into(),
                Some("idle") => {
                    entry.status = "completed".into();
                    if let Some(outcome) = u["state"]["stopReason"].as_str().and_then(subagent_outcome) {
                        merge_outcome(&mut entry.outcome, outcome);
                    }
                }
                _ => {}
            }
            if let Some(member) = state.members.get_mut(&key) {
                let active = member.active;
                *member = entry.clone();
                member.active = active;
            }
        }
    } else {
        let (prefix, field) = if kind == "terminal_update" {
            ("terminal", "terminalId")
        } else {
            ("tool_call", "toolCallId")
        };
        if let Some(entity) = u[field].as_str() {
            let key = format!("{prefix}:{entity}");
            let previous = state.members.get(&key).cloned().unwrap_or_default();
            let entry = state.entities.entry(key.clone()).or_insert(previous);
            entry.kind = prefix.into();
            terminal_links(kind, u.get("content"), &mut entry.terminal_ids);
            if let Some(title) = u.get("title").or_else(|| u.get("command")).and_then(Value::as_str) {
                entry.title = title.chars().take(512).collect();
            }
            if let Some(status) = u["status"].as_str() {
                entry.status = status.into();
                match status {
                    "completed" => merge_outcome(&mut entry.outcome, "succeeded"),
                    "failed" => merge_outcome(&mut entry.outcome, "failed"),
                    "cancelled" => merge_outcome(&mut entry.outcome, "cancelled"),
                    _ => {}
                }
            }
            if let Some(exit) = u.get("exitStatus").filter(|v| v.is_object()) {
                let outcome = if exit.get("signal").is_some_and(|v| !v.is_null()) {
                    "failed"
                } else if let Some(code) = exit["exitCode"].as_i64() {
                    if code == 0 { "succeeded" } else { "failed" }
                } else if agent.contains("claude") {
                    "succeeded"
                } else {
                    "unknown"
                };
                merge_outcome(&mut entry.outcome, outcome);
                entry.status = "completed".into();
            }
            if let Some(member) = state.members.get_mut(&key) {
                let active = member.active;
                *member = entry.clone();
                member.active = active;
            }
        }
    }
    persist(tx, owner, id, state, ts)
}

/// The adapter can emit idle between a deferred steer and its SDK echo. Only
/// the host's logical completion releases that boundary while a turn is open.
pub(crate) fn turn_ended(tx: &Transaction<'_>, owner: &str, id: &str, ts: &str) -> Result<Vec<EventDto>> {
    let raw: Option<String> = tx.query_row(
        "SELECT background_state FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, id],
        |r| r.get(0),
    )?;
    if raw.is_none() {
        return Ok(vec![]);
    }
    let mut state = load(raw)?;
    state.idle = state.adapter_idle;
    if state.idle {
        tx.execute(
            "UPDATE sessions SET activity='idle' WHERE owner_id = ?1 AND id=?2 AND lifecycle='active'",
            params![owner, id],
        )?;
    }
    persist(tx, owner, id, state, ts)
}

fn persist(tx: &Transaction<'_>, owner: &str, id: &str, mut state: State, ts: &str) -> Result<Vec<EventDto>> {
    let mut events = vec![];
    if state.idle
        && state.reported
        && !state.members.is_empty()
        && state.members.values().all(|e| !e.active && e.outcome.is_some())
    {
        let mut totals = BTreeMap::<String, u32>::new();
        for (key, mut e) in std::mem::take(&mut state.members) {
            *totals.entry(e.outcome.clone().unwrap()).or_default() += 1;
            if key.starts_with(SUBAGENT) || key.starts_with(WAKE) {
                // A subagent's session outlives its run: listed again, it
                // works again. So does the wake Grok owes after one.
                e.closed = true;
                state.entities.insert(key, e);
            } else {
                state.retired.insert(key.clone());
                state.entities.remove(&key);
            }
        }
        state.group += 1;
        events.push(crate::store::collector_event(tx,owner,id,"background_tasks_finished",json!({"group":state.group,"succeeded":totals.get("succeeded").copied().unwrap_or(0),"failed":totals.get("failed").copied().unwrap_or(0),"cancelled":totals.get("cancelled").copied().unwrap_or(0),"unknown":totals.get("unknown").copied().unwrap_or(0)}),ts)?);
    }
    // Keep a bounded pre-membership cache: agents announce terminals/tools
    // before listing them, including while the foreground is idle.
    // Host event sequence deduplication remains the primary replay guard.
    while state.entities.len() > 4096 {
        let Some(key) = state
            .entities
            .keys()
            .find(|key| !state.members.contains_key(*key))
            .cloned()
        else {
            break;
        };
        state.entities.remove(&key);
    }
    while state.retired.len() > 4096 {
        state.retired.pop_first();
    }
    let info = if state.members.is_empty() {
        None
    } else {
        let done = state
            .members
            .values()
            .filter(|e| !e.active && e.outcome.is_some())
            .count() as u32;
        Some(BackgroundInfo {
            active: state.members.len() as u32 - done,
            done,
            all: state.members.len() as u32,
            stale: !state.reported,
            items: state
                .members
                .iter()
                .map(|(id, e)| BackgroundItem {
                    id: id.clone(),
                    title: if e.title.is_empty() && id.starts_with(SUBAGENT) {
                        "Subagent".into()
                    } else {
                        e.title.clone()
                    },
                    kind: e.kind.clone(),
                    status: if e.active {
                        e.status.clone()
                    } else {
                        e.outcome.clone().unwrap_or_else(|| "unknown".into())
                    },
                })
                .collect(),
        })
    };
    tx.execute(
        "UPDATE sessions SET background_state=?3,background_info=?4 WHERE owner_id = ?1 AND id=?2",
        params![
            owner,
            id,
            serde_json::to_string(&state)?,
            info.map(|v| serde_json::to_string(&v)).transpose()?
        ],
    )?;
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use hennery_proto::frames::{Indexed, SessionBody};

    fn update(store: &Store, seq: u64, update: Value) -> Vec<EventDto> {
        store
            .ingest(
                "s",
                seq,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":"a","update":update}),
                },
            )
            .unwrap()
    }
    fn grok_update(full: bool, replay: bool, rows: &[(&str, &str)]) -> Value {
        let tasks: Vec<_> = rows
            .iter()
            .map(|(id, status)| json!({"id":id,"title":"build","status":status}))
            .collect();
        json!({"sessionUpdate":"grok_background_tasks","full":full,"replay":replay,"tasks":tasks})
    }

    fn grok_rows(rows: Vec<Value>) -> Value {
        json!({"sessionUpdate":"grok_background_tasks","full":false,"replay":false,"tasks":rows})
    }
    fn item(store: &Store, key: &str) -> Option<hennery_proto::rest::BackgroundItem> {
        store
            .find_session_item("s")
            .unwrap()
            .unwrap()
            .background
            .and_then(|info| info.items.into_iter().find(|item| item.id == key))
    }

    /// A Grok subagent row is a member under the shared subagent key, a
    /// full command snapshot says nothing about it, its group closes after
    /// the turn without retiring it, and a later running row is a fresh run.
    #[test]
    fn grok_subagent_rows_are_subagent_members_a_full_snapshot_leaves_and_a_rerun_reopens() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store.conn().execute("UPDATE sessions SET lifecycle='active',acp_protocol=1,open_turn_id='t',activity='running' WHERE id='s'",[]).unwrap();
        update(
            &store,
            1,
            grok_rows(vec![
                json!({"id":"child","kind":"subagent","title":"Find the callers","status":"running"}),
            ]),
        );
        let entry = item(&store, "subagent:child").expect("a member");
        assert_eq!(
            (entry.kind.as_str(), entry.status.as_str(), entry.title.as_str()),
            ("subagent", "running", "Find the callers")
        );
        // A full command snapshot (Grok's `background_tasks`) lists commands only.
        update(&store, 2, grok_update(true, false, &[("cmd", "running")]));
        assert_eq!(item(&store, "subagent:child").unwrap().status, "running");
        assert_eq!(item(&store, "grok:cmd").unwrap().kind, "terminal");
        update(&store, 3, grok_update(true, false, &[]));
        assert_eq!(
            item(&store, "subagent:child").unwrap().status,
            "running",
            "not a command"
        );
        assert_eq!(
            item(&store, "grok:cmd").unwrap().status,
            "unknown",
            "a command the snapshot dropped"
        );
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!((info.active, info.done, info.all), (1, 1, 2));
        update(
            &store,
            4,
            grok_rows(vec![
                json!({"id":"child","kind":"subagent","title":"Find the callers","status":"succeeded"}),
            ]),
        );
        assert_eq!(item(&store, "subagent:child").unwrap().status, "succeeded");
        {
            let mut conn = store.conn();
            let tx = conn.transaction().unwrap();
            tx.execute("UPDATE sessions SET open_turn_id=NULL WHERE id='s'", [])
                .unwrap();
            let events = turn_ended(&tx, store.owner_id(), "s", "now").unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(
                (events[0].body["succeeded"].as_u64(), events[0].body["unknown"].as_u64()),
                (Some(1), Some(1))
            );
            tx.commit().unwrap();
        }
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
        // The same child session runs again: a fresh run, not a retired key.
        update(
            &store,
            5,
            grok_rows(vec![json!({"id":"child","kind":"subagent","status":"running"})]),
        );
        let entry = item(&store, "subagent:child").expect("runs again");
        assert_eq!(
            (entry.status.as_str(), entry.title.as_str()),
            ("running", "Find the callers")
        );
        // The command's key stays retired.
        update(&store, 6, grok_update(false, false, &[("cmd", "running")]));
        assert!(item(&store, "grok:cmd").is_none());
        // Given up by the host's ceiling: unknown, done.
        let events = update(
            &store,
            7,
            grok_rows(vec![json!({"id":"child","kind":"subagent","status":"unknown"})]),
        );
        // Idle and done: the group closes with it, as unknown.
        let finished = events
            .iter()
            .find(|e| e.kind == "background_tasks_finished")
            .expect("closed");
        assert_eq!(finished.body["unknown"], 1);
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
        // A row of a kind this collector does not know changes nothing.
        update(
            &store,
            8,
            grok_rows(vec![json!({"id":"x","kind":"future","status":"running"})]),
        );
        assert!(item(&store, "grok:x").is_none());
    }

    /// The wake Grok owes after a subagent is a member of its own kind,
    /// active until the root's turn completes or the host gives it up.
    #[test]
    fn grok_wake_rows_are_members_until_completed_or_unknown() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store
            .conn()
            .execute(
                "UPDATE sessions SET lifecycle='active',acp_protocol=1,activity='idle' WHERE id='s'",
                [],
            )
            .unwrap();
        update(
            &store,
            1,
            grok_rows(vec![
                json!({"id":"child","kind":"subagent","title":"Find the callers","status":"succeeded"}),
                json!({"id":"child","kind":"wake","title":"Continuing after: Find the callers","status":"running"}),
            ]),
        );
        let wake = item(&store, "wake:child").expect("the wake is owed");
        assert_eq!(
            (wake.kind.as_str(), wake.status.as_str(), wake.title.as_str()),
            ("wake", "running", "Continuing after: Find the callers")
        );
        assert!(
            item(&store, "subagent:child").is_none(),
            "an outcome for an unknown subagent announces nothing"
        );
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!((info.active, info.done, info.all), (1, 0, 1));
        let events = update(
            &store,
            2,
            grok_rows(vec![
                json!({"id":"child","kind":"wake","status":"succeeded","usage":{"tokens":{"input_tokens":1,"output_tokens":1,"total_tokens":2,"cache_read_tokens":null,"cache_write_tokens":null},"calls":1}}),
            ]),
        );
        assert!(
            events.iter().any(|e| e.kind == "background_tasks_finished"),
            "idle and all done"
        );
        // Idle and all done: the group closes in the same update, and the
        // closed wake is not retired.
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
        update(
            &store,
            4,
            grok_rows(vec![json!({"id":"child","kind":"wake","status":"running"})]),
        );
        assert_eq!(item(&store, "wake:child").unwrap().status, "running", "owed again");
        let events = update(
            &store,
            5,
            grok_rows(vec![json!({"id":"child","kind":"wake","status":"unknown"})]),
        );
        let finished = events
            .iter()
            .find(|e| e.kind == "background_tasks_finished")
            .expect("closed");
        assert_eq!(finished.body["unknown"], 1);
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
    }

    #[test]
    fn grok_v1_counts_each_task_once_and_finishes_after_the_turn() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store.conn().execute("UPDATE sessions SET lifecycle='active',acp_protocol=1,open_turn_id='t',activity='running' WHERE id='s'",[]).unwrap();
        update(&store, 1, grok_update(false, false, &[("a", "running")]));
        update(
            &store,
            2,
            grok_update(true, false, &[("a", "running"), ("b", "running")]),
        );
        update(&store, 3, grok_update(false, false, &[("a", "succeeded")]));
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!((info.active, info.done, info.all), (1, 1, 2));
        assert_eq!(info.items[0].title, "build");
        let done = grok_update(true, false, &[("a", "succeeded"), ("b", "failed")]);
        let events = update(&store, 4, done.clone());
        assert!(!events.iter().any(|e| e.kind == "background_tasks_finished"));
        {
            let mut conn = store.conn();
            let tx = conn.transaction().unwrap();
            tx.execute("UPDATE sessions SET open_turn_id=NULL WHERE id='s'", [])
                .unwrap();
            let events = turn_ended(&tx, store.owner_id(), "s", "now").unwrap();
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].body["succeeded"], 1);
            assert_eq!(events[0].body["failed"], 1);
            tx.commit().unwrap();
        }
        assert!(
            !update(&store, 5, done)
                .iter()
                .any(|e| e.kind == "background_tasks_finished")
        );
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
    }

    #[test]
    fn grok_replay_resolves_known_tasks_without_resurrecting_history() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store
            .conn()
            .execute("UPDATE sessions SET lifecycle='active',acp_protocol=1 WHERE id='s'", [])
            .unwrap();
        update(&store, 1, grok_update(false, false, &[("current", "running")]));
        store.conn().execute("UPDATE sessions SET background_state=json_set(background_state,'$.reported',json('false')) WHERE id='s'",[]).unwrap();
        update(
            &store,
            2,
            grok_update(false, true, &[("old", "running"), ("current", "failed")]),
        );
        let events = update(&store, 3, grok_update(true, false, &[]));
        let summary = events.iter().find(|e| e.kind == "background_tasks_finished").unwrap();
        assert_eq!(summary.body["failed"], 1);
        assert_eq!(summary.body["unknown"], 0);
        update(&store, 4, grok_update(false, false, &[("next", "running")]));
        let events = update(&store, 5, grok_update(false, false, &[("next", "succeeded")]));
        assert!(events.iter().any(|e| e.kind == "background_tasks_finished"));
    }

    #[test]
    fn intermediate_idle_keeps_group_until_logical_turn_ends() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "claude", "/tmp", "hat", None).unwrap();
        store
            .conn()
            .execute(
                "UPDATE sessions SET lifecycle='active',acp_protocol=2,open_turn_id='t' WHERE id='s'",
                [],
            )
            .unwrap();
        update(
            &store,
            1,
            json!({"sessionUpdate":"state_update","state":"running","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        update(
            &store,
            2,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{}}),
        );
        let events = update(
            &store,
            3,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        assert!(!events.iter().any(|e| e.kind == "background_tasks_finished"));
        let activity: String = store
            .conn()
            .query_row("SELECT activity FROM sessions WHERE id='s'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(activity, "running");
        let mut conn = store.conn();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE sessions SET open_turn_id=NULL WHERE id='s'", [])
            .unwrap();
        let events = turn_ended(&tx, store.owner_id(), "s", "now").unwrap();
        assert_eq!(
            events.iter().filter(|e| e.kind == "background_tasks_finished").count(),
            1
        );
        assert!(turn_ended(&tx, store.owner_id(), "s", "now").unwrap().is_empty());
    }

    #[test]
    fn persisted_group_counts_and_summary_are_idempotent() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "claude", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{}}),
        );
        let ended = update(
            &store,
            4,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        let summary = ended.iter().find(|e| e.kind == "background_tasks_finished").unwrap();
        assert_eq!(summary.body["succeeded"], 1);
        assert!(
            update(
                &store,
                4,
                json!({"sessionUpdate":"state_update","state":"idle","background":[]})
            )
            .is_empty()
        );
        let repeated = update(
            &store,
            5,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        assert!(!repeated.iter().any(|e| e.kind == "background_tasks_finished"));
    }
    #[test]
    fn missing_snapshot_does_not_close_group_and_autonomous_state_is_visible() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        assert_eq!(
            store.find_session("s").unwrap().unwrap().activity.as_deref(),
            Some("running")
        );
        assert!(!store.open_turn("s", "autonomous-race", &[]).unwrap());
        let missing = update(&store, 3, json!({"sessionUpdate":"state_update","state":"idle"}));
        assert!(!missing.iter().any(|e| e.kind == "background_tasks_finished"));
        let conn = store.conn();
        let raw: String = conn
            .query_row("SELECT background_info FROM sessions WHERE id='s'", [], |r| r.get(0))
            .unwrap();
        let info: BackgroundInfo = serde_json::from_str(&raw).unwrap();
        assert!(info.stale);
        assert_eq!((info.active, info.done, info.all), (1, 0, 1));
    }

    #[test]
    fn native_child_state_does_not_replace_root_activity() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
        );
        store.ingest("s",3,&SessionBody::AcpUpdate { indexed:Indexed::default(), payload:json!({"sessionId":"native-child","update":{"sessionUpdate":"state_update","state":"idle","background":[]}})}).unwrap();
        assert_eq!(
            store.find_session("s").unwrap().unwrap().activity.as_deref(),
            Some("running")
        );
    }

    #[test]
    fn explicit_failure_wins_over_claude_missing_exit_fallback() {
        let mut outcome = Some("failed".into());
        merge_outcome(&mut outcome, "succeeded");
        assert_eq!(outcome.as_deref(), Some("failed"));
        let mut outcome = Some("cancelled".into());
        merge_outcome(&mut outcome, "unknown");
        assert_eq!(outcome.as_deref(), Some("cancelled"));
    }

    #[test]
    fn tool_and_its_terminal_count_as_one_background_process() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call","status":"completed","content":[{"type":"terminal","terminalId":"term"}]}),
        );
        update(
            &store,
            4,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"tool_call","toolCallId":"call"},{"type":"terminal","terminalId":"term"}]}),
        );
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!((info.active, info.done, info.all), (1, 0, 1));
        update(
            &store,
            5,
            json!({"sessionUpdate":"terminal_update","terminalId":"term","exitStatus":{"exitCode":0}}),
        );
        let events = update(
            &store,
            6,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        let summary = events.iter().find(|e| e.kind == "background_tasks_finished").unwrap();
        assert_eq!(summary.body["succeeded"], 1);
    }

    #[test]
    fn streamed_terminal_reference_deduplicates_the_invoking_tool() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"tool_call_content_chunk","toolCallId":"call","content":{"type":"terminal","terminalId":"term"}}),
        );
        update(
            &store,
            4,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"tool_call","toolCallId":"call"},{"type":"terminal","terminalId":"term"}]}),
        );
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!((info.active, info.all), (1, 1));
    }

    #[test]
    fn terminal_relation_chunks_append_and_array_or_null_replaces() {
        let mut links = BTreeSet::new();
        terminal_links(
            "tool_call_content_chunk",
            Some(&json!({"type":"terminal","terminalId":"a"})),
            &mut links,
        );
        terminal_links(
            "tool_call_content_chunk",
            Some(&json!({"type":"terminal","terminalId":"b"})),
            &mut links,
        );
        terminal_links("tool_call_update", None, &mut links);
        assert_eq!(links.len(), 2);
        terminal_links(
            "tool_call_update",
            Some(&json!([{"type":"terminal","terminalId":"c"}])),
            &mut links,
        );
        assert_eq!(links, BTreeSet::from(["c".into()]));
        terminal_links("tool_call_update", Some(&Value::Null), &mut links);
        assert!(links.is_empty());
    }

    #[test]
    fn completion_before_first_snapshot_is_preserved_and_signal_is_failure() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "a".into(),
                    indexed: Indexed {
                        acp_protocol: Some(2),
                        ..Default::default()
                    },
                    agent_home: None,
                },
            )
            .unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"signal":"SIGSEGV"}}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        let events = update(
            &store,
            4,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        assert_eq!(
            events
                .iter()
                .find(|e| e.kind == "background_tasks_finished")
                .unwrap()
                .body["failed"],
            1
        );
    }

    #[test]
    fn unknown_future_work_can_finish_with_unknown_outcome() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store.ingest("s", 1, &SessionBody::session_started("r", "a")).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"future_work","id":"x"}]}),
        );
        let events = update(
            &store,
            3,
            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
        );
        assert_eq!(
            events
                .iter()
                .find(|e| e.kind == "background_tasks_finished")
                .unwrap()
                .body["unknown"],
            1
        );
    }

    #[test]
    fn v2_background_permission_does_not_override_foreground_state() {
        use hennery_proto::frames::{PendingExtract, PendingKind, PendingResolution};
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "a".into(),
                    indexed: Indexed {
                        acp_protocol: Some(2),
                        ..Default::default()
                    },
                    agent_home: None,
                },
            )
            .unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
        );
        store
            .ingest(
                "s",
                3,
                &SessionBody::PendingOpened {
                    pending_id: "p".into(),
                    indexed: Indexed {
                        pending: Some(Box::new(PendingExtract {
                            id: "p".into(),
                            kind: PendingKind::Permission,
                            option_ids: Some(vec!["allow".into()]),
                            title: None,
                        })),
                        ..Default::default()
                    },
                    payload: json!({}),
                },
            )
            .unwrap();
        assert_eq!(
            store.find_session("s").unwrap().unwrap().activity.as_deref(),
            Some("running")
        );
        update(
            &store,
            4,
            json!({"sessionUpdate":"state_update","state":"requires_action","background":[]}),
        );
        store
            .ingest(
                "s",
                5,
                &SessionBody::PendingResolved {
                    pending_id: "p".into(),
                    resolution: PendingResolution::Cancelled,
                    reason: None,
                },
            )
            .unwrap();
        assert_eq!(
            store.find_session("s").unwrap().unwrap().activity.as_deref(),
            Some("blocked")
        );
    }

    fn v2_session(agent: &str) -> Store {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", agent, "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "a".into(),
                    indexed: Indexed {
                        acp_protocol: Some(2),
                        ..Default::default()
                    },
                    agent_home: None,
                },
            )
            .unwrap();
        store
    }
    fn listing(state: &str, children: &[&str]) -> Value {
        let background: Vec<_> = children
            .iter()
            .map(|id| json!({"type":"subagent","sessionId":id}))
            .collect();
        json!({"sessionUpdate":"state_update","state":state,"background":background})
    }
    fn child_state(id: &str, state: &str, stop_reason: Option<&str>) -> Value {
        let mut state = json!({"state":state});
        if let Some(reason) = stop_reason {
            state["stopReason"] = json!(reason);
        }
        json!({"sessionUpdate":"subagent_update","sessionId":id,"state":state})
    }
    fn finished(events: &[EventDto]) -> Option<&Value> {
        events
            .iter()
            .find(|e| e.kind == "background_tasks_finished")
            .map(|e| &e.body)
    }

    #[test]
    fn subagent_listed_again_after_its_group_closed_is_active_again() {
        let store = v2_session("claude");
        update(&store, 2, listing("running", &["child"]));
        update(&store, 3, child_state("child", "idle", Some("end_turn")));
        let events = update(&store, 4, listing("idle", &[]));
        assert_eq!(finished(&events).unwrap()["succeeded"], 1);
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
        // The same subagent (same session id) is run again in the background.
        update(&store, 5, child_state("child", "running", None));
        update(&store, 6, listing("idle", &["child"]));
        let info = store
            .find_session_item("s")
            .unwrap()
            .unwrap()
            .background
            .expect("a resumed subagent is background work again");
        assert_eq!((info.active, info.done, info.all), (1, 0, 1));
        assert_eq!(info.items[0].status, "running");
        update(&store, 7, child_state("child", "idle", Some("cancelled")));
        let events = update(&store, 8, listing("idle", &[]));
        let summary = finished(&events).unwrap();
        assert_eq!(
            (summary["cancelled"].as_u64(), summary["succeeded"].as_u64()),
            (Some(1), Some(0))
        );
    }

    #[test]
    fn terminals_stay_retired_after_their_group_closed() {
        let store = v2_session("codex");
        update(
            &store,
            2,
            json!({"sessionUpdate":"state_update","state":"running","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
        );
        assert!(finished(&update(&store, 4, listing("idle", &[]))).is_some());
        update(
            &store,
            5,
            json!({"sessionUpdate":"state_update","state":"idle","background":[{"type":"terminal","terminalId":"t"}]}),
        );
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
    }

    #[test]
    fn subagent_entry_is_titled_from_its_announcement_or_as_subagent() {
        let store = v2_session("claude");
        update(
            &store,
            2,
            json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Scout","capabilities":{"cancel":{}}}),
        );
        update(&store, 3, listing("running", &["child", "quiet"]));
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        let titles: Vec<(&str, &str, &str)> = info
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.kind.as_str(), item.title.as_str()))
            .collect();
        assert_eq!(
            titles,
            [
                ("subagent:child", "subagent", "Scout"),
                ("subagent:quiet", "subagent", "Subagent")
            ]
        );
        // A title that arrives after the list renames the entry.
        update(
            &store,
            4,
            json!({"sessionUpdate":"subagent_update","sessionId":"quiet","title":"Reviewer"}),
        );
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!(info.items[1].title, "Reviewer");
    }

    #[test]
    fn subagent_outcome_comes_from_its_idle_stop_reason_only() {
        for (stop_reason, expected) in [
            (Some("end_turn"), "succeeded"),
            (Some("cancelled"), "cancelled"),
            (Some("error"), "failed"),
            (Some("max_turn_requests"), "failed"),
            (None, "unknown"),
        ] {
            let store = v2_session("codex");
            update(&store, 2, listing("running", &["child"]));
            update(&store, 3, child_state("child", "idle", stop_reason));
            let events = update(&store, 4, listing("idle", &[]));
            let summary = finished(&events).unwrap_or_else(|| panic!("{stop_reason:?} closes the group"));
            assert_eq!(summary[expected], 1, "{stop_reason:?} is {expected}: {summary}");
            for other in ["succeeded", "failed", "cancelled", "unknown"] {
                if other != expected {
                    assert_eq!(summary[other], 0, "{stop_reason:?} is only {expected}: {summary}");
                }
            }
        }
    }

    #[test]
    fn subagent_idle_after_the_list_dropped_it_still_counts_while_the_turn_is_open() {
        let store = v2_session("claude");
        store
            .conn()
            .execute("UPDATE sessions SET open_turn_id='t' WHERE id='s'", [])
            .unwrap();
        update(&store, 2, listing("running", &["child"]));
        assert!(finished(&update(&store, 3, listing("idle", &[]))).is_none());
        update(&store, 4, child_state("child", "idle", Some("end_turn")));
        let mut conn = store.conn();
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE sessions SET open_turn_id=NULL WHERE id='s'", [])
            .unwrap();
        let events = turn_ended(&tx, store.owner_id(), "s", "now").unwrap();
        let summary = finished(&events).unwrap();
        assert_eq!(
            (summary["succeeded"].as_u64(), summary["unknown"].as_u64()),
            (Some(1), Some(0))
        );
    }

    #[test]
    fn late_list_after_the_subagent_ended_closes_with_its_outcome_once() {
        let store = v2_session("claude");
        update(
            &store,
            2,
            json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Scout","state":{"state":"running"}}),
        );
        update(&store, 3, child_state("child", "idle", Some("end_turn")));
        assert!(finished(&update(&store, 4, listing("idle", &["child"]))).is_none());
        let events = update(&store, 5, listing("idle", &[]));
        assert_eq!(finished(&events).unwrap()["succeeded"], 1);
        // The same end and the same empty list again: nothing new.
        update(&store, 6, child_state("child", "idle", Some("end_turn")));
        assert!(finished(&update(&store, 7, listing("idle", &[]))).is_none());
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
    }

    #[test]
    fn same_events_delivered_again_change_nothing() {
        let store = v2_session("codex");
        update(&store, 2, listing("running", &["child"]));
        assert!(update(&store, 2, listing("running", &["child"])).is_empty());
        update(&store, 3, child_state("child", "idle", Some("end_turn")));
        let closed = update(&store, 4, listing("idle", &[]));
        assert!(finished(&closed).is_some());
        assert!(update(&store, 4, listing("idle", &[])).is_empty());
        assert!(store.find_session_item("s").unwrap().unwrap().background.is_none());
    }

    #[test]
    fn nested_subagents_count_only_the_roots_children() {
        let store = v2_session("claude");
        // The child's own list, mirrored in the root's subagent_update, names a grandchild.
        update(
            &store,
            2,
            json!({"sessionUpdate":"subagent_update","sessionId":"child","state":{"state":"running","background":[{"type":"subagent","sessionId":"grandchild"}]}}),
        );
        update(&store, 3, listing("running", &["child"]));
        // The child's session reports its list on its own stream.
        store
            .ingest(
                "s",
                4,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":"child","update":{"sessionUpdate":"state_update","state":"running","background":[{"type":"subagent","sessionId":"grandchild"}]}}),
                },
            )
            .unwrap();
        store
            .ingest(
                "s",
                5,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":"child","update":{"sessionUpdate":"subagent_update","sessionId":"grandchild","title":"Deep","state":{"state":"running"}}}),
                },
            )
            .unwrap();
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        assert_eq!(info.all, 1);
        assert_eq!(info.items[0].id, "subagent:child");
    }

    #[test]
    fn stored_state_with_the_old_other_key_is_read_as_the_subagent() {
        let store = v2_session("codex");
        let old_active = "other:{\"type\":\"subagent\",\"sessionId\":\"child\"}";
        let old_retired = "other:{\"type\":\"subagent\",\"sessionId\":\"done\"}";
        let state = json!({
            "idle": false, "adapter_idle": false, "reported": true,
            "members": { old_active: {"title": old_active, "kind": "subagent", "status": "running", "outcome": null, "active": true} },
            "retired": [old_retired, "terminal:t"],
            "entities": {},
            "group": 1
        });
        store
            .conn()
            .execute(
                "UPDATE sessions SET background_state=?1 WHERE id='s'",
                params![state.to_string()],
            )
            .unwrap();
        update(&store, 2, listing("running", &["child", "done"]));
        let info = store.find_session_item("s").unwrap().unwrap().background.unwrap();
        let ids: Vec<&str> = info.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["subagent:child", "subagent:done"]);
        assert_eq!((info.active, info.done, info.all), (2, 0, 2));
        assert_eq!(info.items[0].title, "Subagent", "the raw key is not a title");
        update(&store, 3, child_state("child", "idle", Some("end_turn")));
        update(&store, 4, child_state("done", "idle", Some("end_turn")));
        let events = update(&store, 5, listing("idle", &[]));
        let summary = finished(&events).unwrap();
        assert_eq!(
            (summary["succeeded"].as_u64(), summary["unknown"].as_u64()),
            (Some(2), Some(0))
        );
    }

    #[test]
    fn a_rerun_that_ends_before_its_late_listing_keeps_its_outcome() {
        let store = v2_session("claude");
        update(&store, 2, listing("running", &["child"]));
        update(&store, 3, child_state("child", "idle", Some("end_turn")));
        assert!(finished(&update(&store, 4, listing("idle", &[]))).is_some());
        // The next run: running, its end, and only then the list that names it.
        update(&store, 5, child_state("child", "running", None));
        update(&store, 6, child_state("child", "idle", Some("end_turn")));
        assert!(finished(&update(&store, 7, listing("idle", &["child"]))).is_none());
        let events = update(&store, 8, listing("idle", &[]));
        let summary = finished(&events).unwrap();
        assert_eq!(
            (summary["succeeded"].as_u64(), summary["unknown"].as_u64()),
            (Some(1), Some(0))
        );
    }
}
