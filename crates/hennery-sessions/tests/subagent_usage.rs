//! A turn's native subagents, counted from the `token_usage` updates on their
//! own ACP v2 sessions (codex-acp 2.18.0, claude-agent-acp 0.120.1), apart
//! from the turn's count and never twice (subagent usage design, 2026-12-26).
use hennery_proto::{
    frames::{Indexed, SessionBody, TurnOutcome},
    usage::*,
};
use hennery_sessions::store::Store;
use serde_json::{Value, json};
use std::sync::Arc;

const ROOT: &str = "agent-id";

fn seed_agent(store: &Store, id: &str, hat: &str, agent: &str) {
    store.create_session(id, "host", agent, "/tmp", hat, None).unwrap();
    store
        .ingest(id, 1, &SessionBody::session_started("start", ROOT))
        .unwrap();
}
fn seed(store: &Store, id: &str) {
    seed_agent(store, id, "hat", "codex");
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
/// A `token_usage` on `session` as the host forwards it: stamped with the
/// turn open on the actor when it arrived, or none between turns.
fn call(store: &Store, id: &str, seq: u64, session: &str, turn: Option<&str>, usage: Value) {
    call_with(store, id, seq, session, turn, usage, false);
}
fn call_with(store: &Store, id: &str, seq: u64, session: &str, turn: Option<&str>, usage: Value, early: bool) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::AcpUpdate {
                indexed: Indexed {
                    turn_id: turn.map(str::to_string),
                    early,
                    ..Default::default()
                },
                payload: json!({"sessionId":session,"update":{"sessionUpdate":"token_usage","usage":usage}}),
            },
        )
        .unwrap();
}
/// codex-acp 2.18.0: a subagent's call on its own session, the cache inside
/// `inputTokens`, no `model`.
fn codex_call(total: u64) -> Value {
    json!({"totalTokens":total,"inputTokens":total - 100,"cachedReadTokens":0,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0})
}
/// claude-agent-acp 0.120.1: the same with `model`.
fn claude_call(total: u64) -> Value {
    json!({"model":"claude-opus-4-5-20251101","totalTokens":total,"inputTokens":total - 100,"outputTokens":100,"cachedReadTokens":1000,"cachedWriteTokens":200})
}
fn tokens(total: u64) -> TokenUsage {
    TokenUsage {
        input_tokens: total - 100,
        output_tokens: 100,
        total_tokens: total,
        cache_read_tokens: Some(0),
        cache_write_tokens: Some(0),
    }
}
/// The turn as the host reads a codex-acp 2.18.0 idle: `token_count` and
/// one `model_usage` row equal to it (the root thread only).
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
        precision: Default::default(),
        cost: None,
    })
}
/// The turn as the host reads a claude-agent-acp idle: `token_count` is the
/// main loop, the `model_usage` rows the increment of `result.modelUsage`,
/// which counts the subagents too (`rows` tokens in total).
fn claude_turn(rows: u64) -> Box<TurnUsage> {
    Box::new(TurnUsage {
        source: "claude".into(),
        tokens: TokenUsage {
            input_tokens: 200,
            output_tokens: 100,
            total_tokens: 1500,
            cache_read_tokens: Some(1000),
            cache_write_tokens: Some(200),
        },
        models: vec![ModelUsage {
            model: "claude-opus-4-5-20251101".into(),
            tokens: TokenUsage {
                input_tokens: rows - 1300,
                output_tokens: 100,
                total_tokens: rows,
                cache_read_tokens: Some(1000),
                cache_write_tokens: Some(200),
            },
        }],
        subagents: None,
        precision: Default::default(),
        cost: None,
    })
}
fn sub(u: &SessionUsage) -> &SubagentTotals {
    u.session.subagents.as_ref().expect("subagent totals")
}

