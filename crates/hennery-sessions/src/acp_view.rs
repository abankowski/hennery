//! Immutable per-group view seeds; raw ACP event bodies stay unchanged.
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use hennery_proto::rest::EventDto;
use hennery_view::fold::{Fold, PREAMBLE, group_key};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// The session's roots: every `agent_session_id` a `session_started` of
/// the session reported (its start, a resume, a change of id) and the one
/// the session holds now. An `acp_update` whose `payload.sessionId` is
/// none of them is a subagent's (Grok 1.0.116 over ACP v1, codex-acp and
/// claude-agent-acp over v2 stream a child's updates on the root's
/// connection under the child's id): `mark` puts the child's id on the
/// event as `_view_child` for the fold, never into storage. With no root
/// known, nothing is a child's: the root's text is never hidden by a
/// missing fact (design 2026-12-27, ruling 5). The same rule, walked
/// turn by turn instead of loaded as a set, names a counted turn's root
/// in `usage_recount` (`current_root`): a change here is a change there.
pub(crate) struct Roots(HashSet<String>);

/// SQL: the `acp_update` row `e` is the root's, by the same rule
/// (`?1` the owner, `?2` the session).
pub(crate) const ROOT_UPDATE: &str = "(json_extract(e.body,'$.payload.sessionId') IS NULL
   OR json_extract(e.body,'$.payload.sessionId') IN (
        SELECT json_extract(body,'$.agent_session_id') FROM events
         WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'session_started' AND applied = 1
        UNION SELECT agent_session_id FROM sessions WHERE owner_id = ?1 AND id = ?2)
   OR (NOT EXISTS (SELECT 1 FROM events WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'session_started'
                     AND applied = 1 AND json_extract(body,'$.agent_session_id') IS NOT NULL)
       AND NOT EXISTS (SELECT 1 FROM sessions WHERE owner_id = ?1 AND id = ?2 AND agent_session_id IS NOT NULL)))";

/// SQL: the `acp_update` row `e` is a text chunk of the session, by the
/// partial index `events_work_last_message` (`?1` the owner, `?2` the
/// session).
const TEXT_CHUNK: &str = "e.owner_id = ?1 AND e.session_id=?2 AND e.applied=1
         AND e.kind='acp_update' AND json_extract(e.body,'$.payload.update.sessionUpdate')='agent_message_chunk'
         AND json_extract(e.body,'$.payload.update.content.type')='text'
         AND length(json_extract(e.body,'$.payload.update.content.text'))>0";

/// The query behind Work's `last_message_at`: when the root last spoke,
/// over the partial index `events_work_last_message`, named so the planner
/// never prefers another (the review measured 103 ms when it chose
/// `events_by_kind`). It lives beside `ROOT_UPDATE` so the owner audit
/// (`hennery-testkit/tests/owner_filter.rs`) resolves every `{CONST}` of
/// it from one file.
pub(crate) fn last_message_queries() -> [String; 1] {
    [format!(
        "SELECT e.ts FROM events e INDEXED BY events_work_last_message WHERE {TEXT_CHUNK} AND {ROOT_UPDATE}
         ORDER BY e.event_id DESC LIMIT 1"
    )]
}

impl Roots {
    pub(crate) fn load(conn: &Connection, owner: &str, session: &str) -> Result<Self> {
        let mut stmt = conn.prepare_cached(
            "SELECT json_extract(body,'$.agent_session_id') FROM events
             WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'session_started' AND applied = 1
             UNION SELECT agent_session_id FROM sessions WHERE owner_id = ?1 AND id = ?2",
        )?;
        let roots = stmt
            .query_map(params![owner, session], |r| r.get::<_, Option<String>>(0))?
            .filter_map(|row| row.transpose())
            .collect::<Result<HashSet<String>, _>>()?;
        Ok(Self(roots))
    }

    /// Mark `event` as a subagent's when it is one.
    /// Whether an update's payload is a root's: no roots known, no
    /// `sessionId`, or one of the session's roots.
    pub(crate) fn owns(&self, payload: &Value) -> bool {
        self.0.is_empty()
            || payload
                .get("sessionId")
                .and_then(Value::as_str)
                .is_none_or(|id| self.0.contains(id))
    }

    pub(crate) fn mark(&self, event: &mut EventDto) {
        if event.kind != "acp_update" {
            return;
        }
        let Some(payload) = event.body.get("payload") else {
            return;
        };
        if !self.owns(payload) {
            let id = payload["sessionId"].clone();
            event.body["_view_child"] = id;
        }
    }
}

