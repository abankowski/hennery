//! The turns stored without a count, recounted from the events the database
//! already holds (turns without a summary, 2026-12-27): `hennery collector
//! recount-usage`. One pass per session over its `session_started` and
//! `acp_update` events, through a cursor, with accumulators for the
//! candidate turns only, so the memory is flat in the number of events. The
//! rules are the live path's: the quota's count from the root's idles
//! first, the root's calls as an approximation only with no summary at all.
use crate::usage::{self, StoredTotals};
use anyhow::{Context, Result, bail};
use hennery_proto::{frames::SessionBody, usage::*};
use rusqlite::{Connection, OpenFlags, params};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

/// Preview by default: nothing is written without `write`.
#[derive(Debug, Clone, Default)]
pub struct RecountOptions {
    pub write: bool,
    /// One session's id; every live ACP v2 session when absent.
    pub session: Option<String>,
}

/// What the caller hears while the pass runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// Events read so far, every `PROGRESS_EVERY`.
    Events(u64),
    /// A session with candidate turns was scanned.
    Session { id: String, candidates: u64 },
}
pub const PROGRESS_EVERY: u64 = 10_000;

/// The idle carried a summary (`usage` or a quota count) that does not
/// count: unknown, as on #531.
pub const UNKNOWN_INVALID_SUMMARY: &str = "idle with an invalid count";
/// The idle's only count is a quota the host does not trust for this
/// session (a Claude session run through the user's own CLI): live, the
/// turn ended without a count, and so it stays.
pub const UNKNOWN_UNTRUSTED_SUMMARY: &str =
    "idle with a quota count the host does not trust (Claude through the user's own CLI)";
/// A steered segment of the turn ended with no count, so the segments do
/// not add up: unknown, as the host leaves such a turn.
pub const UNKNOWN_SEGMENT_UNCOUNTED: &str = "a steered segment without a count";
/// No `acp_update` of the turn is stored.
pub const UNKNOWN_NO_EVENTS: &str = "no events of this turn";
/// Only replayed history (`early`) of the turn is stored.
pub const UNKNOWN_REPLAYED_ONLY: &str = "replayed history only";
/// No applied `session_started` before the turn names the agent's session id.
pub const UNKNOWN_NO_ROOT: &str = "no root id";
/// Events, but no model call and no idle of the root.
pub const UNKNOWN_NO_CALLS: &str = "no model calls stored";
/// Two root idles with nothing between them and different counts: the
/// same turn end twice, or two segments with the boundary missing? Not
/// told, so not counted.
pub const UNKNOWN_AMBIGUOUS_BOUNDARY: &str = "two idles of one segment with different counts";
/// The session's stored totals are not what its turn rows add up to: a
/// turn was lost before, and a recount could stand in for it.
pub const SKIPPED_ROWS_MISMATCH: &str = "the stored totals do not match the turn rows";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionReport {
    pub id: String,
    pub agent: String,
    /// Turns ended without a count.
    pub candidates: u64,
    pub exact: u64,
    pub approximate: u64,
    /// Turns left without a count, by reason.
    pub unknown: BTreeMap<&'static str, u64>,
    /// Subagent calls of the candidate turns seen in the events.
    pub subagent_calls: u64,
    /// Of those, the calls on turns that got a count, which a write fills
    /// into the turn and the totals: none when counted live, and the rest
    /// stay on turns left without a count.
    pub subagent_calls_fillable: u64,
    /// The session's calls were counted live (`reports_calls`): the
    /// subagent totals are not touched, the counts are filled.
    pub subagents_counted_live: bool,
    /// The session was skipped whole, for this reason.
    pub skipped: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Sessions with candidate turns.
    pub sessions_scanned: u64,
    pub events_read: u64,
    pub sessions: Vec<SessionReport>,
    pub written: bool,
}
impl Report {
    pub fn exact(&self) -> u64 {
        self.sessions
            .iter()
            .filter(|s| s.skipped.is_none())
            .map(|s| s.exact)
            .sum()
    }
    pub fn approximate(&self) -> u64 {
        self.sessions
            .iter()
            .filter(|s| s.skipped.is_none())
            .map(|s| s.approximate)
            .sum()
    }
    pub fn unknown(&self) -> u64 {
        self.sessions
            .iter()
            .filter(|s| s.skipped.is_none())
            .map(|s| s.unknown.values().sum::<u64>())
            .sum()
    }
    pub fn skipped(&self) -> u64 {
        self.sessions.iter().filter(|s| s.skipped.is_some()).count() as u64
    }
}