/// Before: the turn is 43 093 and the subagent's 5 000 are nowhere. After:
/// the turn is still 43 093, and its subagents are 5 000 apart, in the turn,
/// the session and the family.
#[test]
fn a_codex_subagent_call_counts_apart_and_leaves_the_turn_count_alone() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, ROOT, Some("t1"), codex_call(43093));
    call(&store, "s", 4, "sub", Some("t1"), codex_call(5000));
    end(&store, "s", "t1", 5, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u.last_turn.as_ref().unwrap().usage.as_ref().unwrap();
    assert_eq!(turn.tokens, codex_turn().tokens);
    assert_eq!(
        turn.subagents,
        Some(SubagentUsage {
            calls: 1,
            tokens: tokens(5000),
            counted: SubagentCounted::Apart,
        })
    );
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(u.session.models.len(), 1);
    assert_eq!((u.session.turns, u.session.reported_turns), (1, 1));
    assert!(u.session.reports_calls);
    let s = sub(&u);
    assert_eq!((s.calls, s.turns, s.tokens.total_tokens), (1, 1, 5000));
    assert_eq!(s.apart.as_ref().unwrap().tokens.total_tokens, 5000);
    assert_eq!((&s.within, &s.unknown, &s.pending), (&None, &None, &None));
    assert_eq!(u.family.totals.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(
        u.family
            .totals
            .subagents
            .as_ref()
            .unwrap()
            .apart
            .as_ref()
            .unwrap()
            .calls,
        1
    );
    // `session_usage` over MCP reads the same totals.
    let wire = serde_json::to_value(&u.session).unwrap();
    assert_eq!(wire["subagents"]["apart"]["tokens"]["total_tokens"], 5000);
    assert_eq!(wire["reports_calls"], true);
}

/// claude-agent-acp 0.120.1 reports a subagent's calls on its session too,
/// and its idle's rows count them (6 500 against a main loop of 1 500): the
/// calls are within the rows, and every number the session had on #531 is
/// the same.
#[test]
fn a_claude_subagent_call_is_within_the_rows_and_the_totals_equal_pr_531() {
    let store = Store::open_in_memory().unwrap();
    for id in ["with", "without"] {
        let turn = format!("{id}-t1");
        seed_agent(&store, id, "hat", "claude");
        start(&store, id, &turn, 2);
        call(&store, id, 3, ROOT, Some(&turn), claude_call(1500));
        if id == "with" {
            call(&store, id, 4, "agent-x", Some(&turn), claude_call(5000));
        }
        end(&store, id, &turn, 5, Some(claude_turn(6500)), TurnOutcome::Completed);
    }
    let with = store.session_usage("with").unwrap().unwrap();
    let without = store.session_usage("without").unwrap().unwrap();
    let turn = with.last_turn.as_ref().unwrap().usage.as_ref().unwrap();
    assert_eq!(turn.subagents.as_ref().unwrap().counted, SubagentCounted::Within);
    assert_eq!(turn.subagents.as_ref().unwrap().tokens.total_tokens, 5000);
    assert_eq!(sub(&with).within.as_ref().unwrap().calls, 1);
    assert_eq!(sub(&with).apart, None);
    let same = |u: &SessionUsage| {
        let mut totals = u.session.clone();
        totals.subagents = None;
        totals.since = None;
        (
            totals,
            u.last_turn.as_ref().unwrap().usage.as_ref().unwrap().tokens.clone(),
        )
    };
    assert_eq!(same(&with), same(&without));
    // 0.120.1 reports the main conversation's calls too: a session without
    // subagents still knows the adapter reports calls, and has none.
    assert!(without.session.reports_calls && without.session.subagents.is_none());
}

/// A background subagent whose task ends after the result: the previous
/// turn's rows already held part of its calls, so the next turn's rows
/// exceed its count by less than the calls. Neither within nor apart.
#[test]
fn rows_exceeding_the_count_by_less_than_the_calls_are_unknown() {
    let store = Store::open_in_memory().unwrap();
    seed_agent(&store, "s", "hat", "claude");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, "agent-x", Some("t1"), claude_call(5000));
    end(&store, "s", "t1", 4, Some(claude_turn(3500)), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u.last_turn.as_ref().unwrap().usage.as_ref().unwrap();
    assert_eq!(turn.subagents.as_ref().unwrap().counted, SubagentCounted::Unknown);
    assert_eq!(sub(&u).unknown.as_ref().unwrap().tokens.total_tokens, 5000);
    assert_eq!((&sub(&u).apart, &sub(&u).within), (&None, &None));
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 1500);
}

