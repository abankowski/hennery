//! Content-minimal durable facts for outbound Events. This module grants no authority.
use anyhow::Result;
use hennery_proto::rest::EventDto;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

fn projection(event: &EventDto) -> Option<(&'static str, Value)> {
    let name = match event.kind.as_str() {
        "turn_ended" => "hennery.turn.ended",
        "pending_opened" => "hennery.input.required",
        "pending_resolved" | "pending_cancelled" => "hennery.input.closed",
        "adapter_exited" | "host_restarted" | "start_failed" | "start_not_delivered" | "turn_ended_synthesized" => {
            "hennery.session.unavailable"
        }
        _ => return None,
    };
    let mut data = json!({"schema_version":1,"session_id":event.session_id,
        "source_event_id":event.event_id,"read_tool":{"name":"session_get","arguments":{"session_id":event.session_id}}});
    // Values come from a fixed vocabulary or opaque identifiers, never free-form reasons.
    for key in ["turn_id", "pending_id"] {
        if let Some(value) = event.body.get(key).and_then(Value::as_str).filter(|v| v.len() <= 256) {
            data[key] = json!(value);
        }
    }
    if let Some(outcome) = event
        .body
        .get("outcome")
        .and_then(Value::as_str)
        .filter(|v| matches!(*v, "completed" | "interrupted" | "failed" | "cancelled"))
    {
        data["outcome"] = json!(outcome);
    }
    if name == "hennery.input.required" {
        // Categories are schema vocabulary; never forward a prompt or arbitrary reason.
        data["category"] = json!(match event.body.get("kind").and_then(Value::as_str) {
            Some("permission") => "permission",
            Some("question") => "question",
            _ => "input",
        });
    }
    if name == "hennery.session.unavailable" {
        data["reason"] = json!(event.kind);
    }
    Some((name, data))
}

