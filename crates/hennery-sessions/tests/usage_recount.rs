//! `recount`: the turns stored without a count, read from the events the
//! database already holds (turns without a summary, 2026-12-27). The
//! fixtures put the `acp_update` events in the table directly, as a
//! collector from before the feature stored them, so the live path counts
//! nothing and the turn ends without a count.
use hennery_proto::{
    frames::{Indexed, ParkReason, SessionBody, TurnOutcome},
    usage::*,
};
use hennery_sessions::store::Store;
use hennery_sessions::usage_recount::{self, Progress, RecountOptions, Report};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;

fn open(dir: &Path) -> (Store, Connection) {
    let db = dir.join("hennery.db");
    let store = Store::open(&db).unwrap();
    let raw = Connection::open(&db).unwrap();
    (store, raw)
}
fn seed(store: &Store, id: &str, agent: &str, root: &str) {
    store.create_session(id, "host", agent, "/tmp", "hat", None).unwrap();
    started(store, id, 1, root);
}
fn started(store: &Store, id: &str, seq: u64, root: &str) {
    let mut body = SessionBody::session_started("start", root);
    if let SessionBody::SessionStarted { indexed, .. } = &mut body {
        indexed.acp_protocol = Some(2);
    }
    store.ingest(id, seq, &body).unwrap();
}
fn start(store: &Store, id: &str, turn: &str, seq: u64) {
    assert!(
        store
            .open_turn(id, turn, &[json!({"type":"text","text":"test"})])
            .unwrap()
    );
    store
        .ingest(
            id,
            seq,
            &SessionBody::TurnStarted {
                request_id: turn.into(),
                turn_id: turn.into(),
            },
        )
        .unwrap();
}
/// The host's `turn_ended`; the idle that settled the session's activity
/// was stored directly (`stored_update`), so the activity is settled here.
fn end(store: &Store, raw: &Connection, id: &str, turn: &str, seq: u64, usage: Option<Box<TurnUsage>>) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::TurnEnded {
                turn_id: turn.into(),
                outcome: TurnOutcome::Completed,
                stop_reason: None,
                error: None,
                usage,
            },
        )
        .unwrap();
    raw.execute("UPDATE sessions SET activity='idle' WHERE id=?1", [id])
        .unwrap();
}
/// An `acp_update` as an older collector stored it: in the table, unread.
#[allow(clippy::too_many_arguments)]
fn stored_update(
    raw: &Connection,
    owner: &str,
    id: &str,
    seq: u64,
    session: &str,
    turn: Option<&str>,
    early: bool,
    update: Value,
) {
    let body = SessionBody::AcpUpdate {
        indexed: Indexed {
            turn_id: turn.map(str::to_string),
            early,
            ..Default::default()
        },
        payload: json!({"sessionId":session,"update":update}),
    };
    raw.execute(
        "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id) VALUES (?1, ?2, 'acp_update', ?3, '2026-12-20T10:00:00Z', ?4)",
        params![id, seq as i64, serde_json::to_string(&body).unwrap(), owner],
    )
    .unwrap();
}
fn call_json(total: u64) -> Value {
    json!({"sessionUpdate":"token_usage","usage":{"totalTokens":total,"inputTokens":total - 100,"cachedReadTokens":0,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0}})
}
fn quota(total: u64) -> Value {
    json!({"totalTokens":total,"inputTokens":316,"cachedInputTokens":total - 341,"cacheWriteInputTokens":0,"outputTokens":25,"reasoningOutputTokens":0})
}
fn idle_json(extra: Value) -> Value {
    let mut body = json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[]});
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    body
}
fn codex_idle(total: u64) -> Value {
    idle_json(
        json!({"_meta":{"quota":{"token_count":quota(total),"model_usage":[{"model":"gpt-5.2-codex","token_count":quota(total)}]}}}),
    )
}
fn null_idle() -> Value {
    idle_json(json!({"_meta":{"quota":{"token_count":null,"model_usage":[]}}}))
}
fn codex_turn() -> Box<TurnUsage> {
    let count = TokenUsage {
        input_tokens: 316,
        output_tokens: 25,
        total_tokens: 43093,
        cache_read_tokens: Some(42752),
        cache_write_tokens: Some(0),
    };
    Box::new(TurnUsage {
        source: "codex".into(),
        tokens: count.clone(),
        models: vec![ModelUsage {
            model: "gpt-5.2-codex".into(),
            tokens: count,
        }],
        subagents: None,
        precision: Precision::Exact,
        cost: None,
    })
}
/// A count the host stored for a Claude session run through its own CLI:
/// the profile the host does not trust `_meta.quota` for, so the count is
/// the idle's standard `usage` and the source is `acp`.
fn own_cli_turn() -> Box<TurnUsage> {
    let mut turn = codex_turn();
    turn.source = "acp".into();
    turn
}
fn run(raw: &mut Connection, write: bool, session: Option<&str>) -> Report {
    usage_recount::recount(
        raw,
        &RecountOptions {
            write,
            session: session.map(str::to_string),
        },
        &mut |_: Progress| {},
    )
    .unwrap()
}
fn turn_usage(raw: &Connection, turn: &str) -> Option<TurnUsage> {
    raw.query_row("SELECT usage FROM turns WHERE turn_id=?1", [turn], |r| {
        r.get::<_, Option<String>>(0)
    })
    .unwrap()
    .map(|s| serde_json::from_str(&s).unwrap())
}