/// A call after the idle has no turn: it is pending in the session until
/// the next turn ends, which takes it as carried, so its relation to that
/// turn's rows is unknown even when the rows add up to the count.
#[test]
fn a_call_after_the_idle_is_pending_then_unknown_in_the_next_turn() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    call(&store, "s", 4, "sub", None, codex_call(5000));
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.last_turn.as_ref().unwrap().usage.as_ref().unwrap().subagents, None);
    assert_eq!(sub(&u).pending.as_ref().unwrap().tokens.total_tokens, 5000);
    assert_eq!(
        (sub(&u).calls, sub(&u).turns, sub(&u).tokens.total_tokens),
        (1, 0, 5000)
    );
    assert!(sub(&u).apart.is_none() && sub(&u).unknown.is_none());
    start(&store, "s", "t2", 5);
    call(&store, "s", 6, "sub", Some("t2"), codex_call(2000));
    end(&store, "s", "t2", 7, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u
        .last_turn
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .subagents
        .as_ref()
        .unwrap();
    assert_eq!(
        (turn.calls, turn.tokens.total_tokens, turn.counted),
        (2, 7000, SubagentCounted::Unknown)
    );
    assert_eq!(sub(&u).pending, None);
    assert_eq!(
        (sub(&u).calls, sub(&u).turns, sub(&u).tokens.total_tokens),
        (2, 1, 7000)
    );
    assert_eq!(sub(&u).unknown.as_ref().unwrap().calls, 2);
    // A call during a turn that has not ended is visible as pending too.
    start(&store, "s", "t3", 8);
    call(&store, "s", 9, "sub", Some("t3"), codex_call(300));
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(sub(&u).pending.as_ref().unwrap().tokens.total_tokens, 300);
    assert_eq!(sub(&u).tokens.total_tokens, 7300);
}

/// A turn without a count (cancelled before Codex's first model call, an
/// error) has no `TurnUsage` to carry its subagents: they stay in the
/// session as unknown, visible, not lost.
#[test]
fn a_turn_without_a_count_keeps_its_subagents_in_the_session_as_unknown() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, "sub", Some("t1"), codex_call(5000));
    end(&store, "s", "t1", 4, None, TurnOutcome::Cancelled);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.last_turn.as_ref().unwrap().usage, None);
    assert_eq!(u.session.tokens, None);
    assert_eq!(sub(&u).unknown.as_ref().unwrap().tokens.total_tokens, 5000);
    assert_eq!((sub(&u).turns, sub(&u).pending.is_none()), (1, true));
}

/// claude-agent-acp 0.119.2 sends no `token_usage`: the session does not
/// report calls and names no subagents. Grok (ACP v1) is the same, and its
/// wire shape has no `subagents` key at all.
#[test]
fn a_0_119_2_turn_reports_no_calls_and_grok_is_unchanged() {
    let store = Store::open_in_memory().unwrap();
    seed_agent(&store, "claude", "hat", "claude");
    start(&store, "claude", "claude-t1", 2);
    end(
        &store,
        "claude",
        "claude-t1",
        3,
        Some(claude_turn(1500)),
        TurnOutcome::Completed,
    );
    seed_agent(&store, "grok", "hat", "grok");
    start(&store, "grok", "grok-t1", 2);
    end(
        &store,
        "grok",
        "grok-t1",
        3,
        Some(Box::new(TurnUsage {
            source: "acp".into(),
            tokens: tokens(700),
            models: vec![],
            subagents: None,
            precision: Default::default(),
            cost: None,
        })),
        TurnOutcome::Completed,
    );
    for id in ["claude", "grok"] {
        let u = store.session_usage(id).unwrap().unwrap();
        assert!(!u.session.reports_calls, "{id}");
        assert_eq!(u.session.subagents, None, "{id}");
        assert_eq!(u.last_turn.as_ref().unwrap().usage.as_ref().unwrap().subagents, None);
        let wire = serde_json::to_value(&u).unwrap();
        assert!(wire["session"].get("subagents").is_none(), "{id}");
        assert!(wire["last_turn"]["usage"].get("subagents").is_none(), "{id}");
        assert_eq!(wire["session"]["reports_calls"], false);
    }
    assert_eq!(
        store
            .session_usage("grok")
            .unwrap()
            .unwrap()
            .session
            .tokens
            .unwrap()
            .total_tokens,
        700
    );
}