/// Must run in the transaction accepting the source fact. Duplicate facts keep their ID.
pub(crate) fn record_in(tx: &Transaction<'_>, owner: &str, event: &EventDto) -> Result<()> {
    let Some((name, data)) = projection(event) else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO external_event_facts(owner_id,session_id,source_event_id,name,event_id,timestamp,data)
        VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(owner_id,session_id,source_event_id,name) DO NOTHING",
        params![
            owner,
            event.session_id,
            event.event_id,
            name,
            uuid::Uuid::now_v7().to_string(),
            event.ts,
            data.to_string()
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fact(kind: &str) -> EventDto {
        EventDto {
            event_id: 7,
            session_id: "s".into(),
            host_seq: None,
            kind: kind.into(),
            body: json!({"question":"secret","reason":"secret","outcome":"completed","turn_id":"t"}),
            ts: "now".into(),
        }
    }
    #[test]
    fn projection_excludes_free_text_and_progress() {
        let (_, data) = projection(&fact("turn_ended")).unwrap();
        assert_eq!(data["outcome"], "completed");
        assert!(!data.to_string().contains("secret"));
        assert!(projection(&fact("text_delta")).is_none());
    }
    #[test]
    fn source_retries_are_idempotent_and_rollback_is_atomic() {
        let store = crate::store::Store::open_in_memory().unwrap();
        store
            .create_session("s", "host", "fake", "/project", "hat", None)
            .unwrap();
        let mut conn = store.conn();
        {
            let tx = conn.transaction().unwrap();
            record_in(&tx, store.owner_id(), &fact("turn_ended")).unwrap();
        }
        assert_eq!(
            conn.query_row("SELECT count(*) FROM external_event_facts", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        let tx = conn.transaction().unwrap();
        record_in(&tx, store.owner_id(), &fact("turn_ended")).unwrap();
        record_in(&tx, store.owner_id(), &fact("turn_ended")).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            conn.query_row("SELECT count(*) FROM external_event_facts", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}

/// Durable fanout. Capacity pressure preserves the scan position for a later retry.
/// Verifying subscriptions are included so verification never creates a fact gap.
pub(crate) fn fanout_in(tx: &Transaction<'_>, owner: &str, now: i64) -> Result<()> {
    tx.execute(
        "UPDATE external_event_subscriptions SET state='expired',destination=NULL,secret=NULL,generation=generation+1
        WHERE owner_id=?1 AND expires_at<=?2 AND state NOT IN ('expired','revoked')",
        params![owner, now],
    )?;
    tx.execute("UPDATE external_event_deliveries SET state='failed',last_error='retention_gap',lease_until=NULL WHERE owner_id=?1 AND (state IN ('pending','leased') OR (state='failed' AND last_error='http_4xx')) AND event_sequence IN (SELECT sequence FROM external_event_facts WHERE julianday(timestamp)<julianday(?2,'unixepoch','-7 days'))",params![owner,now])?;
    tx.execute("UPDATE external_event_subscriptions SET state='gap',last_error='retention_gap' WHERE owner_id=?1 AND state IN ('verifying','active','overflow','suspended') AND EXISTS(SELECT 1 FROM external_event_deliveries d WHERE d.owner_id=?1 AND d.subscription_id=external_event_subscriptions.id AND d.last_error='retention_gap')",params![owner])?;
    tx.execute("UPDATE external_event_subscriptions SET state='gap',last_error='retention_gap' WHERE owner_id=?1 AND state IN ('verifying','active','overflow','suspended') AND EXISTS(SELECT 1 FROM external_event_facts f WHERE f.owner_id=?1 AND f.session_id=external_event_subscriptions.session_id AND f.name=external_event_subscriptions.name AND f.sequence>external_event_subscriptions.scan_watermark AND julianday(f.timestamp)<julianday(?2,'unixepoch','-7 days'))",params![owner,now])?;
    tx.execute("DELETE FROM external_event_facts WHERE owner_id=?1 AND julianday(timestamp)<julianday(?2,'unixepoch','-7 days')",params![owner,now])?;
    tx.execute("UPDATE external_event_deliveries SET state='failed',last_error='subscription_unavailable',lease_until=NULL WHERE owner_id=?1 AND state IN ('pending','leased') AND EXISTS(SELECT 1 FROM external_event_subscriptions s WHERE s.owner_id=?1 AND s.id=external_event_deliveries.subscription_id AND s.state IN ('expired','revoked','gap'))",params![owner])?;
    tx.execute(
        "DELETE FROM external_event_subscriptions WHERE owner_id=?1 AND expires_at<?2-604800",
        params![owner, now],
    )?;
    let mut stmt = tx.prepare(
        "SELECT id,session_id,name,scan_watermark,generation FROM external_event_subscriptions
        WHERE owner_id=?1 AND state IN ('verifying','active','overflow') AND expires_at>?2 ORDER BY id LIMIT 100",
    )?;
    let rows = stmt
        .query_map(params![owner, now], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (id, session, name, watermark, generation) in rows {
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM external_event_deliveries WHERE owner_id=?1 AND state IN ('pending','leased')",
            params![owner],
            |r| r.get(0),
        )?;
        let capacity = (10_000 - count).max(0).min(256);
        if capacity == 0 {
            tx.execute("UPDATE external_event_subscriptions SET state='overflow',last_error='queue_capacity' WHERE owner_id=?1 AND id=?2 AND state='active'",params![owner,id])?;
            continue;
        }
        let mut facts=tx.prepare("SELECT sequence FROM external_event_facts WHERE owner_id=?1 AND session_id=?2 AND name=?3 AND sequence>?4 ORDER BY sequence LIMIT ?5")?;
        let sequences = facts
            .query_map(params![owner, session, name, watermark, capacity], |r| {
                r.get::<_, i64>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for sequence in &sequences {
            tx.execute("INSERT INTO external_event_deliveries(owner_id,subscription_id,event_sequence,generation,next_attempt_at) VALUES (?1,?2,?3,?4,?5) ON CONFLICT DO NOTHING",params![owner,id,sequence,generation,now])?;
        }
        if let Some(last) = sequences.last() {
            tx.execute(
                "UPDATE external_event_subscriptions SET scan_watermark=?3 WHERE owner_id=?1 AND id=?2",
                params![owner, id, last],
            )?;
        }
        tx.execute("UPDATE external_event_subscriptions SET state='active',last_error=NULL WHERE owner_id=?1 AND id=?2 AND state='overflow'",params![owner,id])?;
    }
    Ok(())
}

#[cfg(test)]
mod queue_tests {
    use super::*;
    #[test]
    fn verifying_subscription_keeps_facts_committed_during_challenge() {
        let store = crate::store::Store::open_in_memory().unwrap();
        store
            .create_session("s", "host", "fake", "/project", "hat", None)
            .unwrap();
        let mut conn = store.conn();
        // The narrow queue unit fixture disables FKs solely for its synthetic grant.
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        tx.execute("INSERT INTO external_event_subscriptions(owner_id,id,grant_id,grant_revision,identity_hash,session_id,name,expires_at,state,activation_watermark,scan_watermark)
            VALUES (?1,'sub','grant',1,'hash','s','hennery.turn.ended',100,'verifying',0,0)",params![store.owner_id()]).unwrap();
        let event = EventDto {
            event_id: 1,
            session_id: "s".into(),
            host_seq: None,
            kind: "turn_ended".into(),
            body: json!({"outcome":"completed"}),
            ts: "now".into(),
        };
        record_in(&tx, store.owner_id(), &event).unwrap();
        fanout_in(&tx, store.owner_id(), 1).unwrap();
        fanout_in(&tx, store.owner_id(), 2).unwrap();
        assert_eq!(
            tx.query_row("SELECT count(*) FROM external_event_deliveries", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            tx.query_row("SELECT state FROM external_event_subscriptions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "verifying"
        );
        // A saturated queue keeps its scan watermark and can resume after capacity returns.
        tx.execute("UPDATE external_event_subscriptions SET state='active'", [])
            .unwrap();
        tx.execute("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM n WHERE x<9999) INSERT INTO external_event_facts(owner_id,session_id,source_event_id,name,event_id,timestamp,data) SELECT ?1,'s',100+x,'hennery.turn.ended','bulk-'||x,'1970-01-01T00:00:00Z','{}' FROM n",params![store.owner_id()]).unwrap();
        tx.execute("INSERT INTO external_event_deliveries(owner_id,subscription_id,event_sequence,generation,next_attempt_at) SELECT ?1,'sub',sequence,1,1 FROM external_event_facts WHERE event_id LIKE 'bulk-%'",params![store.owner_id()]).unwrap();
        fanout_in(&tx, store.owner_id(), 2).unwrap();
        assert_eq!(
            tx.query_row("SELECT state FROM external_event_subscriptions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "overflow"
        );
        assert_eq!(
            tx.query_row("SELECT scan_watermark FROM external_event_subscriptions", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        tx.execute("DELETE FROM external_event_deliveries WHERE event_sequence>1", [])
            .unwrap();
        fanout_in(&tx, store.owner_id(), 3).unwrap();
        assert_eq!(
            tx.query_row("SELECT state FROM external_event_subscriptions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "active"
        );
        assert!(
            tx.query_row("SELECT scan_watermark FROM external_event_subscriptions", [], |r| r
                .get::<_, i64>(0))
                .unwrap()
                > 1
        );
        tx.execute("UPDATE external_event_subscriptions SET expires_at=2000000", [])
            .unwrap();
        fanout_in(&tx, store.owner_id(), 1000000).unwrap();
        assert_eq!(
            tx.query_row("SELECT state FROM external_event_subscriptions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "gap"
        );
        assert_eq!(
            tx.query_row(
                "SELECT count(*) FROM external_event_facts WHERE event_id LIKE 'bulk-%'",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
        tx.execute("UPDATE external_event_subscriptions SET expires_at=100", [])
            .unwrap();
        fanout_in(&tx, store.owner_id(), 100).unwrap();
        assert_eq!(
            tx.query_row("SELECT state FROM external_event_subscriptions", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "expired"
        );
        tx.commit().unwrap();
    }
}
