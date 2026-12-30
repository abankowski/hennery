//! A Grok session's turns, its background subagents' runs and its wakes, as
//! the host projects them (Grok usage design 2026-12-27): the turn's count
//! holds the subagents that ended in it, a run between turns is apart, a
//! wake is the root's own work, and the runtime's prices add up.
use hennery_proto::{
    frames::{Indexed, SessionBody, TurnOutcome},
    usage::*,
};
use hennery_sessions::store::Store;
use serde_json::{Value, json};

const ROOT: &str = "grok-root";
const CHILD: &str = "grok-child";

fn seed(store: &Store, id: &str, agent: &str) {
    store.create_session(id, "host", agent, "/tmp", "hat", None).unwrap();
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
fn end(store: &Store, id: &str, turn: &str, seq: u64, usage: Option<Box<TurnUsage>>) {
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
}
/// A `grok_background_tasks` update as the host projects it, stamped with
/// the turn open on the actor when it arrived.
fn rows(store: &Store, id: &str, seq: u64, session: &str, turn: Option<&str>, replay: bool, tasks: Vec<Value>) {
    store
        .ingest(
            id,
            seq,
            &SessionBody::AcpUpdate {
                indexed: Indexed {
                    turn_id: turn.map(str::to_string),
                    ..Default::default()
                },
                payload: json!({"sessionId":session,"update":{"sessionUpdate":"grok_background_tasks","full":false,"replay":replay,"tasks":tasks}}),
            },
        )
        .unwrap();
}
fn spawned(turn: Option<&str>) -> (Option<String>, Vec<Value>) {
    (
        turn.map(str::to_string),
        vec![json!({"id":CHILD,"kind":"subagent","title":"Find the callers","status":"running"})],
    )
}
fn tokens(input: u64, output: u64, cache: u64) -> TokenUsage {
    TokenUsage {
        input_tokens: input,
        output_tokens: output,
        total_tokens: input + output + cache,
        cache_read_tokens: Some(cache),
        cache_write_tokens: Some(0),
    }
}
/// The live probe's subagent: 23 492 input (13 312 cached), 226 output,
/// two calls, 0.028372 USD.
fn child_run(cost: Option<f64>) -> RunUsage {
    RunUsage {
        tokens: tokens(10_180, 226, 13_312),
        models: vec![ModelUsage {
            model: "grok-4.7-build".into(),
            tokens: tokens(10_180, 226, 13_312),
        }],
        calls: 2,
        cost: cost.map(|amount| TurnCost {
            amount,
            currency: "USD".into(),
            partial: false,
        }),
        precision: Precision::Exact,
    }
}
fn usage_row(kind: &str, status: &str, run: &RunUsage) -> Value {
    json!({"id":CHILD,"kind":kind,"status":status,"usage":serde_json::to_value(run).unwrap()})
}
/// The live probe's first turn: 71 730 input (60 928 cached), 406 output,
/// one model row equal to it, 0.054504 USD.
fn grok_turn(precision: Precision, cost: Option<f64>) -> Box<TurnUsage> {
    Box::new(TurnUsage {
        source: "grok".into(),
        tokens: tokens(10_802, 406, 60_928),
        models: vec![ModelUsage {
            model: "grok-4.7-build".into(),
            tokens: tokens(10_802, 406, 60_928),
        }],
        subagents: None,
        precision,
        cost: cost.map(|amount| TurnCost {
            amount,
            currency: "USD".into(),
            partial: false,
        }),
    })
}
fn usage(store: &Store, id: &str) -> SessionUsage {
    store.session_usage(id).unwrap().unwrap()
}
fn last_subagents(u: &SessionUsage) -> Option<&SubagentUsage> {
    u.last_turn.as_ref()?.usage.as_ref()?.subagents.as_ref()
}

/// Spawned and run inside the turn: the turn's `_meta.usage` holds it, so
/// it is within, and the session total is the turn's count alone.
#[test]
fn a_grok_subagent_in_its_turn_is_within_and_the_turn_total_stands() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let (turn, tasks) = spawned(Some("t1"));
    rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
    rows(
        &store,
        "s",
        4,
        CHILD,
        Some("t1"),
        false,
        vec![usage_row("subagent", "running", &child_run(Some(0.028_372)))],
    );
    rows(
        &store,
        "s",
        5,
        ROOT,
        Some("t1"),
        false,
        vec![json!({"id":CHILD,"kind":"subagent","status":"succeeded"})],
    );
    end(&store, "s", "t1", 6, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    let u = usage(&store, "s");
    let sub = last_subagents(&u).expect("the turn names its subagent");
    assert_eq!(
        (sub.calls, sub.tokens.total_tokens, sub.counted),
        (2, 23_718, SubagentCounted::Within)
    );
    assert_eq!(
        u.session.tokens.as_ref().unwrap().total_tokens,
        72_136,
        "the count stands"
    );
    assert_eq!(u.session.models.len(), 1);
    assert_eq!(u.session.models[0].tokens.total_tokens, 72_136);
    let totals = u.session.subagents.as_ref().unwrap();
    assert_eq!((totals.calls, totals.turns, totals.tokens.total_tokens), (2, 1, 23_718));
    assert_eq!(totals.within.as_ref().unwrap().tokens.total_tokens, 23_718);
    assert!(totals.apart.is_none() && totals.unknown.is_none() && totals.pending.is_none());
    assert!(!u.session.reports_calls, "Grok reports no calls one by one");
    assert!(!u.session.partial);
    let cost = u.session.cost.as_ref().unwrap();
    assert!(
        (cost.amount - 0.054_504).abs() < 1e-9,
        "the turn's price holds the subagent's: {}",
        cost.amount
    );
    assert_eq!(cost.currency, "USD");
    assert!(!cost.partial);
    assert_eq!(u.session.wakes, 0);
    assert_eq!(u.family.totals.wakes, 0);
    assert_eq!(
        u.family
            .totals
            .subagents
            .as_ref()
            .unwrap()
            .within
            .as_ref()
            .unwrap()
            .calls,
        2
    );
}

/// Ended after the turn: no count holds it, so it is apart at once, in no
/// turn, with its own price.
#[test]
fn a_grok_subagent_ending_after_the_turn_is_apart_at_once() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let (turn, tasks) = spawned(Some("t1"));
    rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
    end(&store, "s", "t1", 4, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    let u = usage(&store, "s");
    assert!(last_subagents(&u).is_none());
    assert!(u.session.subagents.is_none());
    rows(
        &store,
        "s",
        5,
        CHILD,
        None,
        false,
        vec![usage_row("subagent", "running", &child_run(Some(0.028_372)))],
    );
    rows(
        &store,
        "s",
        6,
        ROOT,
        None,
        false,
        vec![json!({"id":CHILD,"kind":"subagent","status":"succeeded"})],
    );
    let u = usage(&store, "s");
    assert!(last_subagents(&u).is_none(), "the ended turn is not rewritten");
    let totals = u.session.subagents.as_ref().unwrap();
    assert_eq!((totals.calls, totals.turns, totals.tokens.total_tokens), (2, 0, 23_718));
    assert_eq!(totals.apart.as_ref().unwrap().calls, 2);
    assert!(totals.pending.is_none() && totals.within.is_none() && totals.unknown.is_none());
    assert_eq!(
        u.session.tokens.as_ref().unwrap().total_tokens,
        72_136,
        "apart is not added"
    );
    let cost = u.session.cost.as_ref().unwrap();
    assert!((cost.amount - 0.082_876).abs() < 1e-9, "{}", cost.amount);
    assert!(!cost.partial);
    // The next turn ends with nothing pending: no unknown appears.
    start(&store, "s", "t2", 7);
    end(&store, "s", "t2", 8, Some(grok_turn(Precision::Exact, Some(0.01))));
    let u = usage(&store, "s");
    assert!(last_subagents(&u).is_none());
    assert!(u.session.subagents.as_ref().unwrap().unknown.is_none());
}

/// Spawned in one turn and run in a later one, or run in a turn Grok calls
/// incomplete: the relation is unknown, never within.
#[test]
fn a_grok_subagent_started_earlier_or_an_incomplete_turn_is_unknown() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let (turn, tasks) = spawned(Some("t1"));
    rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
    end(&store, "s", "t1", 4, Some(grok_turn(Precision::Exact, Some(0.05))));
    start(&store, "s", "t2", 5);
    rows(
        &store,
        "s",
        6,
        CHILD,
        Some("t2"),
        false,
        vec![usage_row("subagent", "running", &child_run(Some(0.02)))],
    );
    end(&store, "s", "t2", 7, Some(grok_turn(Precision::Exact, Some(0.05))));
    let u = usage(&store, "s");
    assert_eq!(last_subagents(&u).unwrap().counted, SubagentCounted::Unknown);
    assert_eq!(
        u.session
            .subagents
            .as_ref()
            .unwrap()
            .unknown
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        23_718
    );
    assert!(
        u.session.cost.as_ref().unwrap().partial,
        "its price may or may not be in the turn's"
    );
    // A subagent never announced to this collector is unknown too.
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    rows(
        &store,
        "s",
        3,
        CHILD,
        Some("t1"),
        false,
        vec![usage_row("subagent", "running", &child_run(None))],
    );
    end(&store, "s", "t1", 4, Some(grok_turn(Precision::Exact, Some(0.05))));
    assert_eq!(
        last_subagents(&usage(&store, "s")).unwrap().counted,
        SubagentCounted::Unknown
    );
    // Spawned and run in the turn, but Grok says the count is incomplete.
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let (turn, tasks) = spawned(Some("t1"));
    rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
    rows(
        &store,
        "s",
        4,
        CHILD,
        Some("t1"),
        false,
        vec![usage_row("subagent", "running", &child_run(None))],
    );
    end(&store, "s", "t1", 5, Some(grok_turn(Precision::Incomplete, None)));
    let u = usage(&store, "s");
    assert_eq!(last_subagents(&u).unwrap().counted, SubagentCounted::Unknown);
    assert_eq!(
        u.last_turn.as_ref().unwrap().usage.as_ref().unwrap().precision,
        Precision::Incomplete
    );
    let incomplete = u.session.incomplete.as_ref().expect("the incomplete turn is named");
    assert_eq!((incomplete.turns, incomplete.tokens.total_tokens), (1, 72_136));
    assert_eq!(
        u.session.tokens.as_ref().unwrap().total_tokens,
        72_136,
        "an incomplete turn is a reported turn"
    );
    assert_eq!(u.session.reported_turns, 1);
    assert_eq!(u.family.totals.incomplete.as_ref().unwrap().turns, 1);
    assert!(u.session.cost.is_none(), "no price was given");
}

