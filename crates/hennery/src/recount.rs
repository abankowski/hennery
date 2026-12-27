//! `hennery collector recount-usage`: the turns stored without a token
//! count, read from the events the database holds (turns without a
//! summary, 2026-12-27). A preview unless `--write`. Refused while a
//! collector serves the data directory, and for a database a collector of
//! this version has not opened yet; the preview opens the database
//! read-only: no byte of it or its WAL changes, and with no WAL beside it
//! (a clean close) no file appears either.
use anyhow::{Result, bail};
use clap::Args;
use hennery_sessions::usage_recount::{self, Progress, RecountOptions, Report};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Args, Debug)]
pub struct RecountArgs {
    /// The collector's data directory (or `hennery up`'s), as for `admin`.
    #[arg(long, env = "HENNERY_DATA_DIR")]
    data_dir: Option<PathBuf>,
    /// Write the counts. Without it, print what would be written.
    #[arg(long)]
    write: bool,
    /// One session's id; every live ACP v2 session without it.
    #[arg(long)]
    session: Option<String>,
}

pub fn run(args: RecountArgs, out: &mut dyn Write, err: &mut dyn Write) -> Result<()> {
    let data_dir = crate::data_dir::collector_or_installed(args.data_dir)?;
    let report = recount_in(
        &collector_dir(&data_dir),
        &RecountOptions {
            write: args.write,
            session: args.session,
        },
        err,
    )?;
    print(&report, out)
}

/// `dir`, or `dir/collector` when `dir` holds no database and that
/// directory exists: `dir` is then `hennery up`'s data directory, whose
/// collector keeps its database and socket there (as `admin` resolves it).
fn collector_dir(dir: &Path) -> PathBuf {
    let ups = dir.join("collector");
    if !dir.join("hennery.db").exists() && ups.is_dir() {
        ups
    } else {
        dir.to_path_buf()
    }
}

/// The recount on `dir/hennery.db`, with the refusals.
pub fn recount_in(dir: &Path, options: &RecountOptions, err: &mut dyn Write) -> Result<Report> {
    refuse_running_collector(dir)?;
    let path = dir.join("hennery.db");
    if !path.is_file() {
        bail!(
            "{} is not there: is this the collector's data directory?",
            path.display()
        );
    }
    let mut conn = usage_recount::open_database(&path, options.write)?;
    let mut progress = |p: Progress| match p {
        Progress::Events(n) => {
            let _ = writeln!(err, "read {n} events…");
        }
        Progress::Session { id, candidates } => {
            let _ = writeln!(err, "session {id}: {candidates} turns without a count");
        }
    };
    usage_recount::recount(&mut conn, options, &mut progress)
}

/// A collector that serves the directory answers on its admin socket: the
/// recount would race its writes. Checked by connecting, as the collector
/// itself checks at start; nothing is bound and nothing is removed, so a
/// socket a crashed collector left behind is no refusal.
fn refuse_running_collector(dir: &Path) -> Result<()> {
    let socket = dir.join(hennery_kernel::admin::ADMIN_SOCKET);
    match std::os::unix::net::UnixStream::connect(&socket) {
        Ok(_) => bail!(
            "{} answers: a collector serves this data directory; stop it first",
            socket.display()
        ),
        Err(_) => Ok(()),
    }
}