/// One candidate turn's accumulators.
#[derive(Default)]
struct Acc {
    root: SubagentCalls,
    children: SubagentCalls,
    /// The root's idles, one per segment of the turn: an idle that follows
    /// an idle with no other state between is the same boundary sent
    /// again and replaces it.
    idles: Vec<serde_json::Value>,
    /// The last root state seen was an idle: the next idle is a repeat.
    idle_open: bool,
    /// Two idles of one boundary with different counts: not told apart.
    ambiguous_boundary: bool,
    seen: bool,
    replayed: bool,
    root_id: Option<String>,
    no_root: bool,
}

/// What a candidate turn comes to.
enum Verdict {
    Count(Box<TurnUsage>, Option<SubagentCalls>, Precision),
    Unknown(&'static str),
}

/// The database at `path` for the recount: read-only for a preview, read-
/// write for a write. A preview runs no migration and changes no byte of
/// the database or its WAL; with a WAL beside the database (a collector
/// that runs or did not close cleanly) SQLite's `-shm` index is read and
/// may be created or rewritten, as by any reader; without one (a clean
/// close) the database is opened as immutable, and no file appears beside
/// it. Refused at a `user_version` other than this build's: a preview must
/// not migrate, and a write must not run on a layout this code does not
/// know.
pub fn open_database(path: &Path, write: bool) -> Result<Connection> {
    // One regular file under one name, as the collector requires: SQLite
    // resolves a symlink and keeps the WAL beside the real file, so a
    // preview through one would miss the WAL and read a stale database.
    let metadata = std::fs::symlink_metadata(path).with_context(|| format!("open {}", path.display()))?;
    hennery_kernel::coordination::sole_regular_file(&metadata, path)?;
    let mut wal = path.as_os_str().to_os_string();
    wal.push("-wal");
    let conn = if write {
        Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
    } else if Path::new(&wal).exists() {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
    } else {
        // No WAL to read: nothing a writer left is missed, and an
        // immutable open creates neither the WAL nor its index.
        Connection::open_with_flags(
            format!("file:{}?immutable=1", uri_path(path)),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
        )
    }
    .with_context(|| format!("open {}", path.display()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let expected = crate::store::Store::schema_version();
    if version != expected {
        bail!(
            "the database is at version {version}, this binary expects {expected}: start the collector of this version once first, then stop it and run this again"
        );
    }
    if write {
        conn.pragma_update(None, "foreign_keys", "ON")?;
    }
    Ok(conn)
}

/// A file path as the path of a SQLite URI: every byte but the unreserved
/// ones and `/` percent-encoded, so `?`, `#`, `%` and spaces in a
/// directory's name stay part of the path (SQLite decodes `%HH`), and a
/// path that is not UTF-8 is still addressable.
pub(crate) fn uri_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

pub fn recount(conn: &mut Connection, options: &RecountOptions, progress: &mut dyn FnMut(Progress)) -> Result<Report> {
    // The database's owner, found as every store finds it when it opens
    // (`kernel_owner`, without the migration): the sessions are that
    // owner's, as `session_usage` reads them.
    let owner = hennery_kernel::db::stored_owner(conn)?;
    let mut report = Report {
        written: options.write,
        ..Report::default()
    };
    {
        let sessions: Vec<(String, String)> = conn
            .prepare(
                "SELECT id, agent FROM sessions WHERE owner_id = ?1 AND lifecycle <> 'deleted'
                 AND NOT EXISTS(SELECT 1 FROM purged_hats h WHERE h.owner_id = ?1 AND h.hat_id = sessions.hat_id)
                 AND COALESCE(acp_protocol, 1) = 2 AND (?2 IS NULL OR id = ?2) ORDER BY id",
            )?
            .query_map(params![owner, options.session], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, agent) in sessions {
            if let Some(session) =
                recount_session(conn, &owner, &id, &agent, options, &mut report.events_read, progress)?
            {
                report.sessions_scanned += 1;
                progress(Progress::Session {
                    id: id.clone(),
                    candidates: session.candidates,
                });
                report.sessions.push(session);
            }
        }
    }
    Ok(report)
}

fn recount_session(
    conn: &mut Connection,
    owner: &str,
    id: &str,
    agent: &str,
    options: &RecountOptions,
    events_read: &mut u64,
    progress: &mut dyn FnMut(Progress),
) -> Result<Option<SessionReport>> {
    let candidates: Vec<String> = conn
        .prepare(
            "SELECT turn_id FROM turns WHERE owner_id = ?1 AND session_id = ?2 AND state = 'ended' AND usage IS NULL",
        )?
        .query_map(params![owner, id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if candidates.is_empty() {
        return Ok(None);
    }
    // The session's source and trust, as the host stamped its counts
    // (`session_source`): read from the exact counts, never from an
    // approximation, so a second run reads the session as the first did.
    let (source, verified) = usage::session_source(conn, owner, id, agent)?;
    let mut accs: HashMap<String, Acc> = candidates.into_iter().map(|t| (t, Acc::default())).collect();
    // The root is what the applied `session_started` before the turn
    // announced (a resume announces a new one); a stored fact the store did
    // not apply (a retried start, a replay) names none, as it changed
    // nothing when it arrived. The same rule, read as a set for a whole
    // session, is `acp_view::Roots::load` (the subagent text's view).
    let mut current_root: Option<String> = None;
    let mut any_calls = false;
    {
        let mut rows = conn.prepare(
            "SELECT kind, body FROM events WHERE session_id = ?1 AND owner_id = ?2 AND applied = 1
             AND kind IN ('session_started', 'acp_update') ORDER BY event_id",
        )?;
        let mut cursor = rows.query(params![id, owner])?;
        while let Some(row) = cursor.next()? {
            *events_read += 1;
            if events_read.is_multiple_of(PROGRESS_EVERY) {
                progress(Progress::Events(*events_read));
            }
            let kind: String = row.get(0)?;
            let body: String = row.get(1)?;
            if kind == "session_started" {
                if let Ok(SessionBody::SessionStarted { agent_session_id, .. }) =
                    serde_json::from_str::<SessionBody>(&body)
                {
                    current_root = Some(agent_session_id);
                }
                continue;
            }
            // The stamp first, cheaply: most updates are of other turns.
            let Ok(SessionBody::AcpUpdate { indexed, payload }) = serde_json::from_str::<SessionBody>(&body) else {
                continue;
            };
            let Some(acc) = indexed.turn_id.as_deref().and_then(|t| accs.get_mut(t)) else {
                continue;
            };
            acc.seen = true;
            if indexed.early {
                acc.replayed = true;
                continue;
            }
            if acc.root_id.is_none() {
                acc.root_id = current_root.clone();
            }
            let Some(root) = acc.root_id.as_deref() else {
                acc.no_root = true;
                continue;
            };
            let Some(update) = payload.get("update") else {
                continue;
            };
            // An update that names no session is neither the root's nor a
            // child's: skipped, never guessed.
            let Some(session) = payload.get("sessionId").and_then(serde_json::Value::as_str) else {
                continue;
            };
            let child = session != root;
            match update["sessionUpdate"].as_str() {
                Some("token_usage") => {
                    any_calls = true;
                    if let Some(tokens) = subagent_call(&update["usage"]) {
                        if child {
                            acc.children.add(&tokens);
                        } else {
                            acc.root.add(&tokens);
                        }
                    }
                }
                Some("state_update") if !child => {
                    if update["state"] != "idle" {
                        acc.idle_open = false;
                        continue;
                    }
                    // Every root idle is a segment of the turn, as for the
                    // host's driver; one sent twice (no other state between)
                    // is the same boundary and replaces the earlier one.
                    if acc.idle_open {
                        if acc.idles.last().map(idle_counts) != Some(idle_counts(update)) {
                            acc.ambiguous_boundary = true;
                        }
                        continue;
                    }
                    acc.idle_open = true;
                    acc.idles.push(update.clone());
                }
                _ => {}
            }
        }
    }
    let stored = usage::stored_in(conn, owner, id)?;
    let live = stored.totals.reports_calls;
    let mut session = SessionReport {
        id: id.into(),
        agent: agent.into(),
        candidates: accs.len() as u64,
        subagents_counted_live: live,
        ..Default::default()
    };
    let mut recovered: Vec<(String, TurnUsage, Option<SubagentTotals>)> = Vec::new();
    let mut added_tokens = 0u64;
    let mut turns: Vec<(String, Acc)> = accs.into_iter().collect();
    turns.sort_by(|a, b| a.0.cmp(&b.0));
    for (turn, acc) in turns {
        session.subagent_calls += acc.children.calls;
        match verdict(acc, source, verified) {
            Verdict::Unknown(reason) => *session.unknown.entry(reason).or_default() += 1,
            Verdict::Count(mut usage, children, precision) => {
                match precision {
                    Precision::Approximate => session.approximate += 1,
                    _ => session.exact += 1,
                }
                added_tokens = added_tokens.saturating_add(usage.tokens.total_tokens);
                let mut buckets = None;
                if let Some(children) = children.filter(|_| !live) {
                    session.subagent_calls_fillable += children.calls;
                    let how = if precision == Precision::Approximate {
                        SubagentCounted::Apart
                    } else {
                        usage::counted(&usage, &children, false, false)
                    };
                    usage.subagents = Some(SubagentUsage {
                        calls: children.calls,
                        tokens: children.tokens.clone(),
                        counted: how,
                    });
                    buckets = Some(SubagentTotals::of(&children, Some(how)));
                }
                recovered.push((turn, *usage, buckets));
            }
        }
    }
    if recovered.is_empty() {
        return Ok(Some(session));
    }
    // The guard before anything is added: the rows as they are must add up
    // to the stored aggregate, else a count recovered now could stand in
    // for a turn the rows lost, and the rebuild would hide the loss.
    if !usage::rows_match_stored(conn, owner, id, &stored)? {
        session.skipped = Some(SKIPPED_ROWS_MISMATCH.into());
        return Ok(Some(session));
    }
    // After the rows are filled, the rebuild must come to exactly the
    // stored aggregate plus what was recovered, and lose no model row.
    // Foreseen here with the recovered counts in the places the write
    // would give them, so the preview names the session the write would
    // skip; the write checks again on the rows as written.
    let floor = usage::Floor {
        tokens: stored
            .totals
            .tokens
            .as_ref()
            .map_or(0, |t| t.total_tokens)
            .saturating_add(added_tokens),
        reported_turns: stored.totals.reported_turns.saturating_add(recovered.len() as u64),
    };
    let pending: Vec<(&str, &TurnUsage)> = recovered
        .iter()
        .map(|(turn, usage, _)| (turn.as_str(), usage))
        .collect();
    let mut foreseen = usage::stored_in(conn, owner, id)?;
    let rebuilt = usage::rebuild_totals(conn, owner, id, &mut foreseen, floor, &pending)?;
    if !rebuilt.applied {
        session.skipped = Some(rebuilt.reason.unwrap_or(usage::REBUILD_EXCEEDS).into());
        return Ok(Some(session));
    }
    if !options.write {
        return Ok(Some(session));
    }
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut stored: StoredTotals = usage::stored_in(&tx, owner, id)?;
    for (turn, usage, buckets) in &recovered {
        let written = tx.execute(
            "UPDATE turns SET usage = ?4, usage_at = COALESCE(usage_at, created_at)
             WHERE owner_id = ?1 AND session_id = ?2 AND turn_id = ?3 AND state = 'ended' AND usage IS NULL",
            params![owner, id, turn, serde_json::to_string(usage)?],
        )?;
        if written > 0
            && let Some(buckets) = buckets
        {
            usage::add_subagents(&mut stored.totals.subagents, buckets);
        }
    }
    if any_calls {
        stored.totals.reports_calls = true;
    }
    let rebuilt = usage::rebuild_totals(&tx, owner, id, &mut stored, floor, &[])?;
    if !rebuilt.applied {
        tx.rollback()?;
        session.skipped = Some(rebuilt.reason.unwrap_or(usage::REBUILD_EXCEEDS).into());
        return Ok(Some(session));
    }
    usage::write_stored(&tx, owner, id, &stored)?;
    tx.commit().context("commit the session's recount")?;
    Ok(Some(session))
}

/// The counts an idle carries: its standard `usage`, the quota's
/// `token_count` and its `model_usage`. Two idles of one boundary are the
/// same when these are; the rest (`background`, `stopReason`) may differ
/// between the one sent and the one sent again.
fn idle_counts(update: &serde_json::Value) -> [Option<&serde_json::Value>; 3] {
    [
        update.get("usage"),
        update.pointer("/_meta/quota/token_count"),
        update.pointer("/_meta/quota/model_usage"),
    ]
}

fn verdict(acc: Acc, source: &str, verified: bool) -> Verdict {
    if !acc.seen {
        return Verdict::Unknown(UNKNOWN_NO_EVENTS);
    }
    if acc.no_root {
        return Verdict::Unknown(UNKNOWN_NO_ROOT);
    }
    let children = (acc.children.calls > 0).then_some(acc.children);
    if acc.ambiguous_boundary {
        return Verdict::Unknown(UNKNOWN_AMBIGUOUS_BOUNDARY);
    }
    // The segments' idles, summed as the host's driver sums them: one
    // without a count makes the sum incomplete, so a later count is never
    // the turn's.
    let mut summary = false;
    let mut uncounted_segment = false;
    let mut untrusted_summary = false;
    let mut sum = TurnSum::default();
    for idle in &acc.idles {
        if idle_has_summary(idle) {
            summary = true;
            if !verified && idle.get("usage").is_none_or(serde_json::Value::is_null) {
                untrusted_summary = true;
            }
        } else {
            uncounted_segment = true;
        }
        sum.add(idle, source, verified);
    }
    if summary {
        return match sum.usage.filter(|u| !sum.incomplete && u.valid()) {
            Some(usage) => Verdict::Count(Box::new(usage), children, Precision::Exact),
            None if uncounted_segment => Verdict::Unknown(UNKNOWN_SEGMENT_UNCOUNTED),
            None if untrusted_summary => Verdict::Unknown(UNKNOWN_UNTRUSTED_SUMMARY),
            None => Verdict::Unknown(UNKNOWN_INVALID_SUMMARY),
        };
    }
    if acc.root.calls > 0 {
        let usage = usage::approximate_turn(source, &acc.root, None);
        return Verdict::Count(Box::new(usage), children, Precision::Approximate);
    }
    // No live update named a root: only replays were stored.
    if acc.root_id.is_none() && acc.replayed {
        return Verdict::Unknown(UNKNOWN_REPLAYED_ONLY);
    }
    Verdict::Unknown(UNKNOWN_NO_CALLS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_uri_path_keeps_the_separators_and_encodes_the_rest() {
        assert_eq!(uri_path(Path::new("/a-b.c_d~/e")), "/a-b.c_d~/e");
        assert_eq!(
            uri_path(Path::new("/x/a?b#c%25d e/h.db")),
            "/x/a%3Fb%23c%2525d%20e/h.db"
        );
        assert_eq!(uri_path(Path::new("rel/ż.db")), "rel/%C5%BC.db");
    }
}
