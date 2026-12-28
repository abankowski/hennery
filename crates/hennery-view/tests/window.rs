//! A windowed fold (`Fold::windowed`) against a whole one: the same items,
//! with the same ids, versions and content, in the same order, while the
//! window holds only its newest items and reads the rest back through its
//! `Hydrate`.

use hennery_proto::rest::EventDto;
use hennery_view::cap::{GROUP_MAX_ITEMS, WINDOW_MAX_ITEMS};
use hennery_view::{Body, Fold, FoldState, Item, MarkerKind, Window, fold};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const RECORDINGS: [&str; 2] = ["claude-agent-acp-0.81.0", "codex-acp-1.13.0"];

fn recording(session: &str) -> Vec<EventDto> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("{session}.jsonl"));
    std::fs::read_to_string(path)
        .expect("a fixture")
        .lines()
        .map(|line| serde_json::from_str(line).expect("an event"))
        .collect()
}

fn ev(id: i64, kind: &str, body: Value) -> EventDto {
    EventDto {
        event_id: id,
        session_id: "s".into(),
        host_seq: None,
        kind: kind.into(),
        body,
        ts: format!("2026-10-02T08:00:{:02}.{:03}Z", id / 1000 % 60, id % 1000),
    }
}

fn acp(id: i64, update: Value) -> EventDto {
    ev(
        id,
        "acp_update",
        json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "a", "update": update}}),
    )
}

fn chunk(id: i64, text: &str) -> EventDto {
    acp(
        id,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
    )
}

fn turn(id: i64, turn_id: &str) -> EventDto {
    ev(
        id,
        "user_turn",
        json!({"turn_id": turn_id, "content": [{"type": "text", "text": "go"}]}),
    )
}

fn tool(id: i64, call: &str, status: &str) -> EventDto {
    acp(
        id,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "title": call, "status": status}),
    )
}

fn terminal_chunk(id: i64, terminal: &str, bytes: &[u8]) -> EventDto {
    use base64::Engine;
    acp(
        id,
        json!({
            "sessionUpdate": "terminal_output_chunk",
            "terminalId": terminal,
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        }),
    )
}

fn none(_: &str) -> bool {
    false
}

/// Where the test keeps what a fold hands out: each item as it last
/// stood, with its terminal bytes, in the order each first appeared. What
/// the transcript index will do in the store.
#[derive(Default)]
struct Kept {
    order: Vec<String>,
    items: HashMap<String, (Item, Vec<u8>)>,
    /// Ids read back, in order.
    hydrated: Vec<String>,
}

impl Kept {
    fn put(&mut self, item: Item, bytes: Vec<u8>) {
        if !self.items.contains_key(&item.id) {
            self.order.push(item.id.clone());
        }
        self.items.insert(item.id.clone(), (item, bytes));
    }

    fn entries(&self) -> Vec<Item> {
        self.order.iter().map(|id| self.items[id].0.clone()).collect()
    }
}

/// Fold `events` through a window, keeping what it hands out; how many
/// items the window held at most.
fn index(events: &[EventDto], window: Window) -> (Arc<Mutex<Kept>>, usize) {
    let kept = Arc::new(Mutex::new(Kept::default()));
    let source = kept.clone();
    let mut fold = Fold::windowed(window, move |id: &str| {
        let mut kept = source.lock().unwrap();
        kept.hydrated.push(id.to_string());
        kept.items.get(id).cloned()
    });
    let mut held = 0;
    for event in events {
        fold.apply(event, &none);
        held = held.max(fold.current().len());
        let mut kept = kept.lock().unwrap();
        for (item, bytes) in fold.drain() {
            kept.put(item, bytes);
        }
    }
    (kept, held)
}

/// A whole fold's items, each id once: where it first appeared, as it
/// last stood (a seed can make the same entity again in a later group).
fn latest(items: Vec<Item>) -> Vec<Item> {
    let mut kept = Kept::default();
    for item in items {
        kept.put(item, Vec::new());
    }
    kept.entries()
}

