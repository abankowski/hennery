//! Owner-scoped, monotonic observation of agent activity. Receipts never
//! answer a question or change session ordering.
use crate::{hub::Hub, store::Store};
use anyhow::Result;
use hennery_proto::{frames::SessionBody, rest::EventDto};
use hennery_view::api::UnseenActivity;
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) fn record(conn: &Connection, owner: &str, session: &str, event: i64, body: &SessionBody) -> Result<()> {
    let meaningful = match body {
        // A subagent's text and tools are its own work, not the root's
        // reply: they leave the session as seen as it was.
        SessionBody::AcpUpdate { payload, .. } => {
            matches!(
                payload
                    .pointer("/update/sessionUpdate")
                    .and_then(serde_json::Value::as_str),
                Some("agent_message_chunk" | "agent_thought_chunk" | "tool_call" | "tool_call_update" | "plan")
            ) && crate::acp_view::Roots::load(conn, owner, session)?.owns(payload)
        }
        SessionBody::PendingOpened { .. } | SessionBody::TurnEnded { .. } | SessionBody::StartFailed { .. } => true,
        _ => false,
    };
    let empty_chunk = matches!(body, SessionBody::AcpUpdate { payload, .. }
        if payload.pointer("/update/content/text").and_then(serde_json::Value::as_str) == Some(""));
    if meaningful && !empty_chunk {
        conn.execute(
            "UPDATE sessions SET unseen_event_id = ?3 WHERE owner_id = ?1 AND id = ?2
             AND lifecycle<>'deleted' AND EXISTS(SELECT 1 FROM events e WHERE e.owner_id = ?1
                AND e.session_id = ?2 AND e.event_id = ?3 AND e.applied=1)",
            params![owner, session, event],
        )?;
    }
    Ok(())
}

pub(crate) fn unseen(conn: &Connection, owner: &str, session: &str) -> Result<Option<UnseenActivity>> {
    Ok(conn
        .query_row(
            "SELECT unseen_event_id FROM sessions s WHERE owner_id = ?1 AND id = ?2
         AND unseen_event_id>seen_event_id AND lifecycle<>'deleted'
         AND NOT EXISTS(SELECT 1 FROM purged_hats h WHERE h.owner_id = ?1 AND h.hat_id=s.hat_id)",
            params![owner, session],
            |r| Ok(UnseenActivity { event_id: r.get(0)? }),
        )
        .optional()?)
}

pub(crate) fn acknowledge_in(conn: &Connection, owner: &str, session: &str, event: i64) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE sessions SET seen_event_id = min(unseen_event_id, ?3)
         WHERE owner_id = ?1 AND id = ?2 AND seen_event_id<min(unseen_event_id, ?3)",
        params![owner, session, event],
    )?)
}

pub(crate) fn receipt_in(conn: &Connection, owner: &str, session: &str, kind: &str, event: i64) -> Result<EventDto> {
    let ts = crate::store::stamp_ago(std::time::Duration::ZERO);
    let body = serde_json::json!({"event_id": event});
    conn.execute(
        "INSERT INTO events(owner_id,session_id,kind,body,ts) VALUES (?1,?2,?3,?4,?5)",
        params![owner, session, kind, body.to_string(), ts],
    )?;
    Ok(EventDto {
        event_id: conn.last_insert_rowid(),
        session_id: session.into(),
        host_seq: None,
        kind: kind.into(),
        body,
        ts,
    })
}

