use super::*;
use crate::store::Store;

pub(super) const QUESTION: &str =
    "A source steward has released ownership. Confirm the handoff on the linked source to resume.";

pub(super) fn hold(tx: &Transaction<'_>, store: &Store, hat: &str, url: &str, steward: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO native_work_source_holds(owner_id,hat_id,url,steward) VALUES(?1,?2,?3,?4)
        ON CONFLICT(owner_id,hat_id,url) DO UPDATE SET steward=excluded.steward WHERE owner_id=?1 AND hat_id=?2",
        params![store.owner_id(), hat, url, steward],
    )?;
    Ok(())
}

pub(super) fn project(tx: &Transaction<'_>, store: &Store, hat: &str, id: &str, source: &mut Value) -> Result<()> {
    let url = source["url"].as_str().context("invalid_url")?;
    let primary = object_ticket(tx, store, hat, url)?;
    let owner = store.owner_id();
    let hold: Option<String> = tx
        .query_row(
            "SELECT steward FROM native_work_source_holds WHERE owner_id=?1 AND hat_id=?2 AND url=?3",
            params![owner, hat, url],
            |r| r.get(0),
        )
        .optional()?;
    let (active, busy, gap):(bool,bool,bool)=tx.query_row("SELECT
        EXISTS(SELECT 1 FROM native_work_live_stewards WHERE owner_id=?1 AND hat_id=?2 AND url=?3),
        EXISTS(SELECT 1 FROM native_work_links l JOIN work_attempts a ON a.owner_id=l.owner_id AND a.ticket_id=l.ticket_id
          WHERE l.owner_id=?1 AND l.hat_id=?2 AND l.url=?3 AND (a.phase IN ('reserved','starting','running','stopping') OR
            (a.effect_pending=1 AND a.generation=(SELECT max(x.generation) FROM work_attempts x WHERE x.owner_id=a.owner_id AND x.ticket_id=a.ticket_id)))),
        EXISTS(SELECT 1 FROM native_work_observations o JOIN native_work_rules r ON r.owner_id=o.owner_id AND r.hat_id=o.hat_id AND r.id=o.rule WHERE o.owner_id=?1 AND o.hat_id=?2 AND o.url=?3 AND (r.issue IS NOT NULL OR r.last_checked_at IS NULL OR r.next_check<=unixepoch()))",
        params![owner,hat,url],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let revisions = {
        let mut stmt=tx.prepare("SELECT o.rule,o.digest,r.version FROM native_work_observations o JOIN native_work_rules r ON r.owner_id=o.owner_id AND r.hat_id=o.hat_id AND r.id=o.rule WHERE o.owner_id=?1 AND o.hat_id=?2 AND o.url=?3 ORDER BY o.rule")?;
        stmt.query_map(params![owner, hat, url], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let required = hold.is_some() || primary.as_deref().is_some_and(|p| p != id);
    let hash = digest(&json!([url, id, primary, hold, active, busy, gap, revisions]).to_string());
    source["observation_uncertain"] = json!(gap);
    source["handoff_required"] = json!(required);
    source["can_take_over"] = json!(required && !active && !busy && !gap);
    source["snapshot"] = json!(hash);
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Handoff {
    pub(super) url: String,
    pub(super) expected_version: i64,
    pub(super) snapshot: String,
    pub(super) request_key: String,
    pub(super) confirmed: bool,
}
pub(super) async fn change(
    State(s): State<AppState>,
    Path((hat, id)): Path<(String, String)>,
    ApiJson(req): ApiJson<Handoff>,
) -> Response {
    response(transfer(&s.store, &hat, &id, &req))
}
pub(super) fn transfer(store: &Store, hat: &str, id: &str, req: &Handoff) -> Result<Value> {
    ensure!(req.confirmed && valid_text(&req.request_key, 128), "invalid_intake");
    let url = normalized(&req.url)?;
    let mut conn = store.conn();
    let tx = conn.transaction()?;
    let owner = store.owner_id();
    let t = store.get_ticket_in(&tx, hat, id)?;
    let fingerprint = digest(&serde_json::to_string(&(id, req))?);
    if let Some((hash,out))=tx.query_row("SELECT digest,response FROM native_work_handoff_receipts WHERE owner_id=?1 AND hat_id=?2 AND request_key=?3",
        params![owner,hat,req.request_key],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()? {
        ensure!(fingerprint==hash,"version_conflict");
        return Ok(serde_json::from_str(&out)?);
    }
    ensure!(
        t.version == req.expected_version && !matches!(t.status.as_str(), "cancelled" | "done"),
        "handoff_conflict"
    );
    let mut src = ticket_links_in(&tx, store, hat, id)?;
    let source = src["sources"]
        .as_array_mut()
        .and_then(|sources| sources.iter().find(|s| s["url"] == url))
        .context("source_conflict")?;
    ensure!(
        source["snapshot"] == req.snapshot && source["can_take_over"] == true,
        "handoff_conflict"
    );
    let old = object_ticket(&tx, store, hat, &url)?;
    tx.execute(
        "UPDATE native_work_links SET owns_object=0 WHERE owner_id=?1 AND hat_id=?2 AND url=?3 AND owns_object=1",
        params![owner, hat, url],
    )?;
    ensure!(
        tx.execute(
            "UPDATE native_work_links SET owns_object=1 WHERE owner_id=?1 AND hat_id=?2 AND url=?3 AND ticket_id=?4",
            params![owner, hat, url, id]
        )? == 1,
        "source_conflict"
    );
    tx.execute(
        "DELETE FROM native_work_source_holds WHERE owner_id=?1 AND hat_id=?2 AND url=?3",
        params![owner, hat, url],
    )?;
    let facts = json!({"source":url,"previous":old,"steward":id});
    if let Some(previous) = &old
        && previous != id
    {
        store.ticket_fact_in(&tx, hat, previous, "operator", "Source ownership transferred", &facts)?;
    }
    let mut t = store.ticket_fact_in(&tx, hat, id, "operator", "Confirmed source handoff", &facts)?;
    let held: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM native_work_external_stewards WHERE owner_id=?1 AND hat_id=?2 AND ticket_id=?3)",
        params![owner, hat, id],
        |row| row.get(0),
    )?;
    if !held && (t.status == "waiting" || (t.status == "blocked" && t.next_action == QUESTION)) {
        let change = UpdateTicket {
            expected_version: t.version,
            request_key: format!("handoff-{}", digest(&req.request_key)),
            status: Some("queued".into()),
            next_action: Some("Resume after confirmed source handoff".into()),
            ..Default::default()
        };
        t = store.update_ticket_in(&tx, hat, id, "operator:handoff", &change)?;
    }
    let value = json!(t);
    tx.execute(
        "INSERT INTO native_work_handoff_receipts(owner_id,hat_id,request_key,digest,response) VALUES(?1,?2,?3,?4,?5)",
        params![owner, hat, req.request_key, fingerprint, value.to_string()],
    )?;
    tx.commit()?;
    Ok(value)
}