/// A call whose counts do not fit is dropped, not stored as zero; a call
/// on the root session sets `reports_calls` once and adds nothing to the
/// subagents: it is staged as the turn's own call (turns without a
/// summary, 2026-12-27), and gone once the idle counts the turn.
#[test]
fn malformed_and_root_calls_add_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    let raw = rusqlite::Connection::open(&db).unwrap();
    let totals = || -> Option<String> {
        raw.query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(totals(), None);
    call(&store, "s", 3, ROOT, Some("t1"), codex_call(43093));
    let first_root = totals().expect("reports_calls written");
    call(&store, "s", 4, ROOT, Some("t1"), codex_call(43093));
    let after_root = totals().expect("the root's calls staged");
    assert_ne!(after_root, first_root, "the second root call is staged too");
    let staged: Value = serde_json::from_str(&after_root).unwrap();
    assert_eq!(staged["staging"]["turn"]["root"]["calls"], 2);
    assert_eq!(staged["staging"]["turn"]["sum"]["calls"], 0);
    assert!(staged.get("subagents").is_none());
    for bad in [
        json!({"totalTokens":5001,"inputTokens":4900,"outputTokens":100}),
        json!({"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":4901,"outputTokens":100}),
        json!({"totalTokens":0,"inputTokens":0,"outputTokens":0}),
        json!({"totalTokens":"5000","inputTokens":4900,"outputTokens":100}),
        json!(null),
    ] {
        call(&store, "s", 10 + bad.to_string().len() as u64, "sub", Some("t1"), bad);
    }
    assert_eq!(
        totals().as_deref(),
        Some(after_root.as_str()),
        "malformed calls write nothing"
    );
    end(&store, "s", "t1", 100, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    assert!(u.session.reports_calls);
    assert_eq!(u.session.subagents, None);
    assert_eq!(u.last_turn.as_ref().unwrap().usage.as_ref().unwrap().subagents, None);
    // The idle counted the turn: the root's staged calls are gone, not added.
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(u.session.approximate, None);
    let settled: Value = serde_json::from_str(&totals().unwrap()).unwrap();
    assert!(settled.get("staging").is_none(), "{settled}");
}

/// A late duplicate `turn_ended` for an ended turn moves nothing: the open
/// turn's staged sum and the pending calls wait for their own turn's end.
#[test]
fn a_late_duplicate_turn_end_moves_no_staging() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(codex_turn()), TurnOutcome::Completed);
    call(&store, "s", 4, "sub", None, codex_call(1000));
    start(&store, "s", "t2", 5);
    call(&store, "s", 6, "sub", Some("t2"), codex_call(5000));
    // The duplicate: stored, not applied, nothing moves.
    end(&store, "s", "t1", 7, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!(u.session.reported_turns, 1);
    assert_eq!(sub(&u).pending.as_ref().unwrap().tokens.total_tokens, 6000);
    assert_eq!((sub(&u).turns, &sub(&u).apart, &sub(&u).unknown), (0, &None, &None));
    end(&store, "s", "t2", 8, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u
        .last_turn
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .subagents
        .as_ref()
        .unwrap();
    assert_eq!(
        (turn.calls, turn.tokens.total_tokens, turn.counted),
        (2, 6000, SubagentCounted::Unknown)
    );
    assert_eq!(sub(&u).pending, None);
}

/// Replayed history (`early`) and a duplicate frame after a reconnect add
/// nothing.
#[test]
fn early_replayed_calls_and_duplicate_seqs_add_nothing() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    call_with(&store, "s", 3, "sub", Some("t1"), codex_call(9000), true);
    call(&store, "s", 4, "sub", Some("t1"), codex_call(5000));
    call(&store, "s", 4, "sub", Some("t1"), codex_call(5000));
    end(&store, "s", "t1", 5, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    assert_eq!((sub(&u).calls, sub(&u).tokens.total_tokens), (1, 5000));
    assert!(u.session.reports_calls);
}

/// The staged sum is in the database: a collector restarted in the middle
/// of a turn ends it with the full sum.
#[test]
fn a_restart_mid_turn_keeps_the_staged_sum() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, "sub", Some("t1"), codex_call(5000));
    call(&store, "s", 4, "sub", None, codex_call(1000));
    drop(store);
    let store = Store::open(&db).unwrap();
    assert_eq!(
        sub(&store.session_usage("s").unwrap().unwrap())
            .pending
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        6000
    );
    call(&store, "s", 5, "sub", Some("t1"), codex_call(2000));
    end(&store, "s", "t1", 6, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u
        .last_turn
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .subagents
        .as_ref()
        .unwrap();
    assert_eq!((turn.calls, turn.tokens.total_tokens), (3, 8000));
    // Carried from between turns: unknown, not apart.
    assert_eq!(turn.counted, SubagentCounted::Unknown);
    assert_eq!(sub(&u).pending, None);
}