/// A session of three turns: A ended with a quota idle and no count stored
/// (before #531), B interrupted with calls and a null quota, C counted at
/// the time. The preview says what would be recovered and writes nothing;
/// the write fills A exact and B approximate, and the session's totals are
/// the sum of its three turns.
#[test]
fn a_quota_idle_recovers_an_exact_count_and_calls_an_approximate_one() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, call_json(43093));
    stored_update(&raw, &owner, "s", 4, "root", Some("a"), false, codex_idle(43093));
    end(&store, &raw, "s", "a", 5, None);
    start(&store, "s", "b", 6);
    stored_update(&raw, &owner, "s", 7, "root", Some("b"), false, call_json(5000));
    stored_update(&raw, &owner, "s", 8, "root", Some("b"), false, null_idle());
    stored_update(&raw, &owner, "s", 9, "root", Some("b"), false, call_json(3000));
    end(&store, &raw, "s", "b", 10, None);
    start(&store, "s", "c", 11);
    end(&store, &raw, "s", "c", 12, Some(codex_turn()));
    let before = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!((before.turns, before.reported_turns), (3, 1));
    drop(store);

    let report = run(&mut raw, false, None);
    assert!(!report.written);
    assert_eq!(
        (
            report.sessions_scanned,
            report.exact(),
            report.approximate(),
            report.unknown()
        ),
        (1, 1, 1, 0)
    );
    assert_eq!(report.sessions[0].candidates, 2);
    assert_eq!(turn_usage(&raw, "a"), None);
    assert_eq!(turn_usage(&raw, "b"), None);

    let report = run(&mut raw, true, None);
    assert!(report.written);
    assert_eq!((report.exact(), report.approximate(), report.skipped()), (1, 1, 0));
    let a = turn_usage(&raw, "a").unwrap();
    assert_eq!(
        (a.tokens.total_tokens, a.precision, a.models.len()),
        (43093, Precision::Exact, 1)
    );
    assert_eq!(a.tokens.cache_read_tokens, Some(42752));
    let b = turn_usage(&raw, "b").unwrap();
    assert_eq!((b.tokens.total_tokens, b.precision), (8000, Precision::Approximate));
    assert!(b.models.is_empty() && b.subagents.is_none());
    drop(raw);
    let store = Store::open(&dir.path().join("hennery.db")).unwrap();
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 43093 + 8000 + 43093);
    assert_eq!((u.session.turns, u.session.reported_turns), (3, 3));
    assert_eq!(u.session.models[0].tokens.total_tokens, 2 * 43093);
    let approximate = u.session.approximate.as_ref().unwrap();
    assert_eq!((approximate.turns, approximate.tokens.total_tokens), (1, 8000));
    assert!(!u.session.partial);
    assert!(u.session.reports_calls);
    // Rebuilt from the rows: the first counted turn is A now, not C.
    assert!(u.session.since.as_deref().unwrap() <= before.since.as_deref().unwrap());
}

#[test]
fn a_second_run_adds_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, codex_idle(43093));
    end(&store, &raw, "s", "a", 4, None);
    drop(store);
    run(&mut raw, true, None);
    let totals = |raw: &Connection| -> String {
        raw.query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
            .unwrap()
    };
    let once = (totals(&raw), turn_usage(&raw, "a"));
    let report = run(&mut raw, true, None);
    assert_eq!((report.sessions_scanned, report.exact()), (0, 0));
    assert_eq!((totals(&raw), turn_usage(&raw, "a")), once);
}

