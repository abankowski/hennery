//! A turn whose idle gave no count is summed from the root session's
//! `token_usage` updates stamped with it, marked approximate, never beside
//! or instead of an idle count (turns without a summary, 2026-12-27).
use hennery_proto::{
    frames::{Indexed, ParkReason, SessionBody, TurnOutcome},
    usage::*,
};
use hennery_sessions::store::Store;
use serde_json::{Value, json};

const ROOT: &str = "agent-id";

fn seed(store: &Store, id: &str, hat: &str) {
    store.create_session(id, "host", "codex", "/tmp", hat, None).unwrap();
    store
        .ingest(id, 1, &SessionBody::session_started("start", ROOT))
        .unwrap();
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
fn end(store: &Store, id: &str, turn: &str, seq: u64, usage: Option<Box<TurnUsage>>, outcome: TurnOutcome) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::TurnEnded {
                turn_id: turn.into(),
                outcome,
                stop_reason: None,
                error: None,
                usage,
            },
        )
        .unwrap();
}
fn update(store: &Store, id: &str, seq: u64, session: &str, turn: Option<&str>, update: Value) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::AcpUpdate {
                indexed: Indexed {
                    turn_id: turn.map(str::to_string),
                    ..Default::default()
                },
                payload: json!({"sessionId":session,"update":update}),
            },
        )
        .unwrap();
}
/// A `token_usage` on `session`, stamped with the turn open on the actor.
fn call(store: &Store, id: &str, seq: u64, session: &str, turn: Option<&str>, total: u64) {
    update(
        store,
        id,
        seq,
        session,
        turn,
        json!({"sessionUpdate":"token_usage","usage":{"totalTokens":total,"inputTokens":total - 100,"cachedReadTokens":0,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0}}),
    );
}
/// The root's idle, as codex-acp 2.18.0 sends it, with the given `_meta`
/// and `usage` fields (absent when null).
fn idle(store: &Store, id: &str, seq: u64, turn: &str, extra: Value) {
    let mut body = json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[]});
    for (key, value) in extra.as_object().unwrap() {
        body[key] = value.clone();
    }
    update(store, id, seq, ROOT, Some(turn), body);
}
fn detach(store: &Store, id: &str, seq: u64) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::SessionParked {
                reason: ParkReason::AdapterExited,
            },
        )
        .unwrap();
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
/// A Claude turn's count, whose model rows hold its subagents: they exceed
/// the count by 2000, one subagent call's worth.
fn claude_turn() -> Box<TurnUsage> {
    let count = TokenUsage {
        input_tokens: 9_000,
        output_tokens: 1_000,
        total_tokens: 10_000,
        cache_read_tokens: None,
        cache_write_tokens: None,
    };
    Box::new(TurnUsage {
        source: "claude".into(),
        tokens: count.clone(),
        models: vec![ModelUsage {
            model: "claude-opus-5-5".into(),
            tokens: TokenUsage {
                input_tokens: 10_900,
                output_tokens: 1_100,
                total_tokens: 12_000,
                ..count
            },
        }],
        subagents: None,
        precision: Precision::Exact,
        cost: None,
    })
}
fn late(turn: &str, usage: Box<TurnUsage>) -> SessionBody {
    SessionBody::TurnEnded {
        turn_id: turn.into(),
        outcome: TurnOutcome::Completed,
        stop_reason: None,
        error: None,
        usage: Some(usage),
    }
}
fn bucket(u: &SessionUsage, pick: fn(&SubagentTotals) -> &Option<SubagentCalls>) -> Option<(u64, u64)> {
    pick(u.session.subagents.as_ref().unwrap())
        .as_ref()
        .map(|c| (c.calls, c.tokens.total_tokens))
}
fn last(u: &SessionUsage) -> &TurnUsage {
    u.last_turn.as_ref().unwrap().usage.as_ref().expect("a counted turn")
}