/// Every event a reader folds goes through here: a subagent's update is
/// marked (`Roots`), and a v2 entity's event carries its prefix and seed
/// (`enrich`). The index, a page's events, the stream's and the resume's,
/// and the Work snapshot all read the same.
/// Whether a root the session has just learnt (`new_root`, from the
/// applied `session_started` event `start`) changes how an update already
/// stored reads: with no root known before, every update under another id
/// was the root's and is a subagent's now; with roots known, an update
/// under the new id was a subagent's and is the root's now. Then the
/// session's index is built again (`reset_index_in`), so the index, the
/// stream and a page read the same. A root known already changes nothing.
pub(crate) fn root_changes_reading(
    conn: &Connection,
    owner: &str,
    session: &str,
    start: i64,
    previous_root: Option<&str>,
    new_root: &str,
) -> Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT json_extract(body,'$.agent_session_id') FROM events
         WHERE owner_id = ?1 AND session_id = ?2 AND kind = 'session_started' AND applied = 1 AND event_id <> ?3",
    )?;
    let mut before = stmt
        .query_map(params![owner, session, start], |r| r.get::<_, Option<String>>(0))?
        .filter_map(|row| row.transpose())
        .collect::<Result<HashSet<String>, _>>()?;
    before.extend(previous_root.map(str::to_owned));
    if before.contains(new_root) {
        return Ok(false);
    }
    let sql = if before.is_empty() {
        "SELECT EXISTS (SELECT 1 FROM events WHERE owner_id = ?1 AND session_id = ?2 AND applied = 1
            AND kind = 'acp_update' AND event_id < ?3
            AND json_extract(body,'$.payload.sessionId') IS NOT NULL
            AND json_extract(body,'$.payload.sessionId') <> ?4)"
    } else {
        "SELECT EXISTS (SELECT 1 FROM events WHERE owner_id = ?1 AND session_id = ?2 AND applied = 1
            AND kind = 'acp_update' AND event_id < ?3
            AND json_extract(body,'$.payload.sessionId') = ?4)"
    };
    Ok(conn.query_row(sql, params![owner, session, start, new_root], |r| r.get(0))?)
}

pub(crate) fn enrich_all(conn: &Connection, owner: &str, session: &str, events: &mut [EventDto]) -> Result<()> {
    let roots = Roots::load(conn, owner, session)?;
    for event in events {
        roots.mark(event);
        enrich(conn, owner, event)?;
    }
    Ok(())
}

