//! Edges from tickets to prerequisites include both children and independent work.
//! Only the ownership tree is used for inherited pause and cancellation.
use super::{Ticket, store::decode};
use crate::store::Store;
use anyhow::{Result, ensure};
use rusqlite::{Transaction, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DependencyBlocker {
    pub id: String,
    pub status: String,
    pub title: String,
}

impl Store {
    pub(super) fn check_links(&self, tx: &Transaction<'_>, t: &Ticket) -> Result<()> {
        ensure!(
            t.dependencies.len() <= 128 && t.dependencies.iter().all(|id| !id.is_empty() && id.len() <= 128),
            "invalid_ticket_dependencies"
        );
        let ids = serde_json::to_string(&t.dependencies)?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM work_tickets WHERE owner_id=?1 AND hat_id=?2
                AND id IN(SELECT value FROM json_each(?3))",
            params![self.owner_id(), t.hat_id, ids],
            |r| r.get(0),
        )?;
        ensure!(count == t.dependencies.len() as i64, "invalid_ticket_dependencies");
        // Test the proposed graph before any update. Reparenting replaces the old
        // parent edge; replacing independent prerequisites retains child edges.
        let cycle:bool=tx.query_row(
            "WITH RECURSIVE edges(src,dst) AS (
                SELECT ticket_id,dependency_id FROM work_ticket_dependencies WHERE owner_id=?1 AND hat_id=?2 AND ticket_id<>?3
                UNION ALL SELECT parent_id,id FROM work_tickets WHERE owner_id=?1 AND hat_id=?2 AND id<>?3 AND parent_id IS NOT NULL
                UNION ALL SELECT ?3,value FROM json_each(?4)
                UNION ALL SELECT ?5,?3 WHERE ?5 IS NOT NULL
             ), reach(id) AS (
                SELECT dst FROM edges WHERE src=?3
                UNION SELECT edges.dst FROM edges JOIN reach ON edges.src=reach.id
             ) SELECT EXISTS(SELECT 1 FROM reach WHERE id=?3)",
            params![self.owner_id(),t.hat_id,t.id,ids,t.parent_id],|r|r.get(0)
        )?;
        ensure!(!cycle, "ticket_dependency_cycle");
        Ok(())
    }

    pub(super) fn record_links(&self, tx: &Transaction<'_>, t: &Ticket) -> Result<()> {
        tx.execute(
            "DELETE FROM work_ticket_dependencies WHERE owner_id=?1 AND hat_id=?2 AND ticket_id=?3",
            params![self.owner_id(), t.hat_id, t.id],
        )?;
        let mut stmt = tx.prepare_cached(
            "INSERT INTO work_ticket_dependencies(owner_id,hat_id,ticket_id,dependency_id) VALUES(?1,?2,?3,?4)",
        )?;
        for id in &t.dependencies {
            stmt.execute(params![self.owner_id(), t.hat_id, t.id, id])?;
        }
        Ok(())
    }

    /// All owners whose completion verdict depended on a changed ticket.
    pub(super) fn completion_dependents(&self, tx: &Transaction<'_>, t: &Ticket) -> Result<Vec<Ticket>> {
        let mut stmt = tx.prepare(
            "WITH RECURSIVE dependents(id) AS (
                SELECT ticket_id FROM work_prerequisites WHERE dependency_id=?1 AND owner_id=?2 AND hat_id=?3
                UNION SELECT p.ticket_id FROM work_prerequisites p JOIN dependents d ON d.id=p.dependency_id
                        WHERE p.owner_id=?2 AND p.hat_id=?3
             ) SELECT t.body,t.reviewed_version FROM work_tickets t JOIN dependents d ON d.id=t.id
                       WHERE t.owner_id=?2 AND t.hat_id=?3",
        )?;
        Ok(stmt
            .query_map(params![t.id, self.owner_id(), t.hat_id], decode)?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub(super) fn blocking_dependencies(&self, tx: &Transaction<'_>, t: &Ticket) -> Result<Vec<DependencyBlocker>> {
        let mut stmt = tx.prepare(
            "SELECT id,status,json_extract(body,'$.title') FROM work_tickets WHERE owner_id=?1 AND hat_id=?2
                AND id IN(SELECT value FROM json_each(?3)) AND status<>'done' ORDER BY id",
        )?;
        Ok(stmt
            .query_map(
                params![self.owner_id(), t.hat_id, serde_json::to_string(&t.dependencies)?],
                |r| {
                    Ok(DependencyBlocker {
                        id: r.get(0)?,
                        status: r.get(1)?,
                        title: r.get(2)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