/// A subagent given up at the host's ceiling (its row `unknown`) whose turn
/// then ends: the host sends its count as the subagent's, under the
/// child's row, and the collector takes it as any subagent's run: apart
/// when it ends between turns, of unknown relation inside a later turn,
/// never in the session's tokens and never as a wake.
#[test]
fn a_grok_subagents_count_after_the_ceiling_is_the_subagents_not_the_roots() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let (turn, tasks) = spawned(Some("t1"));
    rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
    end(&store, "s", "t1", 4, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    // The ceiling: given up between turns.
    rows(
        &store,
        "s",
        5,
        ROOT,
        None,
        false,
        vec![json!({"id":CHILD,"kind":"subagent","status":"unknown"})],
    );
    // Its turn ends late, between turns: apart, priced.
    rows(
        &store,
        "s",
        6,
        CHILD,
        None,
        false,
        vec![usage_row("subagent", "unknown", &child_run(Some(0.028_372)))],
    );
    let u = usage(&store, "s");
    let totals = u.session.subagents.as_ref().unwrap();
    assert_eq!((totals.calls, totals.tokens.total_tokens), (2, 23_718));
    assert_eq!(totals.apart.as_ref().unwrap().calls, 2);
    assert_eq!(
        u.session.tokens.as_ref().unwrap().total_tokens,
        72_136,
        "not the root's"
    );
    assert_eq!((u.session.wakes, u.session.reported_turns), (0, 1));
    assert!(!u.session.partial);
    let cost = u.session.cost.as_ref().unwrap();
    assert!((cost.amount - 0.082_876).abs() < 1e-9, "{}", cost.amount);
    assert!(!cost.partial);
    // Late inside a later turn: of unknown relation to that turn's count,
    // which stands; the price may or may not be in the turn's.
    start(&store, "s", "t2", 7);
    rows(
        &store,
        "s",
        8,
        CHILD,
        Some("t2"),
        false,
        vec![usage_row("subagent", "unknown", &child_run(Some(0.028_372)))],
    );
    end(&store, "s", "t2", 9, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    let u = usage(&store, "s");
    assert_eq!(last_subagents(&u).unwrap().counted, SubagentCounted::Unknown);
    let totals = u.session.subagents.as_ref().unwrap();
    assert_eq!(totals.unknown.as_ref().unwrap().tokens.total_tokens, 23_718);
    assert_eq!(totals.apart.as_ref().unwrap().tokens.total_tokens, 23_718);
    assert_eq!(
        u.session.tokens.as_ref().unwrap().total_tokens,
        144_272,
        "two turns, no subagent"
    );
    assert_eq!((u.session.wakes, u.session.reported_turns), (0, 2));
    assert!(u.session.cost.as_ref().unwrap().partial);
}

/// The root's work after a subagent woke it: in the session's tokens,
/// models and price, counted as a wake, in no turn and never as subagents.
#[test]
fn a_wake_counts_in_the_session_totals_not_as_subagents() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    // The wake's row: the host names it by the subagent's child id.
    let wake = RunUsage {
        tokens: tokens(358, 204, 24_448),
        models: vec![ModelUsage {
            model: "grok-4.7-build".into(),
            tokens: tokens(358, 204, 24_448),
        }],
        calls: 1,
        cost: Some(TurnCost {
            amount: 0.014_164,
            currency: "USD".into(),
            partial: false,
        }),
        precision: Precision::Exact,
    };
    // Two subagents woke the root; one turn settles both, and only one of
    // the two rows carries the turn's count (`turn`).
    rows(
        &store,
        "s",
        4,
        ROOT,
        None,
        false,
        vec![
            json!({"id":CHILD,"kind":"wake","title":"Continuing after: x","status":"running"}),
            json!({"id":"grok-child-2","kind":"wake","title":"Continuing after: y","status":"running"}),
        ],
    );
    let mut paying = usage_row("wake", "succeeded", &wake);
    paying["turn"] = json!(true);
    rows(
        &store,
        "s",
        5,
        ROOT,
        None,
        false,
        vec![
            paying,
            json!({"id":"grok-child-2","kind":"wake","title":"Continuing after: y","status":"succeeded"}),
        ],
    );
    let u = usage(&store, "s");
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 72_136 + 25_010);
    assert_eq!(u.session.models[0].tokens.total_tokens, 72_136 + 25_010);
    assert_eq!(u.session.wakes, 1);
    assert_eq!((u.session.turns, u.session.reported_turns), (1, 1));
    assert!(u.session.subagents.is_none());
    assert!(!u.session.partial);
    let cost = u.session.cost.as_ref().unwrap();
    assert!((cost.amount - 0.068_668).abs() < 1e-9, "{}", cost.amount);
    assert_eq!(u.family.totals.wakes, 1);
    assert_eq!(u.family.totals.tokens.as_ref().unwrap().total_tokens, 72_136 + 25_010);
    let wire = serde_json::to_value(&u).unwrap();
    assert_eq!(wire["session"]["wakes"], 1);
}