fn identity(event: &EventDto) -> Option<(String, String)> {
    if event.kind != "acp_update" {
        return None;
    }
    let payload = event.body.get("payload")?;
    let update = payload.get("update").unwrap_or(payload);
    let (kind, field) = match update["sessionUpdate"].as_str()? {
        "terminal_update" | "terminal_output_chunk" => ("terminal", "terminalId"),
        "tool_call" | "tool_call_update" | "tool_call_content_chunk" => ("tool", "toolCallId"),
        "agent_message" | "agent_message_chunk" => ("message", "messageId"),
        "agent_thought" | "agent_thought_chunk" => ("thought", "messageId"),
        "subagent_update" => ("subagent", "sessionId"),
        "session_message" | "session_message_chunk" => ("session_message", "messageId"),
        _ => return None,
    };
    let wire_id = update[field].as_str().filter(|v| !v.is_empty() && v.len() <= 256)?;
    let lineage = payload["sessionId"].as_str()?;
    let prefix: String = Sha256::digest(lineage.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Some((format!("{prefix}:{kind}:{wire_id}"), prefix))
}

pub(crate) fn enrich(conn: &Connection, owner: &str, event: &mut EventDto) -> Result<()> {
    enrich_with(conn, owner, event, true)
}

/// `enrich` without the snapshot: the entity's prefix, never what it held
/// before this event's group (its seed and terminal bytes). A plugin reads
/// a turn so, from its start: what an entity held before the turn may be
/// from before the plugin's grant.
pub(crate) fn enrich_unseeded(conn: &Connection, owner: &str, event: &mut EventDto) -> Result<()> {
    enrich_with(conn, owner, event, false)
}

fn enrich_with(conn: &Connection, owner: &str, event: &mut EventDto, seeded: bool) -> Result<()> {
    let row: Option<(String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT prefix,seed,terminal_bytes FROM acp_view_refs WHERE owner_id = ?1 AND session_id=?2 AND event_id=?3",
            params![owner, event.session_id, event.event_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((prefix, seed, bytes)) = row {
        let (seed, bytes) = if seeded { (seed, bytes) } else { (None, None) };
        decorate(event, &prefix, seed.as_deref(), bytes.as_deref())?;
    }
    Ok(())
}

fn decorate(event: &mut EventDto, prefix: &str, seed: Option<&str>, bytes: Option<&str>) -> Result<()> {
    event.body["_view_entity_prefix"] = json!(prefix);
    if !event.body.get("indexed").is_some_and(Value::is_object) {
        event.body["indexed"] = json!({});
    }
    event.body["indexed"]["acp_protocol"] = json!(2);
    if let Some(seed) = seed {
        event.body["_view_seed"] = serde_json::from_str(seed)?;
    }
    if let Some(bytes) = bytes {
        event.body["_view_terminal_bytes"] = json!(bytes);
    }
    Ok(())
}

pub(crate) fn project(tx: &Transaction<'_>, owner: &str, event: &mut EventDto) -> Result<()> {
    let Some((key, prefix)) = identity(event) else {
        return Ok(());
    };
    let version: Option<u16> = tx.query_row(
        "SELECT acp_protocol FROM sessions WHERE owner_id = ?1 AND id=?2",
        params![owner, event.session_id],
        |r| r.get(0),
    )?;
    if version != Some(2) {
        return Ok(());
    }
    let group: Option<(i64,String)> = tx.query_row(
        "SELECT event_id,body FROM events WHERE owner_id = ?1 AND session_id=?2 AND kind='user_turn' AND applied=1 AND event_id<?3 ORDER BY event_id DESC LIMIT 1",
        params![owner,event.session_id,event.event_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let group_id = match &group {
        Some((id, body)) => {
            let body: Value = serde_json::from_str(body)?;
            group_key(*id, body["turn_id"].as_str())
        }
        None => PREAMBLE.into(),
    };
    let previous: Option<(String, String)> = tx
        .query_row(
            "SELECT item,terminal_bytes FROM acp_view_entities WHERE owner_id = ?1 AND session_id=?2 AND entity_key=?3",
            params![owner, event.session_id, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let first: bool = !tx.query_row("SELECT EXISTS(SELECT 1 FROM acp_view_refs WHERE owner_id = ?1 AND session_id=?2 AND entity_key=?3 AND group_id=?4)",params![owner,event.session_id,key,group_id],|r|r.get::<_,bool>(0))?;
    tx.execute("INSERT INTO acp_view_refs(event_id,owner_id,session_id,entity_key,group_id,prefix,seed,terminal_bytes) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![event.event_id,owner,event.session_id,key,group_id,prefix,if first {previous.as_ref().map(|p|&p.0)}else{None},if first {previous.as_ref().map(|p|&p.1)}else{None}])?;
    // Fold one bounded entity from its pre-update state, in the current group.
    let mut fold = Fold::new();
    if let Some((event_id, body)) = group {
        fold.apply(
            &EventDto {
                event_id,
                session_id: event.session_id.clone(),
                host_seq: None,
                kind: "user_turn".into(),
                body: serde_json::from_str(&body)?,
                ts: event.ts.clone(),
            },
            &|_: &str| false,
        );
        fold.take();
    }
    let mut hydrated = event.clone();
    Roots::load(tx, owner, &event.session_id)?.mark(&mut hydrated);
    decorate(
        &mut hydrated,
        &prefix,
        previous.as_ref().map(|p| p.0.as_str()),
        previous.as_ref().map(|p| p.1.as_str()),
    )?;
    fold.apply(&hydrated, &|_: &str| false);
    if let Some((item, bytes)) = fold.entity_state(&hydrated) {
        tx.execute("INSERT INTO acp_view_entities(owner_id,session_id,entity_key,item,terminal_bytes,last_event) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(owner_id,session_id,entity_key) DO UPDATE SET item=excluded.item,terminal_bytes=excluded.terminal_bytes,last_event=excluded.last_event",params![owner,event.session_id,key,serde_json::to_string(&item)?,STANDARD.encode(bytes),event.event_id])?;
    }
    // Durable per-entity snapshots are individually bounded by Fold. Loading
    // one row keeps working memory bounded without evicting an ongoing entity
    // merely because many unrelated messages arrived. Session deletion scrubs
    // both this projection and the immutable historical seeds.
    enrich(tx, owner, event)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use hennery_proto::frames::{Indexed, ParkReason, SessionBody};

    fn update(store: &Store, seq: u64, value: Value) -> Vec<EventDto> {
        store
            .ingest(
                "s",
                seq,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":"lineage","update":value}),
                },
            )
            .unwrap()
    }

    #[test]
    fn late_terminal_patch_has_preupdate_seed_and_raw_replay_stays_identical() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        let started = SessionBody::SessionStarted {
            request_id: "r".into(),
            agent_session_id: "lineage".into(),
            indexed: Indexed {
                acp_protocol: Some(2),
                ..Default::default()
            },
            agent_home: None,
        };
        store.ingest("s", 1, &started).unwrap();
        update(
            &store,
            2,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"sleep 8"}),
        );
        // A different user-turn group, with its own foreground lifecycle.
        assert!(store.open_turn("s", "turn-2", &[]).unwrap());
        store
            .ingest(
                "s",
                3,
                &SessionBody::TurnStarted {
                    request_id: "p".into(),
                    turn_id: "turn-2".into(),
                },
            )
            .unwrap();
        let patch = SessionBody::AcpUpdate {
            indexed: Indexed::default(),
            payload: json!({"sessionId":"lineage","update":{"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}}),
        };
        let result = store.ingest("s", 4, &patch).unwrap();
        let event = result.iter().find(|e| e.kind == "acp_update").unwrap();
        assert_eq!(event.body["_view_seed"]["command"], "sleep 8");
        assert!(store.ingest("s", 4, &patch).unwrap().is_empty());
        let raw: String = store
            .conn()
            .query_row("SELECT body FROM events WHERE host_seq=4", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains("_view_seed"));
        let mut fold = Fold::new();
        fold.apply(event, &|_: &str| false);
        let (terminal, _) = fold.entity_state(event).unwrap();
        let terminal = serde_json::to_value(terminal).unwrap();
        assert_eq!(terminal["command"], "sleep 8");
        assert_eq!(terminal["exit_code"], 0);
    }

    #[test]
    fn native_entities_seed_sparse_patches_across_turns_without_rewriting_raw_events() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "lineage".into(),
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
            json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Scout","state":{"state":"running"}}),
        );
        update(
            &store,
            3,
            json!({"sessionUpdate":"session_message_chunk","messageId":"m","content":{"type":"text","text":"evidence"}}),
        );
        assert!(store.open_turn("s", "later", &[]).unwrap());
        store
            .ingest(
                "s",
                4,
                &SessionBody::TurnStarted {
                    request_id: "p".into(),
                    turn_id: "later".into(),
                },
            )
            .unwrap();
        let child = update(
            &store,
            5,
            json!({"sessionUpdate":"subagent_update","sessionId":"child","state":{"state":"idle","stopReason":"end_turn","background":[]}}),
        );
        let message = update(
            &store,
            6,
            json!({"sessionUpdate":"session_message","messageId":"m","senderSessionId":"child","recipientSessionId":"parent"}),
        );
        for (events, field, expected) in [(child, "title", "Scout"), (message, "sender_session_id", "child")] {
            let event = events.iter().find(|e| e.kind == "acp_update").unwrap();
            assert!(event.body.get("_view_seed").is_some());
            let mut fold = Fold::new();
            fold.apply(event, &|_: &str| false);
            let item = serde_json::to_value(fold.entity_state(event).unwrap().0).unwrap();
            assert_eq!(item[field], expected);
            if item["kind"] == "session_message" {
                assert_eq!(item["content"][0]["text"], "evidence");
            }
        }
        let raw: String = store
            .conn()
            .query_row("SELECT body FROM events WHERE host_seq=6", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains("_view_seed"));
    }

    #[test]
    fn many_intervening_entities_do_not_evict_ongoing_terminal_state() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "codex", "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "lineage".into(),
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
            json!({"sessionUpdate":"terminal_update","terminalId":"long","command":"sleep 300","output":{"data":"aGVsbG8="}}),
        );
        for index in 0..300 {
            update(
                &store,
                index + 3,
                json!({"sessionUpdate":"agent_message_chunk","messageId":format!("other-{index}"),"content":{"type":"text","text":"unrelated"}}),
            );
        }
        assert!(store.open_turn("s", "later-turn", &[]).unwrap());
        store
            .ingest(
                "s",
                303,
                &SessionBody::TurnStarted {
                    request_id: "p".into(),
                    turn_id: "later-turn".into(),
                },
            )
            .unwrap();
        let events = update(
            &store,
            304,
            json!({"sessionUpdate":"terminal_update","terminalId":"long","exitStatus":{"exitCode":0}}),
        );
        let event = events.iter().find(|event| event.kind == "acp_update").unwrap();
        let mut fold = Fold::new();
        fold.apply(event, &|_: &str| false);
        let (item, _) = fold.entity_state(event).unwrap();
        let item = serde_json::to_value(item).unwrap();
        assert_eq!(item["command"], "sleep 300");
        assert_eq!(item["output"], "hello");
        assert_eq!(item["exit_code"], 0);
    }

    fn started(store: &Store, seq: u64, root: &str) {
        store
            .ingest("s", seq, &SessionBody::session_started("r", root))
            .unwrap();
    }

    fn update_under(store: &Store, seq: u64, session: &str, text: &str) {
        store
            .ingest(
                "s",
                seq,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":session,"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}),
                },
            )
            .unwrap();
    }

    /// What a reader folds: every event of the session, marked.
    fn children(store: &Store) -> Vec<(String, Option<String>)> {
        store
            .events("s", 0, 100)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == "acp_update")
            .map(|e| {
                (
                    e.body["payload"]["update"]["content"]["text"].as_str().unwrap().into(),
                    e.body.get("_view_child").and_then(Value::as_str).map(str::to_owned),
                )
            })
            .collect()
    }

    /// Grok streams a subagent's updates under the child's session id on
    /// the root's connection: a reader sees them marked as the child's,
    /// the root's and an update without a session id not. The mark is
    /// never stored.
    #[test]
    fn a_childs_update_is_marked_and_the_roots_is_not() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        started(&store, 1, "root");
        update_under(&store, 2, "root", "root text");
        update_under(&store, 3, "sub", "child text");
        store
            .ingest(
                "s",
                4,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"no session"}}}),
                },
            )
            .unwrap();
        assert_eq!(
            children(&store),
            [
                ("root text".to_string(), None),
                ("child text".to_string(), Some("sub".to_string())),
                ("no session".to_string(), None)
            ]
        );
        let raw: String = store
            .conn()
            .query_row("SELECT body FROM events WHERE host_seq=3", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains("_view_child"));
    }

    /// A real resume: the session parks, the resume is requested and the
    /// host announces it under a new id (an applied `session_started`).
    /// Both ids are roots; a late chunk under the first is the root's.
    #[test]
    fn a_former_root_is_still_the_root_after_a_resume() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        started(&store, 1, "first");
        update_under(&store, 2, "first", "before");
        update_under(&store, 3, "sub", "child");
        store
            .ingest(
                "s",
                4,
                &SessionBody::SessionParked {
                    reason: ParkReason::Idle,
                },
            )
            .unwrap();
        assert!(matches!(
            store.request_resume("s", "hat").unwrap(),
            crate::store::ResumeRequest::Starting { .. }
        ));
        started(&store, 5, "second");
        assert_eq!(
            store.find_session("s").unwrap().unwrap().agent_session_id.as_deref(),
            Some("second")
        );
        update_under(&store, 6, "second", "after");
        update_under(&store, 7, "first", "late from the first");
        assert_eq!(
            children(&store),
            [
                ("before".to_string(), None),
                ("child".to_string(), Some("sub".to_string())),
                ("after".to_string(), None),
                ("late from the first".to_string(), None)
            ]
        );
    }

    /// A `session_started` the collector did not apply (a retried start
    /// for a session already active) makes no root: an update under its
    /// id is a child's, before the start and after it alike, so the
    /// reading of what was indexed before never changes.
    #[test]
    fn a_rejected_start_is_not_a_root() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        started(&store, 1, "a");
        update_under(&store, 2, "a", "A");
        update_under(&store, 3, "b", "B");
        let rejected = store
            .ingest("s", 4, &SessionBody::session_started("again", "b"))
            .unwrap();
        assert!(rejected.is_empty(), "a start for an active session is not applied");
        update_under(&store, 5, "b", "C");
        assert_eq!(
            children(&store),
            [
                ("A".to_string(), None),
                ("B".to_string(), Some("b".to_string())),
                ("C".to_string(), Some("b".to_string()))
            ]
        );
    }

    /// No root known (an older fixture, a session whose start was never
    /// stored): nothing is a child's. The root's text is never hidden.
    #[test]
    fn without_roots_every_update_is_the_roots() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        update_under(&store, 1, "whoever", "text");
        update_under(&store, 2, "sub", "more");
        assert_eq!(
            children(&store),
            [("text".to_string(), None), ("more".to_string(), None)]
        );
    }
}