fn same(label: &str, got: &[Item], want: &[Item]) {
    assert_eq!(got.len(), want.len(), "{label}: how many items");
    for (at, (got, want)) in got.iter().zip(want).enumerate() {
        assert_eq!(got.id, want.id, "{label}: the id at {at}");
        assert_eq!(got.version, want.version, "{label}: {}'s version", got.id);
        assert_eq!(got.turn_id, want.turn_id, "{label}: {}'s turn", got.id);
        assert_eq!(got.ts, want.ts, "{label}: {}'s timestamp", got.id);
        assert_eq!(got.body, want.body, "{label}: {}'s content", got.id);
    }
}

#[test]
fn each_recording_folds_the_same_through_a_window_as_whole() {
    for session in RECORDINGS {
        let events = recording(session);
        let whole = latest(fold(&events, &none));
        let (unbounded, _) = index(&events, Window::UNBOUNDED);
        same(
            &format!("{session} unbounded"),
            &unbounded.lock().unwrap().entries(),
            &whole,
        );
        let small = Window {
            items: 8,
            bytes: 64 * 1024,
        };
        let (windowed, held) = index(&events, small);
        let windowed = windowed.lock().unwrap();
        same(&format!("{session} windowed"), &windowed.entries(), &whole);
        assert!(held <= small.items + 2, "{session}: held {held}");
        assert!(!windowed.hydrated.is_empty(), "{session}: nothing was read back");
    }
}

/// A turn far past the group's budget: the whole fold elides it, the
/// windowed one makes every item and holds few of them.
fn long_turn() -> Vec<EventDto> {
    let mut events = vec![turn(1, "t1")];
    let mut id = 2;
    for i in 0..GROUP_MAX_ITEMS as i64 + 3000 {
        if i % 2 == 0 {
            events.push(chunk(id, &format!("part {i} ")));
        } else {
            events.push(tool(id, &format!("call-{i}"), "pending"));
        }
        id += 1;
        // Every so often an old tool call finishes: long after its item
        // left the window.
        if i % 7 == 0 && i > 1000 {
            events.push(tool(id, &format!("call-{}", i - 999), "completed"));
            id += 1;
        }
    }
    events.push(turn(id, "t2"));
    events.push(tool(id + 1, "call-3", "failed"));
    events
}

#[test]
fn a_turn_past_the_group_budget_is_whole_through_a_window() {
    let events = long_turn();
    let whole = fold(&events, &none);
    assert!(
        whole
            .iter()
            .any(|item| matches!(&item.body, Body::Marker(m) if m.marker == MarkerKind::Elided)),
        "the whole fold elides"
    );
    let (unbounded, _) = index(&events, Window::UNBOUNDED);
    let unbounded = unbounded.lock().unwrap().entries();
    assert!(unbounded.len() > GROUP_MAX_ITEMS + 2000);
    assert!(
        !unbounded
            .iter()
            .any(|item| matches!(&item.body, Body::Marker(m) if m.marker == MarkerKind::Elided)),
        "a windowed fold never elides for size"
    );
    let (windowed, held) = index(&events, Window::DEFAULT);
    let windowed = windowed.lock().unwrap();
    same("default window", &windowed.entries(), &unbounded);
    assert!(held <= WINDOW_MAX_ITEMS, "held {held}");
    // Up to the point where the whole fold elided, the two agree: the
    // same items, in the same order, as they stood then. Past it the
    // whole fold changes nothing more, so an old call's completion raises
    // its version only through the window.
    let elided_at = whole
        .iter()
        .find(|item| matches!(&item.body, Body::Marker(m) if m.marker == MarkerKind::Elided))
        .map(|marker| marker.version)
        .expect("the marker");
    let within: Vec<&Item> = whole
        .iter()
        .take_while(|item| !matches!(&item.body, Body::Marker(m) if m.marker == MarkerKind::Elided))
        .collect();
    assert_eq!(within.len(), GROUP_MAX_ITEMS);
    let as_then: Vec<Item> = index(
        &events
            .iter()
            .filter(|event| event.event_id < elided_at)
            .cloned()
            .collect::<Vec<_>>(),
        Window::DEFAULT,
    )
    .0
    .lock()
    .unwrap()
    .entries();
    assert_eq!(as_then.len(), within.len());
    for (got, want) in as_then.iter().zip(within) {
        assert_eq!((&got.id, got.version, &got.body), (&want.id, want.version, &want.body));
    }
    // An old call's completion found its item where it was kept.
    let done = windowed.items.get("t1:tool:call-1003").expect("the call");
    let Body::ToolCall(call) = &done.0.body else { panic!() };
    assert_eq!(call.status.as_deref(), Some("completed"));
    assert!(windowed.hydrated.contains(&"t1:tool:call-1003".to_string()));
}

