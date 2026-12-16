//! Project durable ticket transitions into best-effort device notifications.
use crate::{AppState, notify::encoded_id, store::Store};
use anyhow::Result;
use hennery_kernel::push::{Notice, Urgency};
use rusqlite::params;
use std::time::Duration;

pub(crate) fn transition(tx: &rusqlite::Transaction<'_>, owner: &str, t: &crate::tickets::Ticket) -> Result<()> {
    tx.execute(
        "DELETE FROM work_ticket_notices WHERE owner_id=?1 AND ticket_id=?2",
        params![owner, t.id],
    )?;
    if matches!(t.status.as_str(), "blocked" | "done") {
        tx.execute(
            "INSERT INTO work_ticket_notices(owner_id,ticket_id,version) VALUES(?1,?2,?3)",
            params![owner, t.id, t.version],
        )?;
    }
    Ok(())
}

impl Store {
    fn next_work_notices(&self) -> Result<Vec<Notice>> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rows = {
            let mut query = tx.prepare(
                "SELECT t.id,t.hat_id,t.status,json_extract(t.body,'$.title'),n.version
                 FROM work_ticket_notices n JOIN work_tickets t ON t.id=n.ticket_id AND n.owner_id=t.owner_id
                 WHERE t.owner_id=?1 AND n.projected=0 AND NOT EXISTS
                  (SELECT 1 FROM purged_hats p WHERE p.owner_id=t.owner_id AND p.hat_id=t.hat_id)
                 ORDER BY n.ticket_id LIMIT 64",
            )?;
            query
                .query_map([self.owner_id()], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut notices = Vec::new();
        for (id, hat, status, title, version) in rows {
            let (urgency, summary) = if status == "blocked" {
                (Urgency::High, "Work ticket needs your decision")
            } else {
                (Urgency::Normal, "Work ticket completed")
            };
            notices.push(Notice {
                url: format!("/work?hat={}&ticket={}", encoded_id(&hat), encoded_id(&id)),
                tag: format!("work:{id}:{version}"),
                hat_id: hat,
                urgency,
                title: title.chars().take(128).collect(),
                generic_title: summary.into(),
                body: summary.into(),
                detail: None,
            });
            tx.execute(
                "UPDATE work_ticket_notices SET projected=1 WHERE ticket_id=?1 AND version=?2 AND owner_id=?3",
                params![id, version, self.owner_id()],
            )?;
        }
        tx.commit()?;
        Ok(notices)
    }

    pub(crate) fn work_push_current(&self, notice: &Notice) -> Result<bool> {
        let Some(tag) = notice.tag.strip_prefix("work:") else {
            return Ok(true);
        };
        let Some((id, version)) = tag.rsplit_once(':') else {
            return Ok(false);
        };
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM work_ticket_notices n JOIN work_tickets t ON t.id=n.ticket_id AND n.owner_id=t.owner_id
              WHERE t.owner_id=?1 AND t.hat_id=?2 AND t.id=?3 AND n.version=?4 AND t.status IN ('blocked','done')
              AND NOT EXISTS(SELECT 1 FROM purged_hats p WHERE p.owner_id=t.owner_id AND p.hat_id=t.hat_id))",
            params![self.owner_id(),notice.hat_id,id,version],|r|r.get(0)
        )?)
    }
}

pub(crate) fn start(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            let store = state.store.clone();
            match tokio::task::spawn_blocking(move || store.next_work_notices())
                .await
                .map_err(anyhow::Error::from)
                .and_then(|result| result)
            {
                Ok(notices) => {
                    for notice in notices {
                        state.push.notify(notice)
                    }
                }
                Err(err) => tracing::warn!(%err,"could not project Work notifications"),
            }
            tokio::select! { ()=state.shutdown.cancelled()=>return, ()=tokio::time::sleep(Duration::from_secs(5))=>{} }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ticket_attention_survives_restart_and_a_new_state_revokes_delivery() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("store");
        let s = Store::open(&db).unwrap();
        let hat: String = s
            .conn()
            .query_row("SELECT id FROM hats WHERE owner_id=?1", [s.owner_id()], |r| r.get(0))
            .unwrap();
        let t = s
            .create_ticket(
                &hat,
                "operator",
                &serde_json::from_value(serde_json::json!({"request_key":"create","title":"Review transcript"}))
                    .unwrap(),
            )
            .unwrap();
        let t=s.update_ticket(&hat,&t.id,"controller",&serde_json::from_value(serde_json::json!({"request_key":"block","expected_version":t.version,"status":"blocked","next_action":"Which source?"})).unwrap()).unwrap();
        drop(s);
        let s = Store::open(&db).unwrap();
        let notices = s.next_work_notices().unwrap();
        assert_eq!(notices.len(), 1);
        assert!(s.work_push_current(&notices[0]).unwrap());
        assert_eq!(notices[0].url, format!("/work?hat={hat}&ticket={}", t.id));
        assert!(s.next_work_notices().unwrap().is_empty());
        s.update_ticket(
            &hat,
            &t.id,
            "operator",
            &serde_json::from_value(
                serde_json::json!({"request_key":"pause","expected_version":t.version,"status":"paused"}),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!s.work_push_current(&notices[0]).unwrap());
    }
}