/// A wake turn Grok ran with no subagent owing it (one turn per subagent,
/// or one nothing announced) is a row never seen running, under the
/// prompt's id: counted once, and no entry. One whose count did not fit
/// says so: the total is partial, not short by a silent turn.
#[test]
fn a_wake_turn_never_owed_counts_and_a_missing_count_is_partial() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(grok_turn(Precision::Exact, Some(0.054_504))));
    let mut paying = usage_row("wake", "succeeded", &child_run(Some(0.028_372)));
    paying["id"] = json!("p-4");
    paying["turn"] = json!(true);
    rows(&store, "s", 4, ROOT, None, false, vec![paying]);
    let u = usage(&store, "s");
    assert_eq!(u.session.wakes, 1);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 72_136 + 23_718);
    assert!(!u.session.partial);
    let cost = u.session.cost.as_ref().unwrap();
    assert!((cost.amount - 0.082_876).abs() < 1e-9, "{}", cost.amount);
    assert!(
        store.find_session_item("s").unwrap().unwrap().background.is_none(),
        "a row never running makes no entry"
    );
    rows(
        &store,
        "s",
        5,
        ROOT,
        None,
        false,
        vec![json!({"id":"p-5","kind":"wake","title":"Continuing after a subagent","status":"succeeded","turn":true})],
    );
    let u = usage(&store, "s");
    assert_eq!(u.session.wakes, 1);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 72_136 + 23_718);
    assert!(u.session.partial, "a wake turn whose count did not fit");
}