#[test]
fn an_item_the_window_let_go_is_read_back_with_its_bytes() {
    // "é" split across two chunks, the item evicted between them.
    let mut events = vec![turn(1, "t1"), terminal_chunk(2, "term", b"caf\xc3")];
    let mut id = 3;
    for _ in 0..20 {
        events.push(ev(id, "brand_new_kind", json!({})));
        id += 1;
    }
    events.push(terminal_chunk(id, "term", b"\xa9!"));
    let window = Window {
        items: 4,
        bytes: 1 << 20,
    };
    let (kept, held) = index(&events, window);
    let kept = kept.lock().unwrap();
    assert!(held <= window.items + 1, "held {held}");
    assert!(kept.hydrated.contains(&"acp:v2:terminal:term".to_string()));
    let (item, bytes) = &kept.items["acp:v2:terminal:term"];
    assert_eq!(bytes, b"caf\xc3\xa9!");
    let Body::Terminal { output, .. } = &item.body else {
        panic!()
    };
    assert_eq!(output, "café!");
    assert_eq!(item.version, id);
    let whole = latest(fold(&events, &none));
    same("terminal", &kept.entries(), &whole);
}

/// A subagent's chunk, under the child's session id and marked as the
/// collector marks it.
fn child_chunk(id: i64, child: &str, text: &str) -> EventDto {
    let mut event = acp(
        id,
        json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}),
    );
    event.body["payload"]["sessionId"] = json!(child);
    event.body["_view_child"] = json!(child);
    event
}

/// Six hundred subagents, a chunk each and nothing after it: the window
/// still holds no more than its items, and the fold's state names no
/// more runs than `CHILD_RUNS_MAX` (the review's P1: every child's run
/// was kept in the window, and in the state, without bound).
#[test]
fn many_subagents_do_not_hold_the_window_open() {
    let mut events = vec![turn(1, "t1")];
    for n in 0..600 {
        events.push(child_chunk(2 + n, &format!("sub-{n}"), "a word"));
    }
    let (kept, held) = index(&events, Window::DEFAULT);
    assert!(held <= WINDOW_MAX_ITEMS + 1, "held {held}");
    let mut windowed = Fold::windowed(Window::DEFAULT, hennery_view::NoHydrate);
    for event in &events {
        windowed.apply(event, &none);
        windowed.drain();
    }
    assert!(
        windowed.current().len() <= WINDOW_MAX_ITEMS,
        "{}",
        windowed.current().len()
    );
    assert!(
        windowed.state().child_runs.len() <= hennery_view::cap::CHILD_RUNS_MAX,
        "{} runs in the state",
        windowed.state().child_runs.len()
    );
    let whole = latest(fold(&events, &none));
    assert_eq!(kept.lock().unwrap().entries().len(), whole.len());
}

/// A child's message the window let go is read back when the child's
/// next chunk comes, and goes on as the whole fold has it.
#[test]
fn a_childs_run_goes_on_after_its_item_left_the_window() {
    // The root's tool calls between the child's chunks: items of another
    // lineage, which push the child's message out of the window without
    // breaking the child's run.
    let mut events = vec![turn(1, "t1"), child_chunk(2, "sub", "child one")];
    let mut id = 3;
    for n in 0..20 {
        events.push(tool(id, &format!("call-{n}"), "pending"));
        id += 1;
    }
    events.push(child_chunk(id, "sub", " two"));
    let window = Window {
        items: 4,
        bytes: 1 << 20,
    };
    let (kept, held) = index(&events, window);
    let kept = kept.lock().unwrap();
    assert!(held <= window.items + 1, "held {held}");
    let whole = latest(fold(&events, &none));
    same("child run", &kept.entries(), &whole);
    let message = whole
        .iter()
        .find(|i| matches!(&i.body, Body::Message(t) if t.text == "child one two"))
        .expect("one message of the child");
    assert_eq!(message.subagent.as_deref(), Some("sub"));
    assert!(kept.hydrated.contains(&message.id));
}