/// The host detached in the middle of the turn (adapter exit, host
/// restart): the collector ends the turn interrupted and counts the root's
/// calls, those after the null-quota idle included, as approximate; the
/// child's call is apart by construction.
#[test]
fn a_detached_turn_is_approximated_from_the_roots_calls() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    call(&store, "s", 4, ROOT, Some("t1"), 3000);
    call(&store, "s", 5, "sub", Some("t1"), 2000);
    idle(
        &store,
        "s",
        6,
        "t1",
        json!({"_meta":{"quota":{"token_count":null,"model_usage":[]}}}),
    );
    call(&store, "s", 7, ROOT, Some("t1"), 1000);
    detach(&store, "s", 8);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.last_turn.as_ref().unwrap().outcome, "interrupted");
    let turn = last(&u);
    assert_eq!(turn.tokens.total_tokens, 9000);
    assert_eq!(turn.tokens.input_tokens, 9000 - 300);
    assert_eq!(turn.precision, Precision::Approximate);
    assert_eq!(turn.source, "codex");
    assert!(turn.models.is_empty());
    let sub = turn.subagents.as_ref().unwrap();
    assert_eq!(
        (sub.calls, sub.tokens.total_tokens, sub.counted),
        (1, 2000, SubagentCounted::Apart)
    );
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 9000);
    assert_eq!((u.session.turns, u.session.reported_turns), (1, 1));
    assert!(!u.session.partial);
    let approximate = u.session.approximate.as_ref().unwrap();
    assert_eq!((approximate.turns, approximate.tokens.total_tokens), (1, 9000));
    assert_eq!(
        u.session
            .subagents
            .as_ref()
            .unwrap()
            .apart
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        2000
    );
    let wire = serde_json::to_value(&u).unwrap();
    assert_eq!(wire["last_turn"]["usage"]["precision"], "approximate");
    assert_eq!(wire["session"]["approximate"]["turns"], 1);
}

/// An idle that counts is the turn's number; the root's calls are not added
/// to it and leave no mark.
#[test]
fn an_idle_with_a_count_discards_the_root_sum() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    call(&store, "s", 4, ROOT, Some("t1"), 3000);
    end(&store, "s", "t1", 5, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).tokens.total_tokens, 43093);
    assert_eq!(last(&u).precision, Precision::Exact);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(u.session.approximate, None);
    let wire = serde_json::to_value(&u).unwrap();
    assert!(wire["last_turn"]["usage"].get("precision").is_none());
}

/// An idle that carried a summary which does not count (an invalid
/// `usage`) leaves the turn unknown, as on #531: the calls never stand in
/// for a number the adapter gave.
#[test]
fn an_idle_with_an_invalid_summary_stays_unknown() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    idle(
        &store,
        "s",
        4,
        "t1",
        json!({"usage":{"totalTokens":1,"inputTokens":5,"outputTokens":5}}),
    );
    end(&store, "s", "t1", 5, None, TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.last_turn.as_ref().unwrap().usage, None);
    assert_eq!(u.session.tokens, None);
    assert_eq!(u.session.approximate, None);
    assert!(u.session.partial);
}

/// A quota whose `token_count` is null is what Codex reports before its
/// first model call: no summary, so a cancelled turn with calls is
/// approximate, not unknown.
#[test]
fn a_null_token_count_is_no_summary() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    idle(
        &store,
        "s",
        4,
        "t1",
        json!({"usage":null,"_meta":{"quota":{"token_count":null,"model_usage":[]}}}),
    );
    end(&store, "s", "t1", 5, None, TurnOutcome::Cancelled);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).tokens.total_tokens, 5000);
    assert_eq!(last(&u).precision, Precision::Approximate);
    assert_eq!(last(&u).subagents, None);
    assert_eq!(u.last_turn.as_ref().unwrap().outcome, "cancelled");
}

/// A root call with no open turn belongs to no turn: it is not in the next
/// turn's approximation, nor pending.
#[test]
fn a_root_call_between_turns_counts_nowhere() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    call(&store, "s", 2, ROOT, None, 7000);
    start(&store, "s", "t1", 3);
    call(&store, "s", 4, ROOT, Some("t1"), 5000);
    end(&store, "s", "t1", 5, None, TurnOutcome::Cancelled);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).tokens.total_tokens, 5000);
    assert_eq!(u.session.subagents, None);
    assert!(u.session.reports_calls);
}