/// A session parked and resumed has a new agent session id: the root of a
/// turn is the one the applied `session_started` before it announced. A
/// `session_started` the store did not apply (a retried start of an active
/// session) names no root, and an update without a `sessionId` is neither
/// the root's nor a child's: it is skipped, never guessed.
#[test]
fn the_root_of_an_old_turn_is_the_applied_session_started_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "a");
    start(&store, "s", "t1", 2);
    stored_update(&raw, &owner, "s", 3, "a", Some("t1"), false, call_json(5000));
    end(&store, &raw, "s", "t1", 4, None);
    // Parked, resumed: the resume's start is applied and announces "b".
    store
        .ingest(
            "s",
            5,
            &SessionBody::SessionParked {
                reason: ParkReason::Idle,
            },
        )
        .unwrap();
    store.request_resume("s", "hat").unwrap();
    started(&store, "s", 6, "b");
    // A start re-emitted while active: stored, not applied, no new root.
    started(&store, "s", 7, "zzz");
    start(&store, "s", "t2", 8);
    stored_update(&raw, &owner, "s", 9, "b", Some("t2"), false, call_json(7000));
    stored_update(&raw, &owner, "s", 10, "c", Some("t2"), false, call_json(2000));
    // No session id at all: skipped.
    let body = SessionBody::AcpUpdate {
        indexed: Indexed {
            turn_id: Some("t2".into()),
            ..Default::default()
        },
        payload: json!({"update": {"sessionUpdate":"token_usage","usage": call_json(9000)["usage"]}}),
    };
    raw.execute(
        "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id) VALUES ('s', 11, 'acp_update', ?1, '2026-12-20T10:00:00Z', ?2)",
        params![serde_json::to_string(&body).unwrap(), owner],
    )
    .unwrap();
    end(&store, &raw, "s", "t2", 12, None);
    let applied: Vec<i64> = raw
        .prepare("SELECT applied FROM events WHERE session_id='s' AND kind='session_started' ORDER BY event_id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(applied, [1, 1, 0], "the resume applied, the retry did not");
    drop(store);
    let report = run(&mut raw, true, None);
    assert_eq!((report.exact(), report.approximate(), report.unknown()), (0, 2, 0));
    let t1 = turn_usage(&raw, "t1").unwrap();
    assert_eq!((t1.tokens.total_tokens, t1.subagents.is_none()), (5000, true));
    let t2 = turn_usage(&raw, "t2").unwrap();
    assert_eq!(t2.tokens.total_tokens, 7000);
    let sub = t2.subagents.unwrap();
    assert_eq!(
        (sub.calls, sub.tokens.total_tokens, sub.counted),
        (1, 2000, SubagentCounted::Apart)
    );
    assert_eq!(report.sessions[0].subagent_calls, 1);
    assert!(!report.sessions[0].subagents_counted_live);
}

/// Session X was stored by a collector without the subagent feature: its
/// calls are filled once, on the turn and in the totals. Session Y's calls
/// were counted live (`reports_calls`): the count is filled, the subagent
/// totals are not touched.
#[test]
fn subagents_are_filled_once_and_never_twice() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "x", "codex", "root");
    start(&store, "x", "x-t1", 2);
    stored_update(&raw, &owner, "x", 3, "sub", Some("x-t1"), false, call_json(2000));
    stored_update(&raw, &owner, "x", 4, "root", Some("x-t1"), false, codex_idle(43093));
    end(&store, &raw, "x", "x-t1", 5, None);
    seed(&store, "y", "codex", "root");
    start(&store, "y", "y-t1", 2);
    // Live: the child's call is staged by this collector…
    store
        .ingest(
            "y",
            3,
            &SessionBody::AcpUpdate {
                indexed: Indexed {
                    turn_id: Some("y-t1".into()),
                    ..Default::default()
                },
                payload: json!({"sessionId":"sub","update":call_json(2000)}),
            },
        )
        .unwrap();
    // …the idle was stored but the host sent no count (an older host).
    stored_update(&raw, &owner, "y", 4, "root", Some("y-t1"), false, codex_idle(43093));
    end(&store, &raw, "y", "y-t1", 5, None);
    let y_before = store.session_usage("y").unwrap().unwrap().session;
    assert!(y_before.reports_calls);
    assert_eq!(
        y_before
            .subagents
            .as_ref()
            .unwrap()
            .unknown
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        2000
    );
    // Session Z: a child's call on a turn that gets no count (no root
    // call, no idle): found, not filled, not lost from the report.
    seed(&store, "z", "codex", "root");
    start(&store, "z", "z-t1", 2);
    stored_update(&raw, &owner, "z", 3, "sub", Some("z-t1"), false, call_json(2000));
    end(&store, &raw, "z", "z-t1", 4, None);
    drop(store);
    let report = run(&mut raw, true, None);
    assert_eq!(report.exact(), 2);
    let by_id = |id: &str| report.sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!((by_id("x").subagent_calls, by_id("x").subagent_calls_fillable), (1, 1));
    assert_eq!((by_id("y").subagent_calls, by_id("y").subagent_calls_fillable), (1, 0));
    assert_eq!((by_id("z").subagent_calls, by_id("z").subagent_calls_fillable), (1, 0));
    assert_eq!(by_id("z").unknown[usage_recount::UNKNOWN_NO_CALLS], 1);
    let store = Store::open(&dir.path().join("hennery.db")).unwrap();
    let x = store.session_usage("x").unwrap().unwrap();
    let x_turn = x.last_turn.as_ref().unwrap().usage.as_ref().unwrap();
    assert_eq!(x_turn.subagents.as_ref().unwrap().tokens.total_tokens, 2000);
    assert_eq!(x_turn.subagents.as_ref().unwrap().counted, SubagentCounted::Apart);
    let x_sub = x.session.subagents.as_ref().unwrap();
    assert_eq!(
        (
            x_sub.calls,
            x_sub.turns,
            x_sub.apart.as_ref().unwrap().tokens.total_tokens
        ),
        (1, 1, 2000)
    );
    assert!(x.session.reports_calls);
    let y = store.session_usage("y").unwrap().unwrap();
    let y_turn = y.last_turn.as_ref().unwrap().usage.as_ref().unwrap();
    assert_eq!(y_turn.tokens.total_tokens, 43093);
    assert!(y_turn.subagents.is_none());
    assert_eq!(y.session.subagents, y_before.subagents);
    let y_report = report.sessions.iter().find(|s| s.id == "y").unwrap();
    assert!(y_report.subagents_counted_live);
    assert_eq!(y_report.subagent_calls, 1);
}

