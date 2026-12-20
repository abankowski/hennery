use super::*;

// A revision can arrive between a session's last read and its wait report.
// Keep it pending until the current attempt yields, even across a restart.
fn drain_wakes(tx: &Transaction<'_>, store: &crate::store::Store, r: &Saved) -> Result<()> {
    let events = {
        let mut q = tx.prepare(
            "SELECT coalesce((SELECT l.ticket_id FROM native_work_links l WHERE l.owner_id=o.owner_id AND l.hat_id=o.hat_id AND l.url=o.url AND l.owns_object=1),o.ticket_id),o.url,o.digest,o.detail FROM native_work_observations o
             WHERE owner_id=?1 AND hat_id=?2 AND rule=?3 AND pending=1 AND ticket_id IS NOT NULL",
        )?;
        q.query_map(params![store.owner_id(), r.hat, r.id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (id, url, revision, detail) in events {
        let ticket = store.get_ticket_in(tx, &r.hat, &id)?;
        let steward: Option<String> = tx.query_row(
            "SELECT steward FROM native_work_external_stewards WHERE owner_id=?1 AND hat_id=?2 AND ticket_id=?3 ORDER BY steward LIMIT 1",
            params![store.owner_id(),r.hat,id],|row| row.get(0)).optional()?;
        let awaiting_handoff:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM native_work_links l JOIN native_work_source_holds h ON h.owner_id=l.owner_id AND h.hat_id=l.hat_id AND h.url=l.url
            WHERE l.owner_id=?1 AND l.hat_id=?2 AND l.ticket_id=?3 AND NOT EXISTS(SELECT 1 FROM native_work_live_stewards s WHERE s.owner_id=l.owner_id AND s.hat_id=l.hat_id AND s.url=l.url))",
            params![store.owner_id(),r.hat,id],|row|row.get(0))?;
        let matches_wait:bool=tx.query_row("SELECT coalesce((SELECT wait_source IS NULL OR wait_source=?3 FROM work_attempts WHERE owner_id=?1 AND ticket_id=?2 ORDER BY generation DESC LIMIT 1),1)",
            params![store.owner_id(),id,url],|r|r.get(0))?;
        let transition = match (ticket.status.as_str(), steward) {
            ("queued" | "waiting", _) if awaiting_handoff => Some(("blocked", handoff::QUESTION.into())),
            ("working", _) => continue,
            ("queued", Some(steward)) => Some(("waiting", observe_only(&steward))),
            ("waiting", None) if matches_wait => Some(("queued", format!("Source changed. {detail}"))),
            _ => None,
        };
        if let Some((status, reason)) = transition {
            let key = format!(
                "observe-{}",
                digest(&json!([id, url, revision, ticket.version, status]).to_string())
            );
            if let Err(e) = patch(tx, store, &ticket, key, status, &reason) {
                if matches!(
                    e.to_string().as_str(),
                    "ticket_active_attempt" | "ticket_effect_uncertain" | "ticket_requires_answer"
                ) {
                    continue;
                }
                return Err(e);
            }
        }
        tx.execute(
            "UPDATE native_work_observations SET pending=0 WHERE owner_id=?1 AND hat_id=?2 AND rule=?3 AND url=?4",
            params![store.owner_id(), r.hat, r.id, url],
        )?;
    }
    Ok(())
}

pub(super) fn record_observation(
    tx: &Transaction<'_>,
    store: &crate::store::Store,
    r: &Saved,
    item: &Item,
    url: &str,
    ticket: &Ticket,
    pending: bool,
) -> Result<()> {
    if let Some(steward) = &item.external_owner {
        handoff::hold(tx, store, &r.hat, url, steward)?;
    }
    let previous:Option<(String,Option<String>,String)>=tx.query_row("SELECT digest,steward,detail FROM native_work_observations WHERE owner_id=?1 AND hat_id=?2 AND rule=?3 AND url=?4",
        params![store.owner_id(),r.hat,r.id,url],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
    if !previous.is_some_and(|(rev, own, detail)| {
        rev == item.revision && own == item.external_owner && detail == item.observation
    }) {
        let mut stmt =
            tx.prepare("SELECT ticket_id FROM native_work_links WHERE owner_id=?1 AND hat_id=?2 AND url=?3")?;
        let ids = stmt
            .query_map(params![store.owner_id(), r.hat, url], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            store.ticket_fact_in(tx,&r.hat,&id,"source-observer","Source observed",
                &json!({"source":url,"revision":item.revision,"observation":item.observation,"steward":item.external_owner}))?;
        }
    }
    tx.execute("INSERT INTO native_work_observations(owner_id,hat_id,rule,url,digest,ticket_id,detail,steward,pending,observed_at)
        VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,unixepoch()) ON CONFLICT(owner_id,hat_id,rule,url) DO UPDATE SET
        digest=excluded.digest,ticket_id=excluded.ticket_id,detail=excluded.detail,steward=excluded.steward,observed_at=excluded.observed_at,pending=max(pending,excluded.pending) WHERE owner_id=?1 AND hat_id=?2",
        params![store.owner_id(),r.hat,r.id,url,item.revision,ticket.id,item.observation,item.external_owner,pending])?;
    tx.execute(
        "DELETE FROM native_work_intake_observations WHERE owner_id=?1 AND hat_id=?2 AND url=?3",
        params![store.owner_id(), r.hat, url],
    )?;
    Ok(())
}

#[cfg(test)]
pub(super) fn apply(store: &crate::store::Store, r: &Saved, items: &[Item], gap: Option<&str>) -> Result<()> {
    apply_coverage(store, r, items, gap, Coverage::new())
}

pub(super) fn apply_coverage(
    store: &crate::store::Store,
    r: &Saved,
    items: &[Item],
    gap: Option<&str>,
    mut repositories: Coverage,
) -> Result<()> {
    let mut conn = store.conn();
    let tx = conn.transaction()?;
    let owner = store.owner_id();
    let current = tx
        .query_row(
            &format!("{SELECT} AND hat_id=?2 AND id=?3"),
            params![owner, r.hat, r.id],
            saved,
        )
        .optional()?;
    if !current.is_some_and(|c| c.version == r.version && c.scan_epoch == r.scan_epoch) {
        return Ok(());
    }
    observer_access(&tx, owner, &r.hat, r.rule.observer_host_id.as_deref())?;
    let mut invalid = 0usize;
    for item in items {
        if item.validate().is_err() {
            invalid += 1;
            continue;
        }
        let url = normalized(&item.url)?;
        let prior: Option<(String, String, Option<String>, String)> = tx
            .query_row(
                "SELECT ticket_id,digest,steward,detail FROM native_work_observations
             WHERE owner_id=?1 AND hat_id=?2 AND rule=?3 AND url=?4 AND ticket_id IS NOT NULL",
                params![owner, r.hat, r.id, url],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        if prior.as_ref().is_some_and(|(_, rev, steward, detail)| {
            rev == &item.revision && steward == &item.external_owner && detail == &item.observation
        }) {
            tx.execute("UPDATE native_work_observations SET observed_at=unixepoch() WHERE owner_id = ?1 AND hat_id=?2 AND rule=?3 AND url=?4",params![owner,r.hat,r.id,url])?;
            continue;
        }
        let ticket = if let Some((id, _, _, _)) = &prior {
            store.get_ticket_in(&tx, &r.hat, id)?
        } else {
            if !r.rule.enabled {
                continue;
            }
            if let Some(id) = object_ticket(&tx, store, &r.hat, &url)? {
                let t = store.get_ticket_in(&tx, &r.hat, &id)?;
                if t.project != r.rule.project {
                    continue;
                }
                t
            } else {
                if !(r.rule.author.is_empty() || item.author.eq_ignore_ascii_case(&r.rule.author))
                    || (!r.rule.include_existing && item.created_at < r.starts)
                {
                    continue;
                }
                // The operator deleted this object's ticket: do not recreate it.
                if tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM work_deleted_sources WHERE owner_id=?1 AND hat_id=?2 AND url=?3)",
                    params![owner, r.hat, url],
                    |row| row.get::<_, bool>(0),
                )? {
                    continue;
                }
                let key = format!("source-{}", digest(&json!([r.id, r.version, url]).to_string()));
                store.create_ticket_in(&tx, &r.hat, "source-observer", &new_ticket(&r.rule, item, &key)?)?
            }
        };
        link_ticket(&tx, store, &r.hat, &ticket.id, &url)?;
        record_observation(
            &tx,
            store,
            r,
            item,
            &url,
            &ticket,
            prior.is_some() || item.external_owner.is_some(),
        )?;
    }
    drain_wakes(&tx, store, r)?;
    let now = unix_now();
    let issue = if invalid == 0 {
        gap.map(str::to_owned)
    } else {
        repositories.clear();
        Some(
            format!(
                "{} {} invalid source record(s) were skipped. Repair those records and recheck the interval.",
                gap.unwrap_or_default(),
                invalid
            )
            .trim()
            .to_owned(),
        )
    };
    tx.execute("UPDATE native_work_rules SET repository_coverage=?6,last_attempted_at=?4,coverage_through=CASE WHEN ?5 IS NULL THEN ?4 ELSE coverage_through END,scan_epoch=scan_epoch+1,last_checked_at=?4,next_check=?4+120,issue=?5 WHERE owner_id=?1 AND hat_id=?2 AND id=?3",params![owner,r.hat,r.id,now,issue,serde_json::to_string(&repositories)?])?;
    tx.commit()?;
    Ok(())
}