/// A count as Grok 1.0.116 reports a turn: `total` tokens of which 13 312
/// cached and 226 output, one model row, two calls, a price unless the
/// turn is `incomplete` (one that ran subagents in the background has no
/// price and no later correction).
fn run_with(total: u64, precision: Precision) -> RunUsage {
    let tokens = tokens(total - 226 - 13_312, 226, 13_312);
    RunUsage {
        tokens: tokens.clone(),
        models: vec![ModelUsage {
            model: "grok-4.7-build".into(),
            tokens,
        }],
        calls: 2,
        cost: (precision == Precision::Exact).then(|| TurnCost {
            amount: total as f64 * 1e-6,
            currency: "USD".into(),
            partial: false,
        }),
        precision,
    }
}
fn turn_with(total: u64, precision: Precision) -> Box<TurnUsage> {
    let run = run_with(total, precision);
    Box::new(TurnUsage {
        source: "grok".into(),
        tokens: run.tokens,
        models: run.models,
        subagents: None,
        precision,
        cost: run.cost,
    })
}
fn wake_rows(child: &str, run: &RunUsage) -> (Vec<Value>, Vec<Value>) {
    let owed = json!({"id":child,"kind":"wake","title":"Continuing after a subagent","status":"running"});
    let paid = json!({"id":child,"kind":"wake","title":"Continuing after a subagent","status":"succeeded","turn":true,"usage":serde_json::to_value(run).unwrap()});
    (vec![owed], vec![paid])
}