/// Two threads ingesting the calls of one turn sum exactly: the store
/// serialises facts, and each call is one read and one write of the row.
#[test]
fn two_threads_ingesting_calls_sum_exactly() {
    let store = Arc::new(Store::open_in_memory().unwrap());
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    let threads: Vec<_> = [100u64, 200]
        .into_iter()
        .map(|base| {
            let store = store.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    call(&store, "s", base + i, "sub", Some("t1"), codex_call(200));
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    end(&store, "s", "t1", 300, Some(codex_turn()), TurnOutcome::Completed);
    let u = store.session_usage("s").unwrap().unwrap();
    let turn = u
        .last_turn
        .as_ref()
        .unwrap()
        .usage
        .as_ref()
        .unwrap()
        .subagents
        .as_ref()
        .unwrap();
    assert_eq!(
        (turn.calls, turn.tokens.total_tokens, turn.counted),
        (100, 20_000, SubagentCounted::Apart)
    );
    assert_eq!(sub(&u).apart.as_ref().unwrap().tokens.total_tokens, 20_000);
}

/// A Hennery child session is a family member, not an adapter subagent: its
/// turns count in the family's tokens and its subagents in the family's
/// subagents, and the parent's `apart` enters neither the parent's nor the
/// family's token total.
#[test]
fn family_sums_members_subagents_and_keeps_hennery_children_apart() {
    use hennery_kernel::hosts::Hosts;
    use rusqlite::params;
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let hosts = Hosts::open(&db).unwrap();
    let hat = hosts.default_hat_for_new_hosts().unwrap();
    let store = Store::open(&db).unwrap();
    seed_agent(&store, "parent", &hat, "codex");
    store
        .create_session("child", "host", "codex", "/tmp", &hat, None)
        .unwrap();
    let raw = rusqlite::Connection::open(&db).unwrap();
    raw.execute("INSERT INTO session_families(owner_id,child_id,parent_id,root_id,hat_id,created_event_id) VALUES (?1,'child','parent','parent',?2,1)",params![store.owner_id(),hat]).unwrap();
    store
        .ingest("child", 1, &SessionBody::session_started("r", "child-root"))
        .unwrap();
    start(&store, "parent", "p", 2);
    call(&store, "parent", 3, "sub", Some("p"), codex_call(5000));
    end(&store, "parent", "p", 4, Some(codex_turn()), TurnOutcome::Completed);
    start(&store, "child", "c", 2);
    call(&store, "child", 3, "child-sub", Some("c"), codex_call(700));
    end(&store, "child", "c", 4, Some(codex_turn()), TurnOutcome::Completed);
    let p = store.session_usage("parent").unwrap().unwrap();
    assert_eq!(p.session.tokens.as_ref().unwrap().total_tokens, 43093);
    assert_eq!(p.family.sessions, 2);
    assert_eq!(p.family.totals.tokens.as_ref().unwrap().total_tokens, 2 * 43093);
    let f = p.family.totals.subagents.as_ref().unwrap();
    assert_eq!((f.calls, f.turns, f.tokens.total_tokens), (2, 2, 5700));
    assert_eq!(f.apart.as_ref().unwrap().tokens.total_tokens, 5700);
    // The child's own view: the family is the same, its session only its own.
    let c = store.session_usage("child").unwrap().unwrap();
    assert_eq!(sub(&c).tokens.total_tokens, 700);
    assert_eq!(c.family.totals.subagents.as_ref().unwrap().tokens.total_tokens, 5700);
}

/// Deleting the session scrubs the staged sums with the rest of its usage.
#[test]
fn session_deletion_scrubs_staging() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    seed(&store, "s");
    start(&store, "s", "t1", 2);
    call(&store, "s", 3, "sub", Some("t1"), codex_call(5000));
    store
        .ingest(
            "s",
            4,
            &SessionBody::SessionParked {
                reason: hennery_proto::frames::ParkReason::Idle,
            },
        )
        .unwrap();
    store
        .delete_session(
            "s",
            Some(&hennery_sessions::store::Unattached {
                lifecycle: "parked".into(),
                presumed_parked: false,
            }),
        )
        .unwrap();
    assert!(store.session_usage("s").unwrap().is_none());
    let raw = rusqlite::Connection::open(&db).unwrap();
    let totals: Option<String> = raw
        .query_row("SELECT usage_totals FROM sessions WHERE id='s'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(totals, None);
}