#[test]
fn a_windowed_fold_hands_out_what_it_let_go_before_the_next_take() {
    // Items made and let go between two `take`s still come out, once each.
    let mut events = vec![turn(1, "t1")];
    for id in 2..40 {
        events.push(ev(id, "brand_new_kind", json!({})));
    }
    let mut fold = Fold::windowed(
        Window {
            items: 3,
            bytes: 1 << 20,
        },
        hennery_view::NoHydrate,
    );
    for event in &events {
        fold.apply(event, &none);
        assert!(fold.current().len() <= 3);
    }
    let taken = fold.take();
    let whole = hennery_view::fold(&events, &none);
    let mut by_id: HashMap<&str, &Item> = HashMap::new();
    for item in &taken {
        assert!(by_id.insert(&item.id, item).is_none(), "{} twice", item.id);
    }
    assert_eq!(taken.len(), whole.len());
    for item in &whole {
        assert_eq!(by_id[item.id.as_str()], item);
    }
    assert!(fold.take().is_empty());
}

#[test]
fn touched_names_what_the_last_event_changed() {
    let mut fold = Fold::new();
    fold.apply(&turn(1, "t1"), &none);
    assert_eq!(fold.touched(), ["t1:0"]);
    fold.apply(&chunk(2, "hi"), &none);
    assert_eq!(fold.touched(), ["t1:1"]);
    fold.apply(&chunk(3, " there"), &none);
    assert_eq!(fold.touched(), ["t1:1"]);
    fold.apply(&ev(4, "quota_status", json!({})), &none);
    assert!(fold.touched().is_empty());
}