/// The host's real `turn_ended` reaches the collector after the detach
/// (its outbox is durable): the exact count replaces the approximate one,
/// once, and the totals are the sum of the rows again.
#[test]
fn a_late_exact_count_replaces_the_approximate_one_once() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    call(&store, "s", 4, "sub", Some("t1"), 2000);
    detach(&store, "s", 5);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).precision, Precision::Approximate);
    let late = SessionBody::TurnEnded {
        turn_id: "t1".into(),
        outcome: TurnOutcome::Completed,
        stop_reason: None,
        error: None,
        usage: Some(codex_turn()),
    };
    store.ingest("s", 6, &late).unwrap();
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).tokens.total_tokens, 43093);
    assert_eq!(last(&u).precision, Precision::Exact);
    assert_eq!(last(&u).models.len(), 1);
    // The turn's subagents stay named on it, and apart in the session.
    assert_eq!(last(&u).subagents.as_ref().unwrap().tokens.total_tokens, 2000);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(u.session.models[0].tokens.total_tokens, 43093);
    assert_eq!((u.session.turns, u.session.reported_turns), (1, 1));
    assert_eq!(u.session.approximate, None);
    assert_eq!(
        u.session
            .subagents
            .as_ref()
            .unwrap()
            .apart
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        2000
    );
    assert!(!u.session.partial);
    store.ingest("s", 7, &late).unwrap();
    assert_eq!(store.session_usage("s").unwrap().unwrap().session, u.session);
    // Never the reverse: an approximate count does not touch an exact one.
    assert_eq!(
        last(&store.session_usage("s").unwrap().unwrap()).precision,
        Precision::Exact
    );
}

/// The approximate turn's subagents were apart by construction (the
/// root's calls hold no child's). A late exact count has its own shape:
/// with Claude's, whose model rows hold the subagents, the turn's calls are
/// within, and the session's buckets move with them, the sum unchanged.
/// Calls carried from between turns stay unknown: the shape cannot tell.
#[test]
fn a_late_exact_count_moves_the_turns_subagents_to_the_bucket_its_shape_says() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 5000);
    call(&store, "s", 4, "sub", Some("t1"), 2000);
    detach(&store, "s", 5);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).subagents.as_ref().unwrap().counted, SubagentCounted::Apart);
    assert_eq!(bucket(&u, |b| &b.apart), Some((1, 2000)));
    store.ingest("s", 6, &late("t1", claude_turn())).unwrap();
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = last(&u).subagents.as_ref().unwrap();
    assert_eq!(
        (turn.counted, turn.calls, turn.tokens.total_tokens),
        (SubagentCounted::Within, 1, 2000)
    );
    assert_eq!(bucket(&u, |b| &b.apart), None);
    assert_eq!(bucket(&u, |b| &b.within), Some((1, 2000)));
    let all = u.session.subagents.as_ref().unwrap();
    assert_eq!((all.calls, all.turns, all.tokens.total_tokens), (1, 1, 2000));
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 10_000);
    // Once: the same count again moves nothing.
    store.ingest("s", 7, &late("t1", claude_turn())).unwrap();
    assert_eq!(store.session_usage("s").unwrap().unwrap().session, u.session);

    // Carried calls: a child's call between turns, taken by the next turn
    // to end, is unknown and stays so under the late exact count.
    seed(&store, "c", "hat");
    call(&store, "c", 2, "sub", None, 700);
    start(&store, "c", "c1", 3);
    call(&store, "c", 4, ROOT, Some("c1"), 5000);
    detach(&store, "c", 5);
    let u = store.session_usage("c").unwrap().unwrap();
    assert_eq!(last(&u).subagents.as_ref().unwrap().counted, SubagentCounted::Unknown);
    store.ingest("c", 6, &late("c1", claude_turn())).unwrap();
    let u = store.session_usage("c").unwrap().unwrap();
    assert_eq!(last(&u).precision, Precision::Exact);
    assert_eq!(last(&u).subagents.as_ref().unwrap().counted, SubagentCounted::Unknown);
    assert_eq!(bucket(&u, |b| &b.unknown), Some((1, 700)));
    assert_eq!(bucket(&u, |b| &b.within), None);
}