#[test]
fn an_invalid_summary_and_early_replays_stay_unknown_with_reasons() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "bad", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("bad"), false, call_json(5000));
    stored_update(
        &raw,
        &owner,
        "s",
        4,
        "root",
        Some("bad"),
        false,
        idle_json(json!({"usage":{"totalTokens":1,"inputTokens":5,"outputTokens":5}})),
    );
    end(&store, &raw, "s", "bad", 5, None);
    start(&store, "s", "replayed", 6);
    stored_update(&raw, &owner, "s", 7, "root", Some("replayed"), true, call_json(5000));
    end(&store, &raw, "s", "replayed", 8, None);
    start(&store, "s", "empty", 9);
    end(&store, &raw, "s", "empty", 10, None);
    drop(store);
    let report = run(&mut raw, true, None);
    assert_eq!((report.exact(), report.approximate(), report.unknown()), (0, 0, 3));
    let unknown = &report.sessions[0].unknown;
    assert_eq!(unknown[usage_recount::UNKNOWN_INVALID_SUMMARY], 1);
    assert_eq!(unknown[usage_recount::UNKNOWN_REPLAYED_ONLY], 1);
    assert_eq!(unknown[usage_recount::UNKNOWN_NO_EVENTS], 1);
    for turn in ["bad", "replayed", "empty"] {
        assert_eq!(turn_usage(&raw, turn), None, "{turn}");
    }
}

/// A steered turn's segments add up as the host's driver adds them: two
/// counted idles are one exact count; an idle without a count before an
/// idle with one leaves the turn unknown, as the host leaves it (never the
/// last segment's count as the turn's); and an idle whose `usage` is there
/// but invalid stays unknown whatever its quota says, as on #531.
#[test]
fn steered_segments_add_up_or_leave_the_turn_unknown_as_the_host_does() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    // A steer is a new prompt: `running` between the segments' idles.
    let running = json!({"sessionUpdate":"state_update","state":"running","background":[]});
    start(&store, "s", "both", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("both"), false, codex_idle(1000));
    stored_update(&raw, &owner, "s", 100, "root", Some("both"), false, running.clone());
    stored_update(&raw, &owner, "s", 4, "root", Some("both"), false, codex_idle(500));
    end(&store, &raw, "s", "both", 5, None);
    start(&store, "s", "gap", 6);
    stored_update(&raw, &owner, "s", 7, "root", Some("gap"), false, call_json(5000));
    stored_update(&raw, &owner, "s", 8, "root", Some("gap"), false, null_idle());
    stored_update(&raw, &owner, "s", 101, "root", Some("gap"), false, running);
    stored_update(&raw, &owner, "s", 9, "root", Some("gap"), false, codex_idle(43093));
    end(&store, &raw, "s", "gap", 10, None);
    start(&store, "s", "invalid-usage", 11);
    stored_update(
        &raw,
        &owner,
        "s",
        12,
        "root",
        Some("invalid-usage"),
        false,
        call_json(5000),
    );
    let mut beside_quota = codex_idle(43093);
    beside_quota["usage"] = json!({"totalTokens":1,"inputTokens":5,"outputTokens":5});
    stored_update(
        &raw,
        &owner,
        "s",
        13,
        "root",
        Some("invalid-usage"),
        false,
        beside_quota,
    );
    end(&store, &raw, "s", "invalid-usage", 14, None);
    drop(store);
    let report = run(&mut raw, true, None);
    assert_eq!((report.exact(), report.approximate(), report.unknown()), (1, 0, 2));
    let both = turn_usage(&raw, "both").unwrap();
    assert_eq!((both.tokens.total_tokens, both.precision), (1500, Precision::Exact));
    assert_eq!(both.models[0].tokens.total_tokens, 1500);
    assert_eq!(turn_usage(&raw, "gap"), None);
    assert_eq!(turn_usage(&raw, "invalid-usage"), None);
    let unknown = &report.sessions[0].unknown;
    assert_eq!(unknown[usage_recount::UNKNOWN_SEGMENT_UNCOUNTED], 1);
    assert_eq!(unknown[usage_recount::UNKNOWN_INVALID_SUMMARY], 1);
}