/// A fold behind an index by any distance (a stream whose window let an
/// item go reads it back as the index has it, with events the fold has
/// not seen yet applied) makes the same items as the whole fold: the
/// same ids (so the same ordinals), the same runs of text, the same
/// content. The events skipped as already in an item still break the
/// run they would break.
#[test]
fn a_fold_behind_its_index_by_any_distance_makes_the_same_items() {
    let mut events = vec![turn(1, "t1")];
    let mut seed: u64 = 7;
    let mut next = || {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for id in 2..600 {
        events.push(match next() % 5 {
            0 => tool(id, &format!("c{}", next() % 3), "in_progress"),
            1 | 2 => chunk(id, &format!("{id} ")),
            3 => terminal_chunk(id, &format!("term{}", next() % 2), b"x"),
            _ => tool(id, &format!("c{}", next() % 3), "completed"),
        });
    }
    let whole = latest(fold(&events, &none));
    // What an index has after each event: `after[i]` once `events[i]`
    // is applied.
    let mut after: Vec<HashMap<String, (Item, Vec<u8>)>> = Vec::new();
    {
        let mut kept = Kept::default();
        let mut fold = Fold::windowed(Window::UNBOUNDED, hennery_view::NoHydrate);
        for event in &events {
            fold.apply(event, &none);
            for (item, bytes) in fold.drain() {
                kept.put(item, bytes);
            }
            after.push(kept.items.clone());
        }
    }
    let after = Arc::new(after);
    for ahead in [0usize, 1, 2, 3, 7, 50] {
        let at = Arc::new(Mutex::new(0usize));
        let (source, snapshots) = (at.clone(), after.clone());
        let mut fold = Fold::windowed(
            Window {
                items: 2,
                bytes: 1 << 20,
            },
            move |id: &str| {
                // The index applied `ahead` events past the one at hand.
                let applied = *source.lock().unwrap() + ahead;
                let done = applied.checked_sub(1)?;
                snapshots[done.min(snapshots.len() - 1)].get(id).cloned()
            },
        );
        let mut kept = Kept::default();
        for (i, event) in events.iter().enumerate() {
            *at.lock().unwrap() = i;
            fold.apply(event, &none);
            for (item, bytes) in fold.drain() {
                kept.put(item, bytes);
            }
        }
        same(&format!("ahead by {ahead}"), &kept.entries(), &whole);
    }
}

/// Fold `events` through a window, a fresh fold taking up the saved state
/// every `every` events: what an index does across restarts.
fn index_resuming(events: &[EventDto], window: Window, every: usize) -> Vec<Item> {
    let kept = Arc::new(Mutex::new(Kept::default()));
    let hook = |source: Arc<Mutex<Kept>>| move |id: &str| source.lock().unwrap().items.get(id).cloned();
    let mut state = FoldState::default();
    let mut fold = Fold::windowed(window, hook(kept.clone()));
    for (at, event) in events.iter().enumerate() {
        if at > 0 && at % every == 0 {
            fold = Fold::windowed_from(window, hook(kept.clone()), state.clone());
        }
        fold.apply(event, &none);
        let mut kept = kept.lock().unwrap();
        for (item, bytes) in fold.drain() {
            kept.put(item, bytes);
        }
        state = fold.state();
    }
    kept.lock().unwrap().entries()
}

#[test]
fn a_fold_taken_up_from_its_state_goes_on_as_the_same_fold() {
    // A chunk run, a terminal and a tool call all cross the hand-overs.
    let mut events = vec![turn(1, "t1"), tool(2, "call-a", "pending"), chunk(3, "one ")];
    let mut id = 4;
    for i in 0..30 {
        events.push(chunk(id, &format!("{i} ")));
        id += 1;
    }
    events.push(terminal_chunk(id, "term", b"caf\xc3"));
    id += 1;
    events.push(terminal_chunk(id, "term", b"\xa9"));
    id += 1;
    events.push(tool(id, "call-a", "completed"));
    id += 1;
    events.push(turn(id, "t2"));
    id += 1;
    events.push(chunk(id, "two"));
    let whole = latest(fold(&events, &none));
    for every in [1, 2, 5, 7] {
        let resumed = index_resuming(
            &events,
            Window {
                items: 3,
                bytes: 1 << 20,
            },
            every,
        );
        same(&format!("every {every}"), &resumed, &whole);
    }
    for session in RECORDINGS {
        let events = recording(session);
        let whole = latest(fold(&events, &none));
        same(session, &index_resuming(&events, Window::DEFAULT, 13), &whole);
    }
}

/// The review's round 2, P1: an index's first batch takes up
/// `FoldState::default()`; before the first turn it must name items as a
/// fresh windowed fold (a stream) does, `start:…`, or neither reads the
/// other's back once the window lets one go. A state stored with an empty
/// group (from before the rule) reads the same.
#[test]
fn a_fold_from_the_default_state_names_the_preamble_as_a_fresh_one_does() {
    let mut events: Vec<EventDto> = (1..=8).map(|i| tool(i, &format!("call-{i}"), "pending")).collect();
    events.push(tool(9, "call-1", "completed"));
    let whole = latest(fold(&events, &none));
    assert!(
        whole.iter().all(|item| item.id.starts_with("start:")),
        "{:?}",
        whole[0].id
    );
    let legacy = FoldState {
        group: String::new(),
        ..FoldState::default()
    };
    for (label, state) in [("default", FoldState::default()), ("legacy", legacy)] {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let source = kept.clone();
        let mut windowed = Fold::windowed_from(
            Window {
                items: 3,
                bytes: 1 << 20,
            },
            move |id: &str| source.lock().unwrap().items.get(id).cloned(),
            state,
        );
        for event in &events {
            windowed.apply(event, &none);
            let mut kept = kept.lock().unwrap();
            for (item, bytes) in windowed.drain() {
                kept.put(item, bytes);
            }
        }
        same(label, &kept.lock().unwrap().entries(), &whole);
    }
}