/// A late exact count whose rebuild would come out below the stored
/// total less the approximate count plus the exact one (a row was lost in
/// between) is refused whole: the row keeps its approximate count and the
/// totals stay, the two never apart.
#[test]
fn a_late_exact_count_is_refused_with_its_row_when_the_rebuild_would_lose_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), 9000);
    end(&store, "s", "t1", 4, None, TurnOutcome::Cancelled);
    start(&store, "s", "t2", 5);
    end(&store, "s", "t2", 6, Some(codex_turn()), TurnOutcome::Completed);
    let before = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!(before.approximate.as_ref().unwrap().turns, 1);
    assert_eq!(before.tokens.as_ref().unwrap().total_tokens, 9000 + 43093);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("UPDATE turns SET usage=NULL WHERE turn_id='t2'", [])
        .unwrap();
    store
        .ingest(
            "s",
            7,
            &SessionBody::TurnEnded {
                turn_id: "t1".into(),
                outcome: TurnOutcome::Completed,
                stop_reason: None,
                error: None,
                usage: Some(codex_turn()),
            },
        )
        .unwrap();
    let row: String = conn
        .query_row("SELECT usage FROM turns WHERE turn_id='t1'", [], |r| r.get(0))
        .unwrap();
    let row: TurnUsage = serde_json::from_str(&row).unwrap();
    assert_eq!((row.precision, row.tokens.total_tokens), (Precision::Approximate, 9000));
    assert_eq!(store.session_usage("s").unwrap().unwrap().session, before);
}

/// An update that names no session is neither the root's nor a child's
/// (the recount's rule): it is staged nowhere, as a count or as a
/// summary. A root call with its `sessionId` still makes the turn.
#[test]
fn an_update_without_a_session_id_is_nobodys() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    let nameless = |seq: u64, update: Value| {
        store
            .ingest(
                "s",
                seq,
                &SessionBody::AcpUpdate {
                    indexed: Indexed {
                        turn_id: Some("t1".into()),
                        ..Default::default()
                    },
                    payload: json!({"update":update}),
                },
            )
            .unwrap();
    };
    nameless(
        3,
        json!({"sessionUpdate":"token_usage","usage":{"totalTokens":9000,"inputTokens":8900,"outputTokens":100}}),
    );
    nameless(
        4,
        json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","_meta":{"quota":{"token_count":{"totalTokens":77,"inputTokens":70,"outputTokens":7}}}}),
    );
    call(&store, "s", 5, ROOT, Some("t1"), 5000);
    detach(&store, "s", 6);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(
        (last(&u).precision, last(&u).tokens.total_tokens),
        (Precision::Approximate, 5000)
    );
    assert_eq!(u.session.subagents, None);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 5000);
}

/// The totals keep at most 32 model rows, the first 32 the live path saw.
/// A rebuild sums the rows in `usage_at` order, so a row with an earlier
/// `usage_at` than its arrival would push a stored model out: such a
/// rebuild is refused with its reason and the totals stand. A late exact
/// count keeps its row's `usage_at`, so the order the next rebuild sees is
/// the order the live path saw.
#[test]
fn a_rebuild_that_would_lose_a_stored_model_is_refused_and_a_replacement_keeps_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    let raw = rusqlite::Connection::open(&db).unwrap();
    seed(&store, "s", "hat");
    let model_turn = |i: usize| {
        let mut turn = codex_turn();
        turn.models[0].model = format!("model-{i:02}");
        turn
    };
    for i in 0..33 {
        let id = format!("t{i}");
        start(&store, "s", &id, 2 + 2 * i as u64);
        end(
            &store,
            "s",
            &id,
            3 + 2 * i as u64,
            Some(model_turn(i)),
            TurnOutcome::Completed,
        );
    }
    let before = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!(before.models.len(), 32);
    assert!(before.models.iter().any(|m| m.model == "model-31"));
    assert!(
        !before.models.iter().any(|m| m.model == "model-32"),
        "the 33rd was dropped live"
    );
    assert!(
        store.recompute_usage_totals("s").unwrap().applied,
        "the same order: the same 32"
    );
    raw.execute(
        "UPDATE turns SET usage_at='2000-01-01T00:00:00Z' WHERE turn_id='t32'",
        [],
    )
    .unwrap();
    let rebuilt = store.recompute_usage_totals("s").unwrap();
    assert!(!rebuilt.applied);
    assert!(rebuilt.reason.unwrap().contains("model"), "{rebuilt:?}");
    assert_eq!(store.session_usage("s").unwrap().unwrap().session, before);

    // A late exact count keeps the row's usage_at. The rows are in the
    // live order again, the late turn last, so the rebuild loses nothing.
    raw.execute(
        "UPDATE turns SET usage_at='2029-01-01T00:00:00Z' WHERE turn_id='t32'",
        [],
    )
    .unwrap();
    start(&store, "s", "late", 100);
    call(&store, "s", 101, ROOT, Some("late"), 5000);
    end(&store, "s", "late", 102, None, TurnOutcome::Cancelled);
    let at = |raw: &rusqlite::Connection| -> String {
        raw.query_row("SELECT usage_at FROM turns WHERE turn_id='late'", [], |r| r.get(0))
            .unwrap()
    };
    let first = at(&raw);
    raw.execute(
        "UPDATE turns SET usage_at='2030-01-01T00:00:00Z' WHERE turn_id='late'",
        [],
    )
    .unwrap();
    store.ingest("s", 103, &late("late", model_turn(31))).unwrap();
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(last(&u).precision, Precision::Exact);
    assert_eq!(
        at(&raw),
        "2030-01-01T00:00:00Z",
        "the replacement kept the row's place (first was {first})"
    );
}