/// The live probe of 2026-12-27 (Grok 1.0.116) as the host projects it:
/// three prompts (P1 40 376 and P2 43 015 incomplete, P3 21 990), three
/// background subagents ending between turns (22 359, 22 334, 22 359),
/// three wake turns, one per subagent (20 877, 21 224, 21 947), the third
/// completed while P3's turn was open, since the prompt waited in Grok's
/// queue behind it and P3's answer does not hold it. Every one of the nine
/// turns counts once: 169 429 in the session, 67 052 apart as subagents.
#[test]
fn the_probe_sequence_counts_each_of_nine_turns_once() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    let mut seq = 2;
    let mut next = || {
        seq += 1;
        seq
    };
    // A: P1 spawns child-1 and child-2 and ends incomplete.
    start(&store, "s", "P1", next());
    for child in ["child-1", "child-2"] {
        let n = next();
        rows(
            &store,
            "s",
            n,
            ROOT,
            Some("P1"),
            false,
            vec![json!({"id":child,"kind":"subagent","title":"a","status":"running"})],
        );
    }
    end(
        &store,
        "s",
        "P1",
        next(),
        Some(turn_with(40_376, Precision::Incomplete)),
    );
    for (child, total, wake) in [("child-1", 22_359, 20_877), ("child-2", 22_334, 21_224)] {
        let run = run_with(total, Precision::Exact);
        let n = next();
        rows(
            &store,
            "s",
            n,
            child,
            None,
            false,
            vec![
                json!({"id":child,"kind":"subagent","title":"a","status":"running","usage":serde_json::to_value(&run).unwrap()}),
            ],
        );
        let n = next();
        rows(
            &store,
            "s",
            n,
            ROOT,
            None,
            false,
            vec![json!({"id":child,"kind":"subagent","title":"a","status":"succeeded"})],
        );
        let (owed, paid) = wake_rows(child, &run_with(wake, Precision::Exact));
        let n = next();
        rows(&store, "s", n, ROOT, None, false, owed);
        let n = next();
        rows(&store, "s", n, ROOT, None, false, paid);
    }
    // B: P2 spawns child-3; P3 is sent while child-3's wake turn runs.
    start(&store, "s", "P2", next());
    let n = next();
    rows(
        &store,
        "s",
        n,
        ROOT,
        Some("P2"),
        false,
        vec![json!({"id":"child-3","kind":"subagent","title":"c","status":"running"})],
    );
    end(
        &store,
        "s",
        "P2",
        next(),
        Some(turn_with(43_015, Precision::Incomplete)),
    );
    let run = run_with(22_359, Precision::Exact);
    let n = next();
    rows(
        &store,
        "s",
        n,
        "child-3",
        None,
        false,
        vec![
            json!({"id":"child-3","kind":"subagent","title":"c","status":"running","usage":serde_json::to_value(&run).unwrap()}),
        ],
    );
    let n = next();
    rows(
        &store,
        "s",
        n,
        ROOT,
        None,
        false,
        vec![json!({"id":"child-3","kind":"subagent","title":"c","status":"succeeded"})],
    );
    let (owed, paid) = wake_rows("child-3", &run_with(21_947, Precision::Exact));
    let n = next();
    rows(&store, "s", n, ROOT, None, false, owed);
    start(&store, "s", "P3", next());
    let n = next();
    rows(&store, "s", n, ROOT, Some("P3"), false, paid);
    end(&store, "s", "P3", next(), Some(turn_with(21_990, Precision::Exact)));

    let u = usage(&store, "s");
    let session = &u.session;
    assert_eq!(session.tokens.as_ref().unwrap().total_tokens, 169_429);
    assert_eq!(session.models.len(), 1);
    assert_eq!(session.models[0].tokens.total_tokens, 169_429);
    assert_eq!((session.turns, session.reported_turns, session.wakes), (3, 3, 3));
    assert!(!session.partial, "every turn counted");
    let incomplete = session.incomplete.as_ref().unwrap();
    assert_eq!((incomplete.turns, incomplete.tokens.total_tokens), (2, 40_376 + 43_015));
    let subagents = session.subagents.as_ref().unwrap();
    assert_eq!(subagents.tokens.total_tokens, 67_052);
    assert_eq!(subagents.apart.as_ref().unwrap().tokens.total_tokens, 67_052);
    assert_eq!(subagents.calls, 6);
    assert!(subagents.within.is_none() && subagents.pending.is_none() && subagents.unknown.is_none());
    // The price: every exact turn and run priced, the two incomplete prompt
    // turns not, so the sum is partial.
    let cost = session.cost.as_ref().unwrap();
    let priced = (20_877 + 21_224 + 21_947 + 21_990 + 67_052) as f64 * 1e-6;
    assert!((cost.amount - priced).abs() < 1e-9, "{}", cost.amount);
    assert!(cost.partial);
    assert_eq!(
        u.last_turn
            .as_ref()
            .unwrap()
            .usage
            .as_ref()
            .unwrap()
            .tokens
            .total_tokens,
        21_990
    );
    assert!(u.family.totals.tokens.as_ref().unwrap().total_tokens == 169_429);
    assert_eq!(u.family.totals.wakes, 3);
}