impl Store {
    /// A captured transcript cursor only. A late acknowledgement cannot consume
    /// later activity. Unknown, deleted, foreign and frozen sessions are hidden.
    pub fn mark_session_seen(&self, session: &str, event: i64, hub: &Hub) -> Result<Option<bool>> {
        let mut conn = self.conn();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let visible: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s WHERE s.owner_id = ?1 AND s.id = ?2
             AND s.lifecycle<>'deleted' AND NOT EXISTS(SELECT 1 FROM purged_hats h
                WHERE h.owner_id = ?1 AND h.hat_id=s.hat_id))",
            params![self.owner_id(), session],
            |r| r.get(0),
        )?;
        if !visible {
            return Ok(None);
        }
        let valid: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE owner_id = ?1 AND session_id = ?2
             AND event_id = ?3 AND applied=1)",
            params![self.owner_id(), session, event],
            |r| r.get(0),
        )?;
        if !valid {
            return Ok(Some(false));
        }
        let changed = acknowledge_in(&tx, self.owner_id(), session, event)?;
        let review_changed = tx.execute(
            "UPDATE session_reviews SET read_event_id=event_id WHERE owner_id = ?1
             AND session_id = ?2 AND event_id<=?3 AND read_event_id<event_id",
            params![self.owner_id(), session, event],
        )?;
        let receipt = if changed > 0 || review_changed > 0 {
            Some(receipt_in(&tx, self.owner_id(), session, "session_seen", event)?)
        } else {
            None
        };
        tx.commit()?;
        drop(conn);
        if let Some(receipt) = receipt {
            hub.publish(receipt);
        }
        Ok(Some(true))
    }
}

#[cfg(test)]
mod tests {
    use crate::store::Store;
    use hennery_proto::frames::{Indexed, ParkReason, SessionBody};
    use serde_json::json;

    fn unseen_of(store: &Store) -> i64 {
        store
            .conn()
            .query_row("SELECT unseen_event_id FROM sessions WHERE id='s'", [], |r| r.get(0))
            .unwrap()
    }

    /// A subagent's chunk or tool call (under the child's session id) is
    /// not the root's work: the session stays as seen as it was. The
    /// root's chunk marks it unseen as before.
    #[test]
    fn a_childs_chunk_does_not_mark_the_session_unseen() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store
            .ingest("s", 1, &SessionBody::session_started("r", "root"))
            .unwrap();
        let update = |seq: u64, session: &str, update: serde_json::Value| {
            store
                .ingest(
                    "s",
                    seq,
                    &SessionBody::AcpUpdate {
                        indexed: Indexed::default(),
                        payload: json!({"sessionId":session,"update":update}),
                    },
                )
                .unwrap()
        };
        let before = unseen_of(&store);
        update(
            2,
            "sub",
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"child"}}),
        );
        update(
            3,
            "sub",
            json!({"sessionUpdate":"tool_call","toolCallId":"c","title":"Read","status":"pending"}),
        );
        assert_eq!(unseen_of(&store), before, "a child's work is not unseen activity");
        let events = update(
            4,
            "root",
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"root"}}),
        );
        assert_eq!(unseen_of(&store), events[0].event_id);
    }

    /// After a resume the session has a new root; a late chunk under the
    /// former root's id is still the root's, as the transcript reads it.
    #[test]
    fn a_former_roots_chunk_still_marks_the_session_unseen() {
        let store = Store::open_in_memory().unwrap();
        store.create_session("s", "h", "grok", "/tmp", "hat", None).unwrap();
        store
            .ingest("s", 1, &SessionBody::session_started("r1", "old"))
            .unwrap();
        store
            .ingest(
                "s",
                2,
                &SessionBody::SessionParked {
                    reason: ParkReason::Idle,
                },
            )
            .unwrap();
        assert!(matches!(
            store.request_resume("s", "hat").unwrap(),
            crate::store::ResumeRequest::Starting { .. }
        ));
        store
            .ingest("s", 3, &SessionBody::session_started("r2", "new"))
            .unwrap();
        assert_eq!(
            store.find_session("s").unwrap().unwrap().agent_session_id.as_deref(),
            Some("new")
        );
        let before = unseen_of(&store);
        let events = store
            .ingest(
                "s",
                4,
                &SessionBody::AcpUpdate {
                    indexed: Indexed::default(),
                    payload: json!({"sessionId":"old","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}),
                },
            )
            .unwrap();
        assert_ne!(unseen_of(&store), before);
        assert_eq!(unseen_of(&store), events[0].event_id);
    }
}
