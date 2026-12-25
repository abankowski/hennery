//! What each host last said of its agents (redesign 2026-12 §9.1): the
//! `agents` frame, kept so the host list shows an offline host's agents and
//! their switches. A schema component of its own (`COMPONENT`,
//! `hennery_kernel::db::migrate_component`): a binary from before it opens
//! the database as ever and leaves the table be.

use crate::store::Store;
use anyhow::Result;
use hennery_proto::frames::AgentReport;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

/// The schema component (`schema_versions.component`).
pub const COMPONENT: &str = "host_agents";

/// Its migrations: one row per host, the report as JSON.
pub const MIGRATIONS: &[&str] = &["
    CREATE TABLE host_agents (
        owner_id TEXT NOT NULL,
        host_id TEXT NOT NULL,
        fixed INTEGER NOT NULL,
        report TEXT NOT NULL,
        reported_at INTEGER NOT NULL,
        PRIMARY KEY (owner_id, host_id));
    "];

/// The most agents a report may name, and the longest note kept.
const MAX_AGENTS: usize = 32;
const MAX_NOTE: usize = 512;

/// A host's last report.
#[derive(Debug, Clone, PartialEq)]
pub struct HostAgents {
    pub fixed: bool,
    pub agents: Vec<AgentReport>,
    /// Unix seconds.
    pub reported_at: i64,
}

/// What of a report is kept: a bounded number of agents with plain names,
/// notes cut to `MAX_NOTE`.
fn kept(agents: &[AgentReport]) -> Vec<AgentReport> {
    agents
        .iter()
        .filter(|a| hennery_kernel::hosts::is_displayable_text(&a.agent, 64) && !a.agent.is_empty())
        .take(MAX_AGENTS)
        .map(|a| {
            let mut a = a.clone();
            a.note = a
                .note
                .filter(|note| hennery_kernel::hosts::is_displayable_text(note, MAX_NOTE));
            a.version = a
                .version
                .filter(|version| hennery_kernel::hosts::is_displayable_text(version, 64));
            a
        })
        .collect()
}

impl Store {
    /// The component's migrations, at `open`.
    pub(crate) fn migrate_host_agents(conn: &mut Connection) -> Result<()> {
        hennery_kernel::db::migrate_component(conn, COMPONENT, MIGRATIONS)
    }

    /// Keep `host_id`'s latest report.
    pub fn record_host_agents(&self, host_id: &str, fixed: bool, agents: &[AgentReport], now: i64) -> Result<()> {
        let report = serde_json::to_string(&kept(agents))?;
        self.conn().execute(
            "INSERT INTO host_agents (owner_id, host_id, fixed, report, reported_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(owner_id, host_id) DO UPDATE SET fixed = excluded.fixed, report = excluded.report,
             reported_at = excluded.reported_at",
            params![self.owner_id(), host_id, fixed, report, now],
        )?;
        Ok(())
    }

    /// `host_id`'s latest report, if it sent one.
    pub fn host_agents(&self, host_id: &str) -> Result<Option<HostAgents>> {
        let row = self
            .conn()
            .query_row(
                "SELECT fixed, report, reported_at FROM host_agents WHERE owner_id = ?1 AND host_id = ?2",
                params![self.owner_id(), host_id],
                |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)),
            )
            .optional()?;
        Ok(row.and_then(|(fixed, report, reported_at)| {
            serde_json::from_str(&report).ok().map(|agents| HostAgents {
                fixed,
                agents,
                reported_at,
            })
        }))
    }

    /// Every host's latest report, by host id.
    pub fn all_host_agents(&self) -> Result<BTreeMap<String, HostAgents>> {
        let conn = self.conn();
        let mut stmt =
            conn.prepare("SELECT host_id, fixed, report, reported_at FROM host_agents WHERE owner_id = ?1")?;
        let rows = stmt.query_map([self.owner_id()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, bool>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut out = BTreeMap::new();
        for row in rows {
            let (host_id, fixed, report, reported_at) = row?;
            if let Ok(agents) = serde_json::from_str(&report) {
                out.insert(
                    host_id,
                    HostAgents {
                        fixed,
                        agents,
                        reported_at,
                    },
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hennery_proto::delegation_host::RuntimeProfile;
    use hennery_proto::frames::{AgentAuth, AgentState, McpIsolation};

    fn report(agent: &str, state: AgentState) -> AgentReport {
        AgentReport {
            agent: agent.into(),
            enabled: state != AgentState::Off,
            state,
            launchable: state == AgentState::Ready,
            progress: None,
            version: Some("1.0.116".into()),
            download_size: None,
            auth: AgentAuth::Unknown,
            own_cli: false,
            mcp_isolation: McpIsolation::None,
            runtime_profile: RuntimeProfile::Generic,
            note: None,
        }
    }

    #[test]
    fn a_hosts_report_is_kept_and_replaced_beside_the_stores_own_version() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.host_agents("h1").unwrap(), None);
        store
            .record_host_agents("h1", false, &[report("claude", AgentState::Ready)], 10)
            .unwrap();
        let first = store.host_agents("h1").unwrap().unwrap();
        assert_eq!(first.agents[0].agent, "claude");
        assert_eq!(first.reported_at, 10);
        assert!(!first.fixed);
        store
            .record_host_agents(
                "h1",
                true,
                &[report("claude", AgentState::Ready), report("grok", AgentState::Off)],
                20,
            )
            .unwrap();
        let second = store.host_agents("h1").unwrap().unwrap();
        assert_eq!(second.agents.len(), 2);
        assert!(second.fixed);
        assert_eq!(store.all_host_agents().unwrap().len(), 1);
        // A note with a control character, or a name that is not plain, is not kept.
        let mut odd = report("x\u{7}", AgentState::Failed);
        odd.note = Some("bad\u{0}".into());
        let mut fine = report("grok", AgentState::Failed);
        fine.note = Some("could not reach the registry".into());
        store.record_host_agents("h2", false, &[odd, fine], 30).unwrap();
        let kept = store.host_agents("h2").unwrap().unwrap();
        assert_eq!(kept.agents.len(), 1);
        assert_eq!(kept.agents[0].note.as_deref(), Some("could not reach the registry"));
        // The component keeps its own version row; the store's is untouched.
        let conn = store.conn();
        let version: i64 = conn
            .query_row(
                "SELECT version FROM schema_versions WHERE component = ?1",
                [COMPONENT],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version as usize, MIGRATIONS.len());
        let user_version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(user_version as usize, crate::store::MIGRATIONS.len());
    }
}