/// A wake turn completed while a prompt's turn was open (the prompt was
/// sent during the wake): the host told it from the prompt's own, so it
/// counts, beside the prompt's turn.
#[test]
fn a_wake_inside_a_turn_counts_beside_the_turn() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(grok_turn(Precision::Exact, None)));
    start(&store, "s", "t2", 4);
    rows(
        &store,
        "s",
        5,
        ROOT,
        Some("t2"),
        false,
        vec![usage_row("wake", "succeeded", &child_run(None))],
    );
    end(&store, "s", "t2", 6, Some(grok_turn(Precision::Exact, None)));
    let u = usage(&store, "s");
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 2 * 72_136 + 23_718);
    assert_eq!(u.session.wakes, 1);
    assert!(!u.session.partial);
    assert_eq!(u.session.reported_turns, 2);
    assert!(u.session.subagents.is_none());
}

/// Prices add up over the turns and runs that gave one; a counted turn
/// without a price, or one Grok calls partial, makes the sum partial. A
/// cumulative reading, when a runtime gives one, wins over the sum.
#[test]
fn grok_costs_sum_and_a_missing_cost_is_partial() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    end(&store, "s", "t1", 3, Some(grok_turn(Precision::Exact, Some(0.05))));
    start(&store, "s", "t2", 4);
    end(&store, "s", "t2", 5, Some(grok_turn(Precision::Exact, Some(0.02))));
    let u = usage(&store, "s");
    let cost = u.session.cost.as_ref().unwrap();
    assert!((cost.amount - 0.07).abs() < 1e-9 && !cost.partial);
    start(&store, "s", "t3", 6);
    end(&store, "s", "t3", 7, Some(grok_turn(Precision::Exact, None)));
    let u = usage(&store, "s");
    let cost = u.session.cost.as_ref().unwrap();
    assert!(
        (cost.amount - 0.07).abs() < 1e-9 && cost.partial,
        "a counted turn without a price"
    );
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    let mut partial = grok_turn(Precision::Exact, Some(0.05));
    partial.cost.as_mut().unwrap().partial = true;
    end(&store, "s", "t1", 3, Some(partial));
    assert!(usage(&store, "s").session.cost.as_ref().unwrap().partial);
    // A cumulative reading (`usage_update`) stands over the sum.
    store
        .ingest(
            "s",
            4,
            &SessionBody::AcpUpdate {
                indexed: Indexed::default(),
                payload: json!({"sessionId":ROOT,"update":{"sessionUpdate":"usage_update","used":10,"size":100,"cost":{"amount":1.5,"currency":"USD"}}}),
            },
        )
        .unwrap();
    assert_eq!(usage(&store, "s").session.cost.as_ref().unwrap().amount, 1.5);
}