/// A field in the stored totals this binary does not know survives the
/// recount's write of the row.
#[test]
fn an_unknown_field_of_the_stored_totals_survives_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "t1", 2);
    // A child's call counted live writes the totals row in its full shape.
    store
        .ingest(
            "s",
            3,
            &SessionBody::AcpUpdate {
                indexed: Indexed {
                    turn_id: Some("t1".into()),
                    ..Default::default()
                },
                payload: json!({"sessionId":"sub","update":call_json(2000)}),
            },
        )
        .unwrap();
    stored_update(&raw, &owner, "s", 4, "root", Some("t1"), false, codex_idle(43093));
    end(&store, &raw, "s", "t1", 5, None);
    raw.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.from_the_future',json('{\"a\":1}')) WHERE id='s'",
        [],
    )
    .unwrap();
    drop(store);
    assert_eq!(run(&mut raw, true, None).exact(), 1);
    let stored: String = raw
        .query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
        .unwrap();
    let json: Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(json["from_the_future"], json!({"a":1}), "{stored}");
    assert_eq!(json["tokens"]["total_tokens"], 43093);
}

/// The host trusts a Claude idle's `_meta.quota` only for the profile that
/// runs claude-agent-acp's own CLI, not for one run through the user's
/// own (`ClaudeOwnCli`, stored with source `acp`). The stored rows tell
/// the profile when any turn was counted: a session whose counted turns
/// say `acp` is read as the host read it, from the standard `usage` only.
/// A quota idle is still a summary (the live path marks it so too), so
/// the turn stays without a count, with the reason, never approximated
/// from the root's calls and never counted from the quota. With no
/// counted turn to tell by, the quota is trusted (the documented
/// limitation).
#[test]
fn a_claude_session_run_through_its_own_cli_is_read_as_the_host_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    let claude_quota = idle_json(
        json!({"_meta":{"quota":{"token_count":quota(43093),"model_usage":[{"model":"claude-opus-5-5","token_count":quota(43093)}]}}}),
    );
    for (id, counted) in [("own", own_cli_turn()), ("acp", codex_turn())] {
        seed(&store, id, "claude", &format!("root-{id}"));
        start(&store, id, &format!("{id}-a"), 2);
        stored_update(
            &raw,
            &owner,
            id,
            3,
            &format!("root-{id}"),
            Some(&format!("{id}-a")),
            false,
            call_json(5000),
        );
        stored_update(
            &raw,
            &owner,
            id,
            4,
            &format!("root-{id}"),
            Some(&format!("{id}-a")),
            false,
            claude_quota.clone(),
        );
        end(&store, &raw, id, &format!("{id}-a"), 5, None);
        start(&store, id, &format!("{id}-b"), 6);
        let mut counted = counted;
        if id == "acp" {
            counted.source = "claude".into();
        }
        end(&store, &raw, id, &format!("{id}-b"), 7, Some(counted));
    }
    drop(store);
    let report = run(&mut raw, true, None);
    let by_id = |id: &str| report.sessions.iter().find(|s| s.id == id).unwrap();
    assert_eq!(
        (by_id("own").exact, by_id("own").approximate),
        (0, 0),
        "own CLI: the quota is not trusted"
    );
    assert_eq!(
        by_id("own").unknown,
        [(usage_recount::UNKNOWN_UNTRUSTED_SUMMARY, 1)].into_iter().collect()
    );
    assert_eq!(turn_usage(&raw, "own-a"), None, "unknown live, unknown now");
    assert_eq!(
        (by_id("acp").exact, by_id("acp").approximate),
        (1, 0),
        "claude-agent-acp's CLI: the quota is the count"
    );
    assert_eq!(turn_usage(&raw, "acp-a").map(|u| u.tokens.total_tokens), Some(43093));
}