/// A stored total above the sum of the rows (old turns, a saturation) is
/// never lowered: the rebuild stands aside.
#[test]
fn recompute_never_lowers_the_stored_totals() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.tokens.total_tokens',1000000) WHERE id='s'",
        [],
    )
    .unwrap();
    let rebuilt = store.recompute_usage_totals("s").unwrap();
    assert!(!rebuilt.applied);
    assert!(rebuilt.reason.unwrap().contains("exceed"));
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 1_000_000);
    // Fewer rows than reported turns is a loss too.
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.reported_turns',2) WHERE id='s'",
        [],
    )
    .unwrap();
    assert!(!store.recompute_usage_totals("s").unwrap().applied);
}

/// What the rebuild does not compute it carries over: the subagent
/// buckets, `reports_calls`, a `partial` that was true, the staging.
#[test]
fn recompute_keeps_subagents_reports_calls_and_partial() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, "sub", Some("t1"), 2000);
    end(&store, "s", "t1", 4, Some(codex_turn()), TurnOutcome::Completed);
    call(&store, "s", 5, "sub", None, 700);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.partial',json('true')) WHERE id='s'",
        [],
    )
    .unwrap();
    let before = store.session_usage("s").unwrap().unwrap().session;
    assert!(store.recompute_usage_totals("s").unwrap().applied);
    let after = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!(after, before);
    assert!(after.partial && after.reports_calls);
    assert_eq!(
        after
            .subagents
            .as_ref()
            .unwrap()
            .pending
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        700
    );
    assert_eq!(
        after
            .subagents
            .as_ref()
            .unwrap()
            .apart
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        2000
    );
}