/// Grok's rows never claim calls were reported one by one, and a session
/// of another agent ignores them whatever they carry.
#[test]
fn grok_rows_never_flip_reports_calls_and_other_agents_ignore_them() {
    for agent in ["codex", "claude", "acp"] {
        let store = Store::open_in_memory().unwrap();
        seed(&store, "s", agent);
        start(&store, "s", "t1", 2);
        let (turn, tasks) = spawned(Some("t1"));
        rows(&store, "s", 3, ROOT, turn.as_deref(), false, tasks);
        rows(
            &store,
            "s",
            4,
            CHILD,
            Some("t1"),
            false,
            vec![usage_row("subagent", "running", &child_run(Some(0.02)))],
        );
        rows(
            &store,
            "s",
            5,
            ROOT,
            None,
            false,
            vec![usage_row("wake", "succeeded", &child_run(Some(0.02)))],
        );
        end(&store, "s", "t1", 6, None);
        let u = usage(&store, "s");
        assert!(u.session.subagents.is_none(), "{agent}");
        assert!(
            u.session.tokens.is_none() && u.session.cost.is_none() && u.session.wakes == 0,
            "{agent}"
        );
        assert!(!u.session.reports_calls, "{agent}");
    }
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    rows(
        &store,
        "s",
        3,
        CHILD,
        Some("t1"),
        false,
        vec![usage_row("subagent", "running", &child_run(None))],
    );
    end(&store, "s", "t1", 4, Some(grok_turn(Precision::Exact, None)));
    let u = usage(&store, "s");
    assert!(!u.session.reports_calls);
    assert_eq!(serde_json::to_value(&u).unwrap()["session"]["reports_calls"], false);
}

/// Replayed rows (`session/load`) resolve old work; their usage is not a
/// run of this attachment. A run that does not fit counts nothing.
#[test]
fn replayed_and_malformed_grok_rows_count_nothing() {
    let store = Store::open_in_memory().unwrap();
    seed(&store, "s", "grok");
    start(&store, "s", "t1", 2);
    rows(
        &store,
        "s",
        3,
        CHILD,
        Some("t1"),
        true,
        vec![usage_row("subagent", "running", &child_run(Some(0.02)))],
    );
    rows(
        &store,
        "s",
        4,
        ROOT,
        Some("t1"),
        true,
        vec![usage_row("wake", "succeeded", &child_run(Some(0.02)))],
    );
    let mut bad = serde_json::to_value(child_run(None)).unwrap();
    bad["tokens"]["total_tokens"] = json!(1);
    rows(
        &store,
        "s",
        5,
        CHILD,
        Some("t1"),
        false,
        vec![json!({"id":CHILD,"kind":"subagent","status":"running","usage":bad})],
    );
    let mut zero_calls = serde_json::to_value(child_run(None)).unwrap();
    zero_calls["calls"] = json!(0);
    rows(
        &store,
        "s",
        6,
        CHILD,
        Some("t1"),
        false,
        vec![json!({"id":CHILD,"kind":"subagent","status":"running","usage":zero_calls})],
    );
    end(&store, "s", "t1", 7, Some(grok_turn(Precision::Exact, None)));
    let u = usage(&store, "s");
    assert!(last_subagents(&u).is_none());
    assert!(u.session.subagents.is_none());
    assert_eq!(u.session.wakes, 0);
    assert_eq!(u.session.tokens.as_ref().unwrap().total_tokens, 72_136);
}