/// A second `--write` changes nothing, for every profile: the turns it
/// filled are no candidates, the turns it left stay left for the same
/// reason. An approximation is no evidence of the profile (only exact
/// counts tell it), and it carries the recognised source (`acp` for a
/// Claude session through the user's own CLI), so the second run reads
/// the session as the first did.
#[test]
fn a_second_write_changes_nothing_for_claude_its_own_cli_and_codex() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    let quota_idle = codex_idle(43093);
    for (id, agent, counted_source) in [
        ("cl", "claude", "claude"),
        ("own", "claude", "acp"),
        ("cx", "codex", "codex"),
    ] {
        let root = format!("root-{id}");
        seed(&store, id, agent, &root);
        // a: a root call and a quota idle; b: a root call and no idle at all (interrupted); c: counted at the time.
        start(&store, id, &format!("{id}-a"), 2);
        stored_update(
            &raw,
            &owner,
            id,
            3,
            &root,
            Some(&format!("{id}-a")),
            false,
            call_json(5000),
        );
        stored_update(
            &raw,
            &owner,
            id,
            4,
            &root,
            Some(&format!("{id}-a")),
            false,
            quota_idle.clone(),
        );
        end(&store, &raw, id, &format!("{id}-a"), 5, None);
        start(&store, id, &format!("{id}-b"), 6);
        stored_update(
            &raw,
            &owner,
            id,
            7,
            &root,
            Some(&format!("{id}-b")),
            false,
            call_json(3000),
        );
        end(&store, &raw, id, &format!("{id}-b"), 8, None);
        start(&store, id, &format!("{id}-c"), 9);
        let mut counted = codex_turn();
        counted.source = counted_source.into();
        end(&store, &raw, id, &format!("{id}-c"), 10, Some(counted));
    }
    drop(store);
    let first = run(&mut raw, true, None);
    let by_id = |report: &Report, id: &str| -> (u64, u64, u64) {
        let s = report.sessions.iter().find(|s| s.id == id).unwrap();
        (s.exact, s.approximate, s.unknown.values().sum())
    };
    assert_eq!(by_id(&first, "cl"), (1, 1, 0));
    assert_eq!(
        by_id(&first, "own"),
        (0, 1, 1),
        "the quota is not trusted, b is approximated"
    );
    assert_eq!(by_id(&first, "cx"), (1, 1, 0));
    assert_eq!(
        turn_usage(&raw, "own-b").unwrap().source,
        "acp",
        "the approximation keeps the recognised source"
    );
    assert_eq!(turn_usage(&raw, "cl-b").unwrap().source, "claude");
    let snapshot = |raw: &Connection| -> Vec<(String, Option<String>, Option<String>)> {
        raw.prepare("SELECT turn_id, usage, (SELECT usage_totals FROM sessions WHERE id = turns.session_id) FROM turns ORDER BY turn_id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    let after_first = snapshot(&raw);
    let second = run(&mut raw, true, None);
    assert_eq!(
        second.sessions.len(),
        1,
        "only the session with a turn still without a count"
    );
    assert_eq!(by_id(&second, "own"), (0, 0, 1));
    assert_eq!(
        second.sessions[0].unknown,
        [(usage_recount::UNKNOWN_UNTRUSTED_SUMMARY, 1)].into_iter().collect()
    );
    assert_eq!(snapshot(&raw), after_first, "the second run wrote nothing different");
}

/// codex-acp may send the idle of one turn end twice. An idle that
/// follows an idle with no `running` in between is the same boundary: it
/// replaces the earlier one instead of adding to it. When the two differ,
/// the boundary cannot be told and the turn stays unknown with the reason.
#[test]
fn a_repeated_idle_of_one_boundary_replaces_the_earlier_one() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    let running = json!({"sessionUpdate":"state_update","state":"running","background":[]});
    // a: the same idle twice.
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, codex_idle(1000));
    stored_update(&raw, &owner, "s", 4, "root", Some("a"), false, codex_idle(1000));
    end(&store, &raw, "s", "a", 5, None);
    // b: two segments, a running between.
    start(&store, "s", "b", 6);
    stored_update(&raw, &owner, "s", 7, "root", Some("b"), false, codex_idle(1000));
    stored_update(&raw, &owner, "s", 8, "root", Some("b"), false, running.clone());
    stored_update(&raw, &owner, "s", 9, "root", Some("b"), false, codex_idle(500));
    end(&store, &raw, "s", "b", 10, None);
    // c: two different idles with nothing between: which boundary?
    start(&store, "s", "c", 11);
    stored_update(&raw, &owner, "s", 12, "root", Some("c"), false, codex_idle(1000));
    stored_update(&raw, &owner, "s", 13, "root", Some("c"), false, codex_idle(700));
    end(&store, &raw, "s", "c", 14, None);
    // d: the same counts twice, the rest of the idle differs (a background
    // task listed the second time, another stop reason): one boundary.
    start(&store, "s", "d", 15);
    let mut again = codex_idle(1000);
    again["background"] = json!([{"id":"bg-1","state":"running"}]);
    again["stopReason"] = json!("cancelled");
    stored_update(&raw, &owner, "s", 16, "root", Some("d"), false, codex_idle(1000));
    stored_update(&raw, &owner, "s", 17, "root", Some("d"), false, again);
    end(&store, &raw, "s", "d", 18, None);
    drop(store);
    let report = run(&mut raw, true, None);
    assert_eq!((report.exact(), report.unknown()), (3, 1));
    assert_eq!(turn_usage(&raw, "a").unwrap().tokens.total_tokens, 1000);
    assert_eq!(turn_usage(&raw, "b").unwrap().tokens.total_tokens, 1500);
    assert_eq!(turn_usage(&raw, "c"), None);
    assert_eq!(turn_usage(&raw, "d").unwrap().tokens.total_tokens, 1000);
    assert_eq!(
        report.sessions[0].unknown,
        [(usage_recount::UNKNOWN_AMBIGUOUS_BOUNDARY, 1)].into_iter().collect()
    );
}