fn print(report: &Report, out: &mut dyn Write) -> Result<()> {
    for session in &report.sessions {
        write!(
            out,
            "{} ({}): {} turns without a count; {} exact, {} approximate",
            session.id, session.agent, session.candidates, session.exact, session.approximate
        )?;
        for (reason, n) in &session.unknown {
            write!(out, ", {n} left ({reason})")?;
        }
        if session.subagent_calls > 0 {
            let found = session.subagent_calls;
            let plural = if found == 1 { "" } else { "s" };
            if session.subagents_counted_live {
                write!(out, "; {found} subagent call{plural} found, counted live already")?;
            } else {
                let fillable = session.subagent_calls_fillable;
                let left = found.saturating_sub(fillable);
                let verb = if report.written && session.skipped.is_none() {
                    "filled"
                } else {
                    "to fill"
                };
                write!(
                    out,
                    "; {found} subagent call{plural} found: {fillable} {verb}, {left} on a turn left without a count"
                )?;
            }
        }
        if let Some(reason) = &session.skipped {
            write!(out, "; SKIPPED: {reason}")?;
        }
        writeln!(out)?;
    }
    writeln!(
        out,
        "{} sessions with turns without a count, {} events read: {} recovered exact, {} approximate, {} left without a count, {} sessions skipped.",
        report.sessions_scanned,
        report.events_read,
        report.exact(),
        report.approximate(),
        report.unknown(),
        report.skipped()
    )?;
    writeln!(
        out,
        "{}",
        if report.written {
            "Written."
        } else {
            "Preview: nothing written. Run again with --write to write."
        }
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hennery_proto::frames::{Indexed, SessionBody, TurnOutcome};
    use hennery_proto::usage::Precision;
    use hennery_sessions::store::Store;
    use rusqlite::{Connection, params};
    use serde_json::json;
    use std::os::unix::net::UnixListener;

    /// A Codex session with one turn stored without a count, its quota idle
    /// in the events; the store and a second connection stay open so the
    /// WAL is not checkpointed away.
    fn fixture(dir: &Path) -> (Store, Connection) {
        let db = dir.join("hennery.db");
        let store = Store::open(&db).unwrap();
        let raw = Connection::open(&db).unwrap();
        store.create_session("s", "host", "codex", "/tmp", "hat", None).unwrap();
        let mut started = SessionBody::session_started("start", "root");
        if let SessionBody::SessionStarted { indexed, .. } = &mut started {
            indexed.acp_protocol = Some(2);
        }
        store.ingest("s", 1, &started).unwrap();
        assert!(
            store
                .open_turn("s", "t1", &[json!({"type":"text","text":"test"})])
                .unwrap()
        );
        store
            .ingest(
                "s",
                2,
                &SessionBody::TurnStarted {
                    request_id: "t1".into(),
                    turn_id: "t1".into(),
                },
            )
            .unwrap();
        let count = json!({"totalTokens":43093,"inputTokens":316,"cachedInputTokens":42752,"cacheWriteInputTokens":0,"outputTokens":25});
        let idle = SessionBody::AcpUpdate {
            indexed: Indexed {
                turn_id: Some("t1".into()),
                ..Default::default()
            },
            payload: json!({"sessionId":"root","update":{"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
                "_meta":{"quota":{"token_count":count,"model_usage":[{"model":"gpt-5.2-codex","token_count":count}]}}}}),
        };
        raw.execute(
            "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id) VALUES ('s', 3, 'acp_update', ?1, '2026-12-20T10:00:00Z', ?2)",
            params![serde_json::to_string(&idle).unwrap(), store.owner_id()],
        )
        .unwrap();
        store
            .ingest(
                "s",
                4,
                &SessionBody::TurnEnded {
                    turn_id: "t1".into(),
                    outcome: TurnOutcome::Completed,
                    stop_reason: None,
                    error: None,
                    usage: None,
                },
            )
            .unwrap();
        (store, raw)
    }
    fn bytes(path: &Path) -> Option<Vec<u8>> {
        std::fs::read(path).ok()
    }
    /// The database and its WAL, which together are its content. The
    /// `-shm` file is the WAL's index, which every reader rewrites (its read
    /// marks) and SQLite rebuilds from the WAL at will: no content of its own.
    fn snapshot(dir: &Path) -> [(String, Option<Vec<u8>>); 2] {
        ["hennery.db", "hennery.db-wal"].map(|name| (name.to_string(), bytes(&dir.join(name))))
    }
    fn assert_same(before: &[(String, Option<Vec<u8>>); 2], after: &[(String, Option<Vec<u8>>); 2]) {
        for ((name, b), (_, a)) in before.iter().zip(after) {
            assert!(
                a == b,
                "{name} changed: {} bytes before, {} after",
                b.as_ref().map_or(0, Vec::len),
                a.as_ref().map_or(0, Vec::len)
            );
        }
    }
    fn preview() -> RecountOptions {
        RecountOptions {
            write: false,
            session: None,
        }
    }

    /// The preview changes no byte of the database or its WAL, runs no
    /// migration and leaves no socket; it still says what a write would do.
    /// (The `-shm` index beside a WAL is a reader's: SQLite rewrites it.)
    #[test]
    fn preview_changes_no_byte_of_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _raw) = fixture(dir.path());
        drop(store);
        let wal = std::fs::metadata(dir.path().join("hennery.db-wal")).unwrap().len();
        assert!(wal > 0, "the WAL holds the fixture's writes");
        let before = snapshot(dir.path());
        let mut err = Vec::new();
        let report = recount_in(dir.path(), &preview(), &mut err).unwrap();
        assert_eq!((report.sessions_scanned, report.exact(), report.written), (1, 1, false));
        assert_same(&before, &snapshot(dir.path()));
        assert!(!dir.path().join(hennery_kernel::admin::ADMIN_SOCKET).exists());
        let mut out = Vec::new();
        print(&report, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("s (codex): 1 turns without a count; 1 exact, 0 approximate"),
            "{out}"
        );
        assert!(out.contains("Preview: nothing written"), "{out}");
    }

    /// With the WAL checkpointed away (a clean close), the preview leaves
    /// no trace at all: no byte of the database changes and no file beside
    /// it appears (SQLite would otherwise create the -wal and -shm files
    /// for a reader).
    #[test]
    fn preview_after_a_clean_close_leaves_no_trace() {
        let dir = tempfile::tempdir().unwrap();
        let (store, raw) = fixture(dir.path());
        drop(raw);
        drop(store);
        assert!(!dir.path().join("hennery.db-wal").exists(), "a clean close");
        let listing = |dir: &Path| {
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        let (db, before) = (bytes(&dir.path().join("hennery.db")), listing(dir.path()));
        let report = recount_in(dir.path(), &preview(), &mut Vec::new()).unwrap();
        assert_eq!(report.exact(), 1);
        assert_eq!(bytes(&dir.path().join("hennery.db")), db);
        assert_eq!(listing(dir.path()), before, "no file appeared beside the database");
    }

    #[test]
    fn write_fills_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _raw) = fixture(dir.path());
        drop(store);
        let mut err = Vec::new();
        let report = recount_in(
            dir.path(),
            &RecountOptions {
                write: true,
                session: None,
            },
            &mut err,
        )
        .unwrap();
        assert!(report.written);
        assert!(
            String::from_utf8(err)
                .unwrap()
                .contains("session s: 1 turns without a count")
        );
        let store = Store::open(&dir.path().join("hennery.db")).unwrap();
        let u = store.session_usage("s").unwrap().unwrap();
        let turn = u.last_turn.unwrap().usage.unwrap();
        assert_eq!((turn.tokens.total_tokens, turn.precision), (43093, Precision::Exact));
        assert_eq!(u.session.tokens.unwrap().total_tokens, 43093);
    }

    /// A collector answering on the admin socket is a refusal; a socket file
    /// nothing listens on (a crashed collector's) is not.
    #[test]
    fn a_running_collector_is_refused_and_a_stale_socket_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _raw) = fixture(dir.path());
        drop(store);
        let socket = dir.path().join(hennery_kernel::admin::ADMIN_SOCKET);
        let listener = UnixListener::bind(&socket).unwrap();
        let err = recount_in(dir.path(), &preview(), &mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("stop it first"), "{err:#}");
        drop(listener);
        assert!(socket.exists(), "the socket file is left behind, as after a crash");
        assert_eq!(recount_in(dir.path(), &preview(), &mut Vec::new()).unwrap().exact(), 1);
        assert!(socket.exists(), "the recount removes nothing");
    }

    #[test]
    fn an_older_database_is_refused_before_anything_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let (store, raw) = fixture(dir.path());
        drop(store);
        raw.pragma_update(None, "user_version", 37).unwrap();
        let err = recount_in(dir.path(), &preview(), &mut Vec::new()).unwrap_err();
        assert!(
            err.to_string()
                .contains("start the collector of this version once first"),
            "{err:#}"
        );
        let err = recount_in(
            dir.path(),
            &RecountOptions {
                write: true,
                session: None,
            },
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("version 37"), "{err:#}");
    }

    /// `hennery up`'s directory: the collector's files are in `collector/`.
    #[test]
    fn ups_directory_resolves_to_its_collector() {
        let dir = tempfile::tempdir().unwrap();
        let collector = dir.path().join("collector");
        std::fs::create_dir(&collector).unwrap();
        let (store, _raw) = fixture(&collector);
        drop(store);
        assert_eq!(collector_dir(dir.path()), collector);
        assert_eq!(collector_dir(&collector), collector);
        let report = recount_in(&collector_dir(dir.path()), &preview(), &mut Vec::new()).unwrap();
        assert_eq!(report.exact(), 1);
    }

    /// The subagent calls are told apart: found on the candidate turns,
    /// filled (or to fill, in a preview) on the turns that got a count,
    /// left on the turns without one; a session counted live has none
    /// filled. A turn without a count never reads "filled".
    #[test]
    fn the_report_tells_found_filled_and_left_subagent_calls_apart() {
        use hennery_sessions::usage_recount::{SessionReport, UNKNOWN_NO_CALLS};
        let session = |id: &str, found: u64, fillable: u64, live: bool| SessionReport {
            id: id.into(),
            agent: "codex".into(),
            candidates: 2,
            exact: 1,
            unknown: [(UNKNOWN_NO_CALLS, 1)].into_iter().collect(),
            subagent_calls: found,
            subagent_calls_fillable: fillable,
            subagents_counted_live: live,
            ..Default::default()
        };
        let mut report = Report {
            sessions_scanned: 3,
            sessions: vec![
                session("x", 3, 2, false),
                session("y", 1, 0, true),
                session("z", 1, 0, false),
            ],
            ..Default::default()
        };
        let mut out = Vec::new();
        print(&report, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(out.contains("x (codex): 2 turns without a count; 1 exact, 0 approximate, 1 left (no model calls stored); 3 subagent calls found: 2 to fill, 1 on a turn left without a count\n"), "{out}");
        assert!(out.contains("y (codex): 2 turns without a count; 1 exact, 0 approximate, 1 left (no model calls stored); 1 subagent call found, counted live already\n"), "{out}");
        assert!(out.contains("z (codex): 2 turns without a count; 1 exact, 0 approximate, 1 left (no model calls stored); 1 subagent call found: 0 to fill, 1 on a turn left without a count\n"), "{out}");
        report.written = true;
        report.sessions[2].skipped = Some("the stored totals exceed the sum of the turns".into());
        let mut out = Vec::new();
        print(&report, &mut out).unwrap();
        let out = String::from_utf8(out).unwrap();
        assert!(
            out.contains("3 subagent calls found: 2 filled, 1 on a turn left without a count\n"),
            "{out}"
        );
        assert!(out.contains("z (codex): 2 turns without a count; 1 exact, 0 approximate, 1 left (no model calls stored); 1 subagent call found: 0 to fill, 1 on a turn left without a count; SKIPPED:"), "{out}");
        assert!(!out.contains("0 filled"), "a skipped session fills nothing: {out}");
    }

    #[test]
    fn a_missing_database_names_the_directory() {
        let dir = tempfile::tempdir().unwrap();
        let err = recount_in(dir.path(), &preview(), &mut Vec::new()).unwrap_err();
        assert!(err.to_string().contains("hennery.db"), "{err:#}");
    }
}