/// The family sums its members' approximate turns beside their tokens.
#[test]
fn approximate_turns_count_in_the_family() {
    use hennery_kernel::hosts::Hosts;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let hosts = Hosts::open(&db).unwrap();
    let hat = hosts.default_hat_for_new_hosts().unwrap();
    let store = Store::open(&db).unwrap();
    seed(&store, "root", &hat);
    store
        .create_session("child", "host", "codex", "/tmp", &hat, None)
        .unwrap();
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute("INSERT INTO session_families(owner_id,child_id,parent_id,root_id,hat_id,created_event_id) VALUES (?1,'child','root','root',?2,1)",rusqlite::params![store.owner_id(),hat]).unwrap();
    store
        .ingest("child", 1, &SessionBody::session_started("r", ROOT))
        .unwrap();
    start(&store, "root", "t1", 2);
    end(&store, "root", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    start(&store, "child", "c1", 2);
    call(&store, "child", 3, ROOT, Some("c1"), 4000);
    end(&store, "child", "c1", 4, None, TurnOutcome::Cancelled);
    let u = store.session_usage("root").unwrap().unwrap();
    assert_eq!(u.family.sessions, 2);
    assert_eq!(u.family.totals.tokens.as_ref().unwrap().total_tokens, 43093 + 4000);
    let approximate = u.family.totals.approximate.as_ref().unwrap();
    assert_eq!((approximate.turns, approximate.tokens.total_tokens), (1, 4000));
    assert_eq!(u.session.approximate, None);
    assert!(!u.family.totals.partial);
}

/// The rebuild keeps what the Grok branch stores beside the rows: the
/// wakes (their count, and their tokens and models added back from
/// `wake_sum`), the turns the runtime reported as incomplete, the summed
/// prices and that one was missing; and a stored total above the rows and
/// the wakes together is never lowered, with all of that left as it was.
#[test]
fn recompute_keeps_wakes_incomplete_and_cost_sums_and_never_lowers_them() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    start(&store, "s", "t2", 4);
    let grok = Box::new(TurnUsage {
        source: "grok".into(),
        precision: Precision::Incomplete,
        cost: Some(TurnCost {
            amount: 0.5,
            currency: "USD".into(),
            partial: false,
        }),
        ..*codex_turn()
    });
    end(&store, "s", "t2", 5, Some(grok), TurnOutcome::Completed);
    let conn = rusqlite::Connection::open(&db).unwrap();
    let wake = json!({"input_tokens":9000,"output_tokens":1000,"total_tokens":10000,"cache_read_tokens":null,"cache_write_tokens":null});
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,
            '$.tokens.total_tokens', 2*43093+10000, '$.wakes', 2, '$.cost_missing', json('true'),
            '$.wake_sum', json(?1)) WHERE id='s'",
        [json!({"tokens": wake, "models": [{"model": "grok-4.7-build", "tokens": wake}]}).to_string()],
    )
    .unwrap();
    let before = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!((before.wakes, before.incomplete.as_ref().unwrap().turns), (2, 1));
    let rebuilt = store.recompute_usage_totals("s").unwrap();
    assert!(rebuilt.applied, "{:?}", rebuilt.reason);
    let after = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!(after.tokens.as_ref().unwrap().total_tokens, 2 * 43093 + 10000);
    assert_eq!(after.wakes, 2);
    let wake_row = after.models.iter().find(|m| m.model == "grok-4.7-build").unwrap();
    assert_eq!(wake_row.tokens.total_tokens, 10000);
    assert_eq!(after.incomplete.as_ref().unwrap().turns, 1);
    assert_eq!(after.incomplete.as_ref().unwrap().tokens.total_tokens, 43093);
    assert!(after.approximate.is_none());
    let cost = after.cost.as_ref().unwrap();
    assert!((cost.amount - 0.5).abs() < 1e-9 && cost.partial, "{cost:?}");
    assert_eq!(after.reported_turns, 2);
    // A stored total above the rows and the wakes: nothing is lowered, and
    // nothing of the above is touched.
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.tokens.total_tokens', 2*43093+10000+1) WHERE id='s'",
        [],
    )
    .unwrap();
    let rebuilt = store.recompute_usage_totals("s").unwrap();
    assert!(!rebuilt.applied);
    let kept = store.session_usage("s").unwrap().unwrap().session;
    assert_eq!(kept.tokens.as_ref().unwrap().total_tokens, 2 * 43093 + 10000 + 1);
    assert_eq!((kept.wakes, kept.incomplete.as_ref().unwrap().turns), (2, 1));
    assert_eq!(kept.cost.as_ref().map(|c| c.amount), Some(0.5));
    assert_eq!(kept.models.len(), after.models.len());
}

/// A field in the stored totals this collector does not know (a newer
/// collector's, after a downgrade) survives a live update of the row: the
/// row is read and written whole, never trimmed to the known fields.
#[test]
fn an_unknown_field_of_the_stored_totals_survives_a_live_update() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s", "hat");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE sessions SET usage_totals=json_set(usage_totals,'$.from_the_future',json('{\"a\":1}')) WHERE id='s'",
        [],
    )
    .unwrap();
    start(&store, "s", "t2", 4);
    call(&store, "s", 5, "sub", Some("t2"), 2000);
    end(&store, "s", "t2", 6, Some(codex_turn()), TurnOutcome::Completed);
    assert!(store.recompute_usage_totals("s").unwrap().applied);
    let raw: String = conn
        .query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
        .unwrap();
    let json: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(json["from_the_future"], json!({"a":1}), "{raw}");
    assert_eq!(json["tokens"]["total_tokens"], 2 * 43093);
}