/// The stored totals keep the first 32 model rows; an old turn recovered
/// now sorts before them (its `usage_at` becomes its `created_at`), so a
/// rebuild would drop the 32nd. The preview says the session would be
/// skipped, with the reason the write gives, and the write changes nothing.
#[test]
fn the_preview_foresees_a_rebuild_that_would_lose_a_model_row() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, codex_idle(1000));
    end(&store, &raw, "s", "a", 4, None);
    for i in 0..32u64 {
        let id = format!("t{i:02}");
        let mut turn = codex_turn();
        turn.models[0].model = format!("model-{i:02}");
        start(&store, "s", &id, 5 + 2 * i);
        end(&store, &raw, "s", &id, 6 + 2 * i, Some(turn));
    }
    drop(store);
    let before: String = raw
        .query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&before).unwrap()["models"]
            .as_array()
            .unwrap()
            .len(),
        32
    );
    let preview = run(&mut raw, false, None);
    assert_eq!((preview.skipped(), preview.exact()), (1, 0));
    assert!(
        preview.sessions[0].skipped.as_deref().unwrap().contains("model"),
        "{preview:?}"
    );
    let report = run(&mut raw, true, None);
    assert_eq!(report.sessions[0].skipped, preview.sessions[0].skipped);
    assert_eq!(turn_usage(&raw, "a"), None);
    let after: String = raw
        .query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(after, before);
}

/// A stored total above its rows is a loss a rebuild would make: the
/// session is skipped whole before anything is added, with the reason, and
/// its turns stay as they are.
#[test]
fn a_session_whose_totals_exceed_its_turns_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, codex_idle(43093));
    end(&store, &raw, "s", "a", 4, None);
    start(&store, "s", "c", 5);
    end(&store, &raw, "s", "c", 6, Some(codex_turn()));
    drop(store);
    raw.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.tokens.total_tokens',1000000) WHERE id='s'",
        [],
    )
    .unwrap();
    let preview = run(&mut raw, false, None);
    assert_eq!(preview.skipped(), 1);
    let report = run(&mut raw, true, None);
    assert_eq!((report.skipped(), report.exact()), (1, 0));
    assert!(report.sessions[0].skipped.as_deref().unwrap().contains("do not match"));
    assert_eq!(turn_usage(&raw, "a"), None);
    let total: i64 = raw
        .query_row(
            "SELECT json_extract(usage_totals,'$.tokens.total_tokens') FROM sessions WHERE id='s'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(total, 1_000_000);
}

/// The stored aggregate claims a turn its rows no longer hold: the count
/// to recover is exactly the size of the gap, so a check after adding it
/// would see nothing wrong. The rows are compared with the aggregate
/// before anything is added, and the session is skipped with that reason,
/// in the preview and in the write; nothing changes.
#[test]
fn a_session_whose_rows_do_not_add_up_to_its_totals_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    seed(&store, "s", "codex", "root");
    start(&store, "s", "a", 2);
    stored_update(&raw, &owner, "s", 3, "root", Some("a"), false, codex_idle(43093));
    end(&store, &raw, "s", "a", 4, None);
    start(&store, "s", "c", 5);
    end(&store, &raw, "s", "c", 6, Some(codex_turn()));
    start(&store, "s", "d", 7);
    end(&store, &raw, "s", "d", 8, Some(codex_turn()));
    drop(store);
    // Row d lost its count; the aggregate still holds it.
    raw.execute("UPDATE turns SET usage=NULL WHERE turn_id='d'", [])
        .unwrap();
    for write in [false, true] {
        let report = run(&mut raw, write, None);
        assert_eq!((report.skipped(), report.exact()), (1, 0), "write {write}");
        let reason = report.sessions[0].skipped.as_deref().unwrap();
        assert!(reason.contains("do not match"), "{reason}");
        assert_eq!(report.sessions[0].candidates, 2);
    }
    assert_eq!(turn_usage(&raw, "a"), None);
    let (total, turns): (i64, i64) = raw
        .query_row(
            "SELECT json_extract(usage_totals,'$.tokens.total_tokens'), json_extract(usage_totals,'$.reported_turns') FROM sessions WHERE id='s'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((total, turns), (2 * 43093, 2));
}

