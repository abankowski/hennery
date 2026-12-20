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
        "adapter_exited" | "host_restarted" | "start_failed" | "start_not_delivered" | "turn_ended_synthesized" => "hennery.session.unavailable",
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
    if let Some(outcome) = event.body.get("outcome").and_then(Value::as_str)
        .filter(|v| matches!(*v,"completed"|"interrupted"|"failed"|"cancelled")) {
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
    if name == "hennery.session.unavailable" { data["reason"] = json!(event.kind); }
    Some((name, data))
}

/// Must run in the transaction accepting the source fact. Duplicate facts keep their ID.
pub(crate) fn record_in(tx: &Transaction<'_>, owner: &str, event: &EventDto) -> Result<()> {
    let Some((name, data)) = projection(event) else { return Ok(()); };
    tx.execute("INSERT INTO external_event_facts(owner_id,session_id,source_event_id,name,event_id,timestamp,data)
        VALUES (?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(owner_id,session_id,source_event_id,name) DO NOTHING",
        params![owner,event.session_id,event.event_id,name,uuid::Uuid::now_v7().to_string(),event.ts,data.to_string()])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fact(kind: &str) -> EventDto { EventDto { event_id:7,session_id:"s".into(),host_seq:None,kind:kind.into(),body:json!({"question":"secret","reason":"secret","outcome":"completed","turn_id":"t"}),ts:"now".into() } }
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
        store.create_session("s","host","fake","/project","hat",None).unwrap();
        let mut conn = store.conn();
        { let tx=conn.transaction().unwrap(); record_in(&tx,store.owner_id(),&fact("turn_ended")).unwrap(); }
        assert_eq!(conn.query_row("SELECT count(*) FROM external_event_facts",[],|r|r.get::<_,i64>(0)).unwrap(),0);
        let tx=conn.transaction().unwrap();
        record_in(&tx,store.owner_id(),&fact("turn_ended")).unwrap();
        record_in(&tx,store.owner_id(),&fact("turn_ended")).unwrap();
        tx.commit().unwrap();
        assert_eq!(conn.query_row("SELECT count(*) FROM external_event_facts",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
}