/// `--session` limits the scan; a deleted session, an ACP v1 session and
/// a session of a purged hat (never read by `session_usage` either) are
/// not scanned at all.
#[test]
fn the_scope_is_one_session_or_every_live_v2_session() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    for id in ["s1", "s2", "v1", "gone", "purged"] {
        let hat = if id == "purged" { "old-hat" } else { "hat" };
        store.create_session(id, "host", "codex", "/tmp", hat, None).unwrap();
        let mut body = SessionBody::session_started("start", "root");
        if let SessionBody::SessionStarted { indexed, .. } = &mut body {
            indexed.acp_protocol = Some(if id == "v1" { 1 } else { 2 });
        }
        store.ingest(id, 1, &body).unwrap();
        start(&store, id, &format!("{id}-t"), 2);
        stored_update(
            &raw,
            &owner,
            id,
            3,
            "root",
            Some(&format!("{id}-t")),
            false,
            codex_idle(43093),
        );
        end(&store, &raw, id, &format!("{id}-t"), 4, None);
    }
    store.ingest("gone", 5, &SessionBody::SessionClosed).unwrap();
    assert!(matches!(
        store.delete_session("gone", None).unwrap(),
        hennery_sessions::store::Deletion::Done { .. }
    ));
    raw.execute(
        "INSERT INTO purged_hats(owner_id,hat_id,purged_at) VALUES(?1,'old-hat',0)",
        [&owner],
    )
    .unwrap();
    drop(store);
    let one = run(&mut raw, false, Some("s1"));
    assert_eq!(one.sessions_scanned, 1);
    assert_eq!(one.sessions[0].id, "s1");
    let all = run(&mut raw, false, None);
    let ids: Vec<&str> = all.sessions.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["s1", "s2"]);
}

/// 200 000 events on 400 sessions: the pass is one cursor per session and
/// the accumulators are per candidate turn, so the time is linear and the
/// memory flat. Prints the elapsed time for the record.
#[test]
#[ignore]
fn two_hundred_thousand_events_in_bounded_time() {
    let dir = tempfile::tempdir().unwrap();
    let (store, mut raw) = open(dir.path());
    let owner = store.owner_id().to_string();
    let sessions = 400u64;
    let turns = 25u64;
    for s in 0..sessions {
        let id = format!("s{s}");
        seed(&store, &id, "codex", "root");
        let mut seq = 2;
        for t in 0..turns {
            let turn = format!("{id}-t{t}");
            start(&store, &id, &turn, seq);
            end(&store, &raw, &id, &turn, seq + 1, None);
            seq += 2;
        }
    }
    raw.execute_batch("BEGIN").unwrap();
    {
        let mut insert = raw
            .prepare("INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id) VALUES (?1, ?2, 'acp_update', ?3, '2026-12-20T10:00:00Z', ?4)")
            .unwrap();
        for s in 0..sessions {
            let id = format!("s{s}");
            let mut seq = 1000i64;
            for t in 0..turns {
                let turn = format!("{id}-t{t}");
                for c in 0..19u64 {
                    let body = SessionBody::AcpUpdate {
                        indexed: Indexed {
                            turn_id: Some(turn.clone()),
                            ..Default::default()
                        },
                        payload: json!({"sessionId":"root","update":call_json(1000 + c)}),
                    };
                    insert
                        .execute(params![id, seq, serde_json::to_string(&body).unwrap(), owner])
                        .unwrap();
                    seq += 1;
                }
                let body = SessionBody::AcpUpdate {
                    indexed: Indexed {
                        turn_id: Some(turn.clone()),
                        ..Default::default()
                    },
                    payload: json!({"sessionId":"root","update":if t % 2 == 0 { codex_idle(43093) } else { null_idle() }}),
                };
                insert
                    .execute(params![id, seq, serde_json::to_string(&body).unwrap(), owner])
                    .unwrap();
                seq += 1;
            }
        }
    }
    raw.execute_batch("COMMIT").unwrap();
    drop(store);
    let started = std::time::Instant::now();
    let mut progress = 0u64;
    let report = usage_recount::recount(
        &mut raw,
        &RecountOptions {
            write: true,
            session: None,
        },
        &mut |p| {
            if let Progress::Events(n) = p {
                progress = n;
            }
        },
    )
    .unwrap();
    let elapsed = started.elapsed();
    // Twenty events a turn, and each session's `session_started`.
    assert_eq!(report.events_read, sessions * turns * 20 + sessions);
    assert_eq!(report.sessions_scanned, sessions);
    assert_eq!(report.exact(), sessions * (turns / 2 + 1));
    assert_eq!(report.approximate(), sessions * (turns / 2));
    assert!(progress >= 190_000, "{progress}");
    eprintln!("recount of {} events in {elapsed:?}", report.events_read);
}
