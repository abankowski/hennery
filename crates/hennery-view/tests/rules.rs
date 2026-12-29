//! The fold's rules (frontend §6.1, §6.3; client view spec §3), one by
//! one, on events written by hand: the cases the recordings do not hold.

use hennery_proto::frames::{PendingKind, PendingReason};
use hennery_proto::rest::{EventDto, PendingItem, PendingState, StoredBlock};
use hennery_view::cap::{
    GROUP_MAX_BYTES, GROUP_MAX_ITEMS, GROUP_MAX_QUESTIONS, ID_MAX_BYTES, LABEL_MAX_BYTES, NOTE_MAX_BYTES,
    PLAN_MAX_ENTRIES, RAW_MAX_BYTES, TEXT_MAX_BYTES,
};
use hennery_view::{Body, Fold, Item, Marker, MarkerKind, Pairing, PairingKind, Question, Request, fold};
use serde_json::{Value, json};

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

fn chunk(id: i64, kind: &str, text: &str) -> EventDto {
    acp(
        id,
        json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}),
    )
}

fn turn(id: i64, turn_id: &str) -> EventDto {
    ev(
        id,
        "user_turn",
        json!({"turn_id": turn_id, "content": [{"type": "text", "text": "go"}]}),
    )
}

fn none(_: &str) -> bool {
    false
}

fn kinds(items: &[Item]) -> Vec<String> {
    items
        .iter()
        .map(|i| serde_json::to_value(i).unwrap()["kind"].as_str().unwrap().to_string())
        .collect()
}

fn text(item: &Item) -> &str {
    match &item.body {
        Body::Message(t) | Body::Thinking(t) => &t.text,
        other => panic!("not text: {other:?}"),
    }
}

#[test]
fn v2_message_identity_survives_interleaved_chunks_and_whole_upserts() {
    let mut fold = Fold::new();
    for (i, id, value) in [(1, "a", "first"), (2, "b", "second"), (3, "a", " tail")] {
        let mut event = acp(
            i,
            json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":{"type":"text","text":value}}),
        );
        event.body["indexed"]["acp_protocol"] = json!(2);
        fold.apply(&event, &none);
    }
    let items = fold.take();
    assert_eq!(items.len(), 2);
    assert_eq!(text(&items[0]), "first tail");
    let mut replacement = acp(
        4,
        json!({"sessionUpdate":"agent_message","messageId":"a","content":[{"type":"text","text":"replacement"}]}),
    );
    replacement.body["indexed"]["acp_protocol"] = json!(2);
    fold.apply(&replacement, &none);
    let changed = fold.take();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, items[0].id);
    assert_eq!(text(&changed[0]), "replacement");
}

#[test]
fn v2_terminal_snapshots_replace_and_chunks_append() {
    let mut fold = Fold::new();
    for (id, update) in [
        (
            1,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"test","output":{"data":"b2xk"}}),
        ),
        (
            2,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","output":{"data":"bmV3"}}),
        ),
        (
            3,
            json!({"sessionUpdate":"terminal_output_chunk","terminalId":"t","data":"IQ=="}),
        ),
        (
            4,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":7}}),
        ),
    ] {
        fold.apply(&acp(id, update), &none);
    }
    let items = fold.take();
    assert_eq!(items.len(), 1);
    match &items[0].body {
        Body::Terminal { output, exit_code, .. } => {
            assert_eq!(output, "new!");
            assert_eq!(*exit_code, Some(7));
        }
        other => panic!("expected terminal: {other:?}"),
    }
}

#[test]
fn v2_terminal_byte_chunks_preserve_split_utf8_and_nullable_patches() {
    let mut fold = Fold::new();
    for (id, update) in [
        (
            1,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"old"}),
        ),
        (
            2,
            json!({"sessionUpdate":"terminal_output_chunk","terminalId":"t","data":"4oI="}),
        ),
        (
            3,
            json!({"sessionUpdate":"terminal_output_chunk","terminalId":"t","data":"rA=="}),
        ),
        (
            4,
            json!({"sessionUpdate":"terminal_update","terminalId":"t","command":null}),
        ),
    ] {
        fold.apply(&acp(id, update), &none);
    }
    let items = fold.take();
    if let Body::Terminal { output, command, .. } = &items[0].body {
        assert_eq!(output, "€");
        assert!(command.is_none());
    } else {
        panic!("expected terminal");
    }
}

#[test]
fn v2_seed_restores_terminal_across_turns_and_partial_pages() {
    let mut first = acp(
        2,
        json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"sleep","output":{"data":"aGk="}}),
    );
    first.body["indexed"]["acp_protocol"] = json!(2);
    first.body["_view_entity_prefix"] = json!("lineage");
    let mut a = Fold::new();
    a.apply(&turn(1, "A"), &none);
    a.apply(&first, &none);
    let (seed, bytes) = a.entity_state(&first).unwrap();
    let mut last = acp(
        4,
        json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
    );
    last.body["indexed"]["acp_protocol"] = json!(2);
    last.body["_view_entity_prefix"] = json!("lineage");
    last.body["_view_seed"] = serde_json::to_value(&seed).unwrap();
    use base64::Engine;
    last.body["_view_terminal_bytes"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
    a.apply(&turn(3, "B"), &none);
    a.apply(&last, &none);
    let mut b = Fold::new();
    b.apply(&turn(3, "B"), &none);
    b.apply(&last, &none);
    let full = a.take();
    let partial = b.take();
    let one = full.iter().find(|i| i.id == seed.id).unwrap();
    let two = partial.iter().find(|i| i.id == seed.id).unwrap();
    assert_eq!(one, two);
    assert_eq!(full.iter().filter(|i| i.id == seed.id).count(), 1);
    if let Body::Terminal {
        command,
        output,
        exit_code,
        ..
    } = &two.body
    {
        assert_eq!(command.as_deref(), Some("sleep"));
        assert_eq!(output, "hi");
        assert_eq!(*exit_code, Some(0));
    } else {
        panic!("expected terminal");
    }
}

#[test]
fn v2_seed_keeps_sparse_tool_input_and_lineages_separate() {
    let mut first = acp(
        1,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","title":"root tool","rawInput":{"path":"x"}}),
    );
    first.body["indexed"]["acp_protocol"] = json!(2);
    first.body["_view_entity_prefix"] = json!("root");
    let mut a = Fold::new();
    a.apply(&first, &none);
    let (seed, _) = a.entity_state(&first).unwrap();
    let mut patch = acp(
        3,
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}),
    );
    patch.body["indexed"]["acp_protocol"] = json!(2);
    patch.body["_view_entity_prefix"] = json!("root");
    patch.body["_view_seed"] = serde_json::to_value(seed).unwrap();
    let mut b = Fold::new();
    b.apply(&turn(2, "B"), &none);
    b.apply(&patch, &none);
    let mut child = patch.clone();
    child.event_id = 4;
    child.body.as_object_mut().unwrap().remove("_view_seed");
    child.body["_view_entity_prefix"] = json!("child");
    child.body["payload"]["update"]["title"] = json!("child tool");
    b.apply(&child, &none);
    let items = b.take();
    let calls: Vec<_> = items
        .iter()
        .filter_map(|i| if let Body::ToolCall(c) = &i.body { Some(c) } else { None })
        .collect();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].title.as_deref(), Some("root tool"));
    assert_eq!(calls[0].input, Some(json!({"path":"x"})));
    assert_eq!(calls[1].title.as_deref(), Some("child tool"));
}

#[test]
fn v2_tool_patches_clear_fields_and_stream_content_without_replacing_old_content() {
    let mut fold = Fold::new();
    for (id, update) in [
        (
            1,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","title":"old","content":[{"type":"content","content":{"type":"text","text":"first"}}]}),
        ),
        (
            2,
            json!({"sessionUpdate":"tool_call_content_chunk","toolCallId":"t","content":{"type":"content","content":{"type":"text","text":"second"}}}),
        ),
        (
            3,
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","title":null,"content":[]}),
        ),
    ] {
        let mut event = acp(id, update);
        event.body["indexed"]["acp_protocol"] = json!(2);
        fold.apply(&event, &none);
        if id == 2 {
            let items = fold.take();
            if let Body::ToolCall(call) = &items[0].body {
                assert_eq!(call.content.len(), 2);
            } else {
                panic!("expected tool");
            }
        }
    }
    let items = fold.take();
    if let Body::ToolCall(call) = &items[0].body {
        assert!(call.title.is_none());
        assert!(call.content.is_empty());
    } else {
        panic!("expected tool");
    }
}

#[test]
fn chunks_merge_keeping_the_first_timestamp_until_another_item() {
    let events = [
        turn(1, "t1"),
        chunk(2, "agent_message_chunk", "Hel"),
        // Silent updates do not break a run.
        acp(3, json!({"sessionUpdate": "usage_update", "used": 1, "size": 2})),
        ev(
            4,
            "git_state",
            json!({"kind": "git_state", "dirty": false, "worktree": false}),
        ),
        chunk(5, "agent_message_chunk", "lo"),
        // A thought is another run.
        chunk(6, "agent_thought_chunk", "hmm"),
        chunk(7, "agent_thought_chunk", "!"),
        chunk(8, "agent_message_chunk", "a"),
        acp(
            9,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run"}),
        ),
        chunk(10, "agent_message_chunk", "b"),
    ];
    let items = fold(&events, &none);
    assert_eq!(
        kinds(&items),
        ["user_turn", "message", "thinking", "message", "tool_call", "message"]
    );
    assert_eq!(text(&items[1]), "Hello");
    assert_eq!((items[1].ts.as_str(), items[1].version), (events[1].ts.as_str(), 5));
    assert_eq!(text(&items[2]), "hmm!");
    assert_eq!(text(&items[3]), "a");
    assert_eq!(text(&items[5]), "b");
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["t1:0", "t1:1", "t1:2", "t1:3", "t1:tool:c1", "t1:4"]);
    assert!(items.iter().all(|i| i.turn_id.as_deref() == Some("t1")));
}

#[test]
fn an_empty_chunk_changes_nothing_and_one_not_text_is_unrecognised() {
    let events = [
        chunk(1, "agent_message_chunk", "a"),
        chunk(2, "agent_message_chunk", ""),
        acp(
            3,
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "image", "data": "QQ==", "mimeType": "image/png"}}),
        ),
    ];
    let items = fold(&events, &none);
    assert_eq!(kinds(&items), ["message", "unrecognised"]);
    assert_eq!(items[0].version, 1);
    let Body::Unrecognised(u) = &items[1].body else {
        panic!()
    };
    assert_eq!(u.update_kind, "acp_update/agent_message_chunk");
}

#[test]
fn before_the_first_turn_items_belong_to_the_preamble() {
    let items = fold(
        &[
            ev(1, "session_started", json!({"kind": "session_started"})),
            ev(
                2,
                "host_note",
                json!({"kind": "host_note", "note": "replay_unknown_dropped", "text": "3 dropped"}),
            ),
            turn(3, "t1"),
        ],
        &none,
    );
    assert_eq!(items[0].id, "start:0");
    assert_eq!(items[0].turn_id, None);
    assert_eq!(items[1].id, "t1:0");
}

#[test]
fn a_tool_call_merges_at_its_first_place_and_keeps_its_first_timestamp() {
    let events = [
        turn(1, "t1"),
        acp(
            2,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Preparing", "rawInput": {}, "status": "pending"}),
        ),
        chunk(3, "agent_message_chunk", "x"),
        acp(
            4,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "title": "Write a", "rawInput": {"p": 1}}),
        ),
        // Sparser: no title, no input; the output arrives.
        acp(
            5,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "rawOutput": "ok"}),
        ),
    ];
    let items = fold(&events, &none);
    assert_eq!(kinds(&items), ["user_turn", "tool_call", "message"]);
    let tool = &items[1];
    assert_eq!((tool.ts.as_str(), tool.version), (events[1].ts.as_str(), 5));
    let Body::ToolCall(call) = &tool.body else { panic!() };
    assert_eq!(call.title.as_deref(), Some("Write a"));
    assert_eq!(call.input, Some(json!({"p": 1})));
    assert_eq!(
        (call.status.as_deref(), call.output.as_deref()),
        (Some("completed"), Some("ok"))
    );
}

#[test]
fn a_tool_update_in_a_later_turn_is_an_item_of_that_turn() {
    let items = fold(
        &[
            turn(1, "t1"),
            acp(
                2,
                json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run", "status": "in_progress"}),
            ),
            turn(3, "t2"),
            acp(
                4,
                json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
            ),
        ],
        &none,
    );
    let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["t1:0", "t1:tool:c1", "t2:0", "t2:tool:c1"]);
    let Body::ToolCall(first) = &items[1].body else {
        panic!()
    };
    assert_eq!(first.status.as_deref(), Some("in_progress"));
}

#[test]
fn a_tool_update_that_changes_nothing_keeps_its_version() {
    let mut fold_state = Fold::new();
    fold_state.apply(&turn(1, "t1"), &none);
    fold_state.apply(
        &acp(
            2,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Run"}),
        ),
        &none,
    );
    fold_state.take();
    assert!(!fold_state.apply(
        &acp(
            3,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "title": "Run"})
        ),
        &none
    ));
    assert!(fold_state.take().is_empty());
}

#[test]
fn the_plan_is_the_latest_snapshot_of_its_turn() {
    let plan = |id, steps: &[&str]| {
        let entries: Vec<Value> = steps
            .iter()
            .map(|s| json!({"content": s, "priority": "high", "status": "pending"}))
            .collect();
        acp(id, json!({"sessionUpdate": "plan", "entries": entries}))
    };
    let items = fold(
        &[
            turn(1, "t1"),
            plan(2, &["a", "b"]),
            chunk(3, "agent_message_chunk", "x"),
            plan(4, &["a", "b", "c"]),
            turn(5, "t2"),
            plan(6, &["d"]),
            acp(7, json!({"sessionUpdate": "plan", "entries": "not a list"})),
        ],
        &none,
    );
    assert_eq!(
        kinds(&items),
        ["user_turn", "plan", "message", "user_turn", "plan", "unrecognised"]
    );
    let steps = |item: &Item| match &item.body {
        Body::Plan { entries, .. } => entries.iter().map(|e| e.content.clone()).collect::<Vec<_>>(),
        _ => panic!(),
    };
    assert_eq!(items[1].id, "t1:plan");
    assert_eq!(steps(&items[1]), ["a", "b", "c"]);
    assert_eq!(steps(&items[4]), ["d"]);
}

#[test]
fn a_plan_keeps_every_step_and_says_when_it_was_cut() {
    let plan = |entries: Vec<Value>| {
        let items = fold(&[acp(1, json!({"sessionUpdate": "plan", "entries": entries}))], &none);
        match &items[0].body {
            Body::Plan { entries, truncated, .. } => (entries.clone(), *truncated),
            other => panic!("{other:?}"),
        }
    };
    // A step with no text keeps its place.
    let (entries, truncated) = plan(vec![
        json!({"content": "a"}),
        json!({"status": "pending"}),
        json!({"content": 3}),
        json!({"content": "d"}),
    ]);
    let steps: Vec<&str> = entries.iter().map(|e| e.content.as_str()).collect();
    assert_eq!(steps, ["a", "", "", "d"]);
    assert_eq!(entries[1].status.as_deref(), Some("pending"));
    assert!(!truncated);
    // Past the step count, or a step past its cap: cut, and said so.
    let (entries, truncated) = plan(vec![json!({"content": "s"}); PLAN_MAX_ENTRIES + 1]);
    assert_eq!((entries.len(), truncated), (PLAN_MAX_ENTRIES, true));
    let (entries, truncated) = plan(vec![json!({"content": "s".repeat(LABEL_MAX_BYTES + 1)})]);
    assert_eq!((entries[0].content.len(), truncated), (LABEL_MAX_BYTES, true));
    let (_, truncated) = plan(vec![json!({"content": "s"}); PLAN_MAX_ENTRIES]);
    assert!(!truncated);
}

#[test]
fn every_collector_and_host_divider_is_a_marker() {
    let marker = |marker, reason: Option<&str>, text: Option<&str>| Marker {
        marker,
        reason: reason.map(str::to_string),
        text: text.map(str::to_string),
        from: None,
        to: None,
        about_turn: None,
        reset_at_ms: None,
    };
    let limit = r#"Usage limit reached: {"errorKind":"rate_limit","resetsAt":"2026-12-23T20:00:00Z"}"#;
    let cases = [
        (
            "turn_ended",
            json!({"outcome":"failed", "error":limit}),
            Marker {
                reset_at_ms: Some(1798056000000),
                ..marker(MarkerKind::TurnFailed, None, Some(limit))
            },
        ),
        (
            "session_parked",
            json!({"kind": "session_parked", "reason": "idle"}),
            marker(MarkerKind::Parked, Some("idle"), None),
        ),
        ("operator_resumed", json!({}), marker(MarkerKind::Resumed, None, None)),
        ("operator_closed", json!({}), marker(MarkerKind::Closed, None, None)),
        (
            "host_restarted",
            json!({}),
            marker(MarkerKind::HostRestarted, None, None),
        ),
        (
            "presumed_parked",
            json!({"reason": "host_revoked"}),
            marker(MarkerKind::HostOffline, Some("host_revoked"), None),
        ),
        ("reattached", json!({}), marker(MarkerKind::HostBack, None, None)),
        (
            "turn_ended_synthesized",
            json!({"turn_id": "t", "outcome": "interrupted"}),
            marker(MarkerKind::TurnInterrupted, None, None),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "interrupted"}),
            marker(MarkerKind::TurnInterrupted, None, None),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "cancelled"}),
            marker(MarkerKind::TurnCancelled, None, None),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "failed", "error": "boom"}),
            marker(MarkerKind::TurnFailed, None, Some("boom")),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "completed", "stop_reason": "refusal"}),
            marker(MarkerKind::TurnFailed, Some("refusal"), None),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "failed", "stop_reason": "refusal"}),
            marker(MarkerKind::TurnFailed, Some("refusal"), None),
        ),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "failed", "stop_reason": "auth_required"}),
            marker(MarkerKind::TurnFailed, Some("auth_required"), None),
        ),
        (
            "turn_not_delivered",
            json!({"turn_id": "t"}),
            Marker {
                about_turn: Some("t".into()),
                ..marker(MarkerKind::TurnNotDelivered, None, None)
            },
        ),
        // A turn id past its cap names no turn.
        (
            "turn_not_delivered",
            json!({"turn_id": "queue-owned", "operator_queued": true}),
            marker(MarkerKind::TurnNotDelivered, None, None),
        ),
        (
            "turn_not_delivered",
            json!({"turn_id": "t".repeat(ID_MAX_BYTES + 1)}),
            marker(MarkerKind::TurnNotDelivered, None, None),
        ),
        (
            "start_not_delivered",
            json!({}),
            marker(MarkerKind::StartNotDelivered, None, None),
        ),
        (
            "start_failed",
            json!({"kind": "start_failed", "request_id": "r", "code": "spawn_failed", "message": "no node"}),
            marker(MarkerKind::StartFailed, Some("spawn_failed"), Some("no node")),
        ),
        (
            "adapter_exited",
            json!({"kind": "adapter_exited", "code": 1, "stderr_tail": "panic"}),
            marker(MarkerKind::AdapterExited, Some("code 1"), Some("panic")),
        ),
        (
            "adapter_exited",
            json!({"kind": "adapter_exited", "signal": 9, "stderr_tail": ""}),
            marker(MarkerKind::AdapterExited, Some("signal 9"), Some("")),
        ),
        (
            "transcript_gap",
            json!({"kind": "transcript_gap", "from_seq": 4, "to_seq": 9}),
            marker(MarkerKind::TranscriptGap, Some("4..9"), None),
        ),
        (
            "host_note",
            json!({"kind": "host_note", "note": "config_failed", "text": "model not applied"}),
            marker(MarkerKind::HostNote, Some("config_failed"), Some("model not applied")),
        ),
        (
            "conflict",
            json!({"seq": 7, "received": {"kind": "session_closed"}}),
            marker(MarkerKind::Conflict, Some("7"), Some(r#"{"kind":"session_closed"}"#)),
        ),
        (
            "hat_reassigned",
            json!({"from": "hat-a", "to": "hat-b"}),
            Marker {
                from: Some("hat-a".into()),
                to: Some("hat-b".into()),
                ..marker(MarkerKind::HatReassigned, None, None)
            },
        ),
    ];
    for (kind, body, expected) in cases {
        let items = fold(&[turn(1, "t1"), ev(2, kind, body.clone())], &none);
        assert_eq!(items.len(), 2, "{kind} {body}");
        assert_eq!(items[1].body, Body::Marker(expected), "{kind} {body}");
    }
}

/// The severity and text of the one `notice` marker an update makes.
fn notice(update: Value) -> (Option<String>, String) {
    let items = fold(&[acp(1, update)], &none);
    let [
        Item {
            body: Body::Marker(marker),
            ..
        },
    ] = items.as_slice()
    else {
        panic!("not one marker: {items:?}")
    };
    assert_eq!(marker.marker, MarkerKind::Notice);
    assert_eq!(marker.reset_at_ms, None);
    (marker.reason.clone(), marker.text.clone().expect("a notice has a text"))
}

/// ACP v2's `notice` (every v2 client gets it, whatever it announced): a
/// marker with its severity and its text, title first. A severity the fold
/// does not know, or none, reads as info.
#[test]
fn a_notice_is_a_marker_with_its_severity_and_text() {
    let limit = "You've hit your Fable limit · resets 4pm (UTC). Switch to another model, or manage usage credits at https://claude.ai/settings/usage?from=cc_cli_limit_message, to continue.";
    for (severity, reads) in [
        (json!("error"), "error"),
        (json!("warning"), "warning"),
        (json!("info"), "info"),
        (json!("catastrophe"), "info"),
        (json!(7), "info"),
        (Value::Null, "info"),
    ] {
        assert_eq!(
            notice(json!({"sessionUpdate": "notice", "severity": severity, "title": limit})),
            (Some(reads.into()), limit.into()),
            "{severity}"
        );
    }
    assert_eq!(
        notice(
            json!({"sessionUpdate": "notice", "severity": "warning", "title": " MCP server \"x\" failed to start ", "description": "Its tools are unavailable.\n"})
        ),
        (
            Some("warning".into()),
            "MCP server \"x\" failed to start\nIts tools are unavailable.".into()
        )
    );
    assert_eq!(
        notice(json!({"sessionUpdate": "notice", "severity": "info", "title": "", "description": "only this"})).1,
        "only this"
    );
}

#[test]
fn a_notices_text_is_capped() {
    let (_, text) =
        notice(json!({"sessionUpdate": "notice", "title": "é".repeat(LABEL_MAX_BYTES), "description": "why"}));
    assert_eq!(text, format!("{}\nwhy", "é".repeat(LABEL_MAX_BYTES / 2)));
    let (_, text) =
        notice(json!({"sessionUpdate": "notice", "title": "t", "description": "d".repeat(NOTE_MAX_BYTES * 2)}));
    assert_eq!(text.len(), NOTE_MAX_BYTES);
}

/// Nothing to read in it: kept as what it is, with its body.
#[test]
fn a_notice_with_no_text_is_unrecognised() {
    for update in [
        json!({"sessionUpdate": "notice", "severity": "error"}),
        json!({"sessionUpdate": "notice", "severity": "error", "title": "  ", "description": 5}),
    ] {
        assert_eq!(kinds(&fold(&[acp(1, update)], &none)), ["unrecognised"]);
    }
}

#[test]
fn the_sessions_own_state_makes_no_item() {
    for (kind, body) in [
        (
            "project_root",
            json!({"kind":"project_root", "project_root":"/projects/repository"}),
        ),
        (
            "session_started",
            json!({"kind": "session_started", "request_id": "r", "agent_session_id": "a"}),
        ),
        (
            "turn_started",
            json!({"kind": "turn_started", "request_id": "r", "turn_id": "t"}),
        ),
        ("config_applied", json!({"kind": "config_applied", "request_id": "r"})),
        (
            "git_state",
            json!({"kind": "git_state", "dirty": true, "worktree": false}),
        ),
        ("session_closed", json!({"kind": "session_closed"})),
        ("operator_parked", json!({})),
        (
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "completed"}),
        ),
    ] {
        assert_eq!(fold(&[ev(1, kind, body)], &none), [], "{kind}");
    }
    for update in [
        "available_commands_update",
        "usage_update",
        "session_info_update",
        "current_mode_update",
        "config_option_update",
        "token_usage",
    ] {
        assert_eq!(fold(&[acp(1, json!({"sessionUpdate": update}))], &none), [], "{update}");
    }
}

/// A `token_usage` (ACP v2: codex-acp 2.18.0 after every model call, with
/// no `model`; claude-agent-acp 0.120.1 with one; a native subagent's on
/// its own session) is a count, not conversation: no item, no break in a
/// run of text. An update of a kind the fold does not know is still shown.
#[test]
fn token_usage_makes_no_item_and_does_not_break_a_run() {
    let mut codex = acp(
        2,
        json!({"sessionUpdate": "token_usage", "usage": {"totalTokens": 43093, "inputTokens": 43068, "cachedReadTokens": 42752, "cachedWriteTokens": 0, "outputTokens": 25, "thoughtTokens": 0}}),
    );
    codex.body["indexed"] = json!({"acp_protocol": 2, "turn_id": "00000000-0000-7000-8000-000000000005"});
    let claude = acp(
        3,
        json!({"sessionUpdate": "token_usage", "model": "claude-opus-4-5-20251101", "usage": {"totalTokens": 1500, "inputTokens": 1400, "outputTokens": 100, "cachedReadTokens": 1000, "cachedWriteTokens": 200, "thoughtTokens": 10}}),
    );
    let mut subagent = acp(
        4,
        json!({"sessionUpdate": "token_usage", "usage": {"totalTokens": 5000, "inputTokens": 4900, "cachedReadTokens": 0, "cachedWriteTokens": 0, "outputTokens": 100}}),
    );
    subagent.body["payload"]["sessionId"] = json!("sub");
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "hello "),
            codex,
            claude,
            subagent,
            chunk(5, "agent_message_chunk", "world"),
            acp(6, json!({"sessionUpdate": "future_usage", "usage": {}})),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message", "unrecognised"]);
    assert_eq!(text(&items[0]), "hello world");
    let Body::Unrecognised(u) = &items[1].body else {
        panic!()
    };
    assert_eq!(u.update_kind, "acp_update/future_usage");
}

/// One Claude turn as claude-agent-acp 0.119.2 sends it over ACP v2 and
/// as 0.120.1 does (`token_usage` per model call, `cumulativeUsage` on the
/// `usage_update`, an idle with `_meta.quota` alone): the same items.
#[test]
fn a_claude_turn_folds_the_same_with_or_without_token_usage() {
    let count = json!({"totalTokens": 1500, "inputTokens": 200, "cachedInputTokens": 1000, "cachedWriteTokens": 200, "outputTokens": 100, "reasoningOutputTokens": 0});
    let quota = json!({"quota": {"token_count": count, "model_usage": [{"model": "claude-opus-4-5-20251101", "token_count": count}]}});
    let v2 = |id: i64, update: Value| {
        let mut event = acp(id, update);
        event.body["indexed"] = json!({"acp_protocol": 2, "turn_id": "t"});
        event
    };
    let ended = |id: i64| {
        ev(
            id,
            "turn_ended",
            json!({"kind": "turn_ended", "turn_id": "t", "outcome": "completed"}),
        )
    };
    let older = fold(
        &[
            turn(1, "t"),
            v2(
                2,
                json!({"sessionUpdate": "state_update", "state": "running", "background": []}),
            ),
            v2(
                3,
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
            ),
            v2(
                4,
                json!({"sessionUpdate": "usage_update", "used": 1500, "size": 200000, "cost": {"amount": 0.01, "currency": "USD"}}),
            ),
            v2(
                5,
                json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn", "background": [],
                "usage": {"inputTokens": 200, "outputTokens": 100, "totalTokens": 1500, "cachedReadTokens": 1000, "cachedWriteTokens": 200}, "_meta": quota}),
            ),
            ended(6),
        ],
        &none,
    );
    let newer = fold(
        &[
            turn(1, "t"),
            v2(
                2,
                json!({"sessionUpdate": "state_update", "state": "running", "background": []}),
            ),
            v2(
                3,
                json!({"sessionUpdate": "token_usage", "model": "claude-opus-4-5-20251101",
                "usage": {"totalTokens": 1500, "inputTokens": 1400, "outputTokens": 100, "cachedReadTokens": 1000, "cachedWriteTokens": 200, "thoughtTokens": 10}}),
            ),
            v2(
                4,
                json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
            ),
            v2(
                5,
                json!({"sessionUpdate": "usage_update", "used": 1500, "size": 200000, "cost": {"amount": 0.01, "currency": "USD"},
                "cumulativeUsage": {"totalTokens": 900000, "inputTokens": 800000, "outputTokens": 100000, "cachedReadTokens": 700000, "cachedWriteTokens": 50000, "models": []}}),
            ),
            v2(
                6,
                json!({"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn", "background": [], "_meta": quota}),
            ),
            ended(7),
        ],
        &none,
    );
    assert_eq!(kinds(&older), ["user_turn", "message"]);
    let strip = |items: &[Item]| {
        items
            .iter()
            .map(|item| (item.id.clone(), serde_json::to_value(&item.body).unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(&newer), strip(&older));
}

#[test]
fn cursor_metadata_does_not_render_or_interrupt_message_chunks() {
    let mut cursor = acp(
        2,
        json!({
            "sessionUpdate":"cursor_update", "cursorId":"before:message-1",
            "capabilities":{"fork":{}},
            "anchor":{"type":"user_message","messageId":"message-1","position":"before"}
        }),
    );
    cursor.body["indexed"]["acp_protocol"] = json!(2);
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "hello "),
            cursor,
            chunk(3, "agent_message_chunk", "world"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message"]);
    assert_eq!(text(&items[0]), "hello world");
}

#[test]
fn a_user_turn_carries_its_images_as_attachments() {
    let sha = "a".repeat(64);
    let items = fold(
        &[ev(
            1,
            "user_turn",
            json!({"turn_id": "t1", "content": [
                {"type": "text", "text": "what is this?"},
                {"type": "image", "mimeType": "image/png", "sha256": sha, "size": 75},
            ]}),
        )],
        &none,
    );
    let Body::UserTurn { content, truncated, .. } = &items[0].body else {
        panic!()
    };
    assert!(!truncated);
    assert_eq!(
        content[1],
        StoredBlock::Image {
            mime_type: "image/png".into(),
            sha256: sha,
            size: 75
        }
    );
}

#[test]
fn a_user_turn_it_cannot_read_still_starts_its_turn() {
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "a"),
            ev(2, "user_turn", json!({"turn_id": "t1", "content": "not blocks"})),
            chunk(3, "agent_message_chunk", "b"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message", "unrecognised", "message"]);
    assert_eq!(items[1].id, "t1:0");
    assert_eq!(items[2].id, "t1:1");
}

fn opened(id: i64, pending: &str, kind: &str) -> EventDto {
    ev(
        id,
        "pending_opened",
        json!({"kind": "pending_opened", "pending_id": pending,
               "indexed": {"pending": {"id": pending, "kind": kind, "option_ids": ["yes", "no"]}},
               "payload": {"toolCall": {"toolCallId": "c1", "title": "Write"},
                           "options": [{"optionId": "yes", "name": "Yes", "kind": "allow_once"},
                                       {"optionId": "no", "name": "No", "kind": "reject_once"}]}}),
    )
}

fn question(item: &Item) -> &Question {
    match &item.body {
        Body::Question(q) => q,
        other => panic!("not a question: {other:?}"),
    }
}

#[test]
fn a_questions_verdict_is_monotonic_and_answerable_comes_from_the_pending_set() {
    let open = |id: &str| id == "p1";
    let events = [
        turn(1, "t1"),
        opened(2, "p1", "permission"),
        ev(
            3,
            "answer_submitted",
            json!({"pending_id": "p1", "request_id": "r", "answer": {"option_id": "yes"}}),
        ),
        ev(
            4,
            "answer_result",
            json!({"kind": "answer_result", "pending_id": "p1", "request_id": "r", "delivered": true}),
        ),
        ev(
            5,
            "answer_result",
            json!({"kind": "answer_result", "pending_id": "p1", "request_id": "r", "delivered": false}),
        ),
        ev(
            6,
            "pending_resolved",
            json!({"kind": "pending_resolved", "pending_id": "p1", "resolution": "delivered"}),
        ),
        ev(
            7,
            "pending_cancelled",
            json!({"pending_id": "p1", "reason": "session_parked"}),
        ),
        // A verdict on a question asked before this fold: not its item.
        ev(
            8,
            "answer_result",
            json!({"kind": "answer_result", "pending_id": "elsewhere", "request_id": "r", "delivered": true}),
        ),
    ];
    let mut fold_state = Fold::new();
    let mut versions = Vec::new();
    for event in &events {
        fold_state.apply(event, &open);
        versions.extend(
            fold_state
                .take()
                .into_iter()
                .filter(|i| i.id == "question:p1")
                .map(|i| i.version),
        );
    }
    // The second verdict and the late cancel change nothing.
    assert_eq!(versions, [2, 3, 4, 6]);
    let items = fold(&events, &open);
    assert_eq!(items.len(), 2);
    let q = question(&items[1]);
    assert_eq!(items[1].id, "question:p1");
    assert_eq!(items[1].turn_id.as_deref(), Some("t1"));
    assert!(q.answerable, "from the set, not from the events");
    assert_eq!(
        (q.state, q.reason, q.answered, q.delivered),
        (PendingState::Delivered, None, true, Some(true))
    );
    let Request::Permission {
        options, tool_call_id, ..
    } = &q.request
    else {
        panic!()
    };
    assert_eq!(tool_call_id.as_deref(), Some("c1"));
    assert_eq!(options.len(), 2);
    // Withdrawn: cancelled with its reason.
    let items = fold(
        &[
            opened(1, "p2", "elicitation"),
            ev(
                2,
                "pending_resolved",
                json!({"kind": "pending_resolved", "pending_id": "p2", "resolution": "cancelled", "reason": "agent_withdrew"}),
            ),
        ],
        &none,
    );
    let q = question(&items[0]);
    assert_eq!(
        (q.state, q.reason, q.answerable),
        (PendingState::Cancelled, Some(PendingReason::AgentWithdrew), false)
    );
}

#[test]
fn a_question_from_the_collectors_record_matches_the_fold() {
    let events = [opened(1, "p1", "permission")];
    let folded = question(&fold(&events, &none)[0]).clone();
    let pending = PendingItem {
        pending_id: "p1".into(),
        session_id: "s".into(),
        kind: PendingKind::Permission,
        state: PendingState::Open,
        reason: None,
        turn_id: None,
        option_ids: Some(vec!["yes".into(), "no".into()]),
        payload: events[0].body["payload"].clone(),
        answered: false,
        delivered: None,
    };
    let mut from_record = Question::from_pending(&pending);
    assert!(from_record.answerable, "open and unanswered");
    from_record.answerable = false;
    assert_eq!(from_record, folded);
    let answered = PendingItem {
        answered: true,
        delivered: Some(true),
        ..pending.clone()
    };
    assert!(!Question::from_pending(&answered).answerable);
    // Answered, then cancelled before the host took the answer: the
    // collector marks it undelivered with no event, and the fold agrees.
    let events = [
        opened(1, "p1", "permission"),
        ev(
            2,
            "answer_submitted",
            json!({"pending_id": "p1", "request_id": "r", "answer": {"option_id": "yes"}}),
        ),
        ev(
            3,
            "pending_cancelled",
            json!({"pending_id": "p1", "reason": "session_parked"}),
        ),
    ];
    let folded = question(&fold(&events, &none)[0]).clone();
    let cancelled = PendingItem {
        state: PendingState::Cancelled,
        reason: Some(PendingReason::SessionParked),
        answered: true,
        delivered: Some(false),
        ..pending
    };
    assert_eq!(Question::from_pending(&cancelled), folded);
}

#[test]
fn what_the_fold_does_not_know_is_shown_never_dropped() {
    let hostile =
        json!({"sessionUpdate": "brand_new", "html": "<script>alert(1)</script>", "pad": "x".repeat(RAW_MAX_BYTES)});
    let events = [
        acp(
            1,
            json!({"sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "hi"}}),
        ),
        acp(2, hostile),
        ev(3, "operator_renamed", json!({"title": "new"})),
        acp(4, json!({"sessionUpdate": "tool_call"})),
        ev(5, "acp_update", json!({"kind": "acp_update"})),
        ev(6, "pending_opened", json!({"kind": "pending_opened"})),
        // An id past its cap is refused, not cut (decision 10, N-4).
        acp(
            7,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c".repeat(ID_MAX_BYTES + 1)}),
        ),
        opened(8, &"p".repeat(ID_MAX_BYTES + 1), "permission"),
    ];
    let items = fold(&events, &none);
    let unknown: Vec<(&str, bool)> = items
        .iter()
        .map(|i| match &i.body {
            Body::Unrecognised(u) => (u.update_kind.as_str(), u.truncated),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        unknown,
        [
            ("acp_update/user_message_chunk", false),
            ("acp_update/brand_new", true),
            ("operator_renamed", false),
            ("acp_update/tool_call", false),
            ("acp_update", false),
            ("pending_opened", false),
            ("acp_update/tool_call", false),
            ("pending_opened", false),
        ]
    );
    // The body as text, never a value; cut at its cap.
    let json = serde_json::to_value(&items[1]).unwrap();
    let raw = json["raw"].as_str().expect("raw is a string");
    assert_eq!(raw.len(), RAW_MAX_BYTES);
    assert!(raw.contains("<script>"));
}

#[test]
fn a_message_past_its_cap_is_cut_once_and_then_changes_nothing() {
    let half = "x".repeat(TEXT_MAX_BYTES / 2 + 1);
    let mut fold_state = Fold::new();
    fold_state.apply(&chunk(1, "agent_message_chunk", &half), &none);
    fold_state.apply(&chunk(2, "agent_message_chunk", &half), &none);
    let cut = fold_state.take();
    let Body::Message(m) = &cut[0].body else { panic!() };
    assert!(m.truncated);
    assert_eq!((m.text.len(), cut[0].version), (TEXT_MAX_BYTES, 2));
    assert!(!fold_state.apply(&chunk(3, "agent_message_chunk", "more"), &none));
    assert!(fold_state.take().is_empty());
}

#[test]
fn a_turn_past_its_item_budget_is_elided_once_but_its_questions_are_not() {
    let mut events = vec![turn(1, "t1")];
    let mut id = 2;
    for _ in 0..GROUP_MAX_ITEMS + 5 {
        events.push(ev(id, "brand_new_kind", json!({})));
        id += 1;
    }
    events.push(opened(id, "p1", "permission"));
    events.push(turn(id + 1, "t2"));
    events.push(ev(id + 2, "brand_new_kind", json!({})));
    let items = fold(&events, &none);
    let elided: Vec<&Item> = items
        .iter()
        .filter(|i| matches!(&i.body, Body::Marker(m) if m.marker == MarkerKind::Elided))
        .collect();
    assert_eq!(elided.len(), 1);
    let Body::Marker(m) = &elided[0].body else { panic!() };
    assert_eq!(m.reason.as_deref(), Some("items"));
    let in_t1 = items.iter().filter(|i| i.turn_id.as_deref() == Some("t1")).count();
    // The turn's prompt and its budget's items, the marker, the question.
    assert_eq!(in_t1, GROUP_MAX_ITEMS + 2);
    assert!(items.iter().any(|i| i.id == "question:p1"));
    // The next turn starts afresh.
    assert_eq!(items.iter().filter(|i| i.turn_id.as_deref() == Some("t2")).count(), 2);
}

#[test]
fn a_turn_past_its_byte_budget_is_elided() {
    // Items made big: each unknown update's text at its cap.
    let mut events = vec![turn(1, "t1")];
    let pad = "x".repeat(RAW_MAX_BYTES);
    let made = GROUP_MAX_BYTES / RAW_MAX_BYTES + 2;
    for i in 0..made as i64 {
        events.push(ev(i + 2, "brand_new_kind", json!({"pad": pad})));
    }
    let items = fold(&events, &none);
    assert!(made < GROUP_MAX_ITEMS);
    let last = items.last().unwrap();
    assert!(
        matches!(&last.body, Body::Marker(m) if m.marker == MarkerKind::Elided && m.reason.as_deref() == Some("bytes"))
    );
    // An item weighs 64, its id, its timestamp and its turn id, and its
    // kind's strings: the prompt its text and 16, an unknown update its
    // kind and its text. Each is made while the turn stays within budget.
    let ts = events[0].ts.len();
    let mut bytes = 64 + "t1:0".len() + ts + "t1".len() + "go".len() + 16;
    let mut kept = 0;
    loop {
        let id = format!("t1:{}", kept + 1);
        let weight = 64 + id.len() + ts + "t1".len() + "brand_new_kind".len() + RAW_MAX_BYTES;
        if bytes + weight > GROUP_MAX_BYTES {
            break;
        }
        bytes += weight;
        kept += 1;
    }
    assert!(kept < made);
    // The prompt, the updates within budget, the marker.
    assert_eq!(items.len(), 1 + kept + 1);
}

#[test]
fn a_question_past_its_turns_count_is_elided() {
    let mut events = vec![turn(1, "t1")];
    for i in 0..GROUP_MAX_QUESTIONS as i64 + 1 {
        events.push(opened(i + 2, &format!("p{i}"), "permission"));
    }
    let items = fold(&events, &none);
    let questions = items.iter().filter(|i| matches!(i.body, Body::Question(_))).count();
    assert_eq!(questions, GROUP_MAX_QUESTIONS);
    assert!(matches!(&items.last().unwrap().body, Body::Marker(m) if m.reason.as_deref() == Some("questions")));
}

#[test]
fn a_new_turn_keeps_only_its_own_items_in_memory() {
    let mut fold_state = Fold::new();
    for event in [
        turn(1, "t1"),
        chunk(2, "agent_message_chunk", "a"),
        acp(3, json!({"sessionUpdate": "tool_call", "toolCallId": "c1"})),
        turn(4, "t2"),
    ] {
        fold_state.apply(&event, &none);
    }
    assert_eq!(fold_state.current().len(), 1);
    assert_eq!(fold_state.turn(), Some("t2"));
    // What changed in the ended turn is still handed out once.
    assert_eq!(fold_state.take().len(), 4);
}

#[test]
fn an_empty_chunk_starts_no_message() {
    assert_eq!(
        fold(&[turn(1, "t1"), chunk(2, "agent_message_chunk", "")], &none).len(),
        1
    );
}

#[test]
fn a_question_asked_again_in_its_turn_changes_nothing() {
    let mut fold_state = Fold::new();
    fold_state.apply(&opened(1, "p1", "permission"), &none);
    fold_state.apply(
        &ev(
            2,
            "answer_submitted",
            json!({"pending_id": "p1", "request_id": "r", "answer": {"option_id": "yes"}}),
        ),
        &none,
    );
    fold_state.take();
    assert!(!fold_state.apply(&opened(3, "p1", "permission"), &none));
    let items = fold(
        &[
            opened(1, "p1", "permission"),
            ev(
                2,
                "answer_submitted",
                json!({"pending_id": "p1", "request_id": "r", "answer": {"option_id": "yes"}}),
            ),
            opened(3, "p1", "permission"),
        ],
        &none,
    );
    assert_eq!(items.len(), 1);
    assert!(question(&items[0]).answered);
}

#[test]
fn answerable_is_read_again_on_every_verdict() {
    let answered = std::cell::Cell::new(false);
    let open = |id: &str| id == "p1" && !answered.get();
    let mut fold_state = Fold::new();
    fold_state.apply(&opened(1, "p1", "permission"), &open);
    assert!(question(&fold_state.take()[0]).answerable);
    // Another device answered: the set no longer holds it.
    answered.set(true);
    fold_state.apply(
        &ev(
            2,
            "answer_submitted",
            json!({"pending_id": "p1", "request_id": "r", "answer": {"option_id": "yes"}}),
        ),
        &open,
    );
    let item = fold_state.take();
    assert!(!question(&item[0]).answerable);
    // A verdict that changes nothing but whether it can be answered still
    // raises the version.
    let still = std::cell::Cell::new(true);
    let flips = |_: &str| still.get();
    let mut fold_state = Fold::new();
    fold_state.apply(&opened(1, "p1", "permission"), &flips);
    fold_state.take();
    still.set(false);
    fold_state.apply(
        &ev(
            2,
            "answer_result",
            json!({"kind": "answer_result", "pending_id": "p1", "request_id": "r"}),
        ),
        &flips,
    );
    let item = fold_state.take();
    assert_eq!((item[0].version, question(&item[0]).answerable), (2, false));
}

#[test]
fn an_elided_turn_changes_its_items_no_more() {
    let mut events = vec![
        turn(1, "t1"),
        acp(
            2,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "status": "in_progress"}),
        ),
    ];
    let mut id = 3;
    for _ in 0..GROUP_MAX_ITEMS {
        events.push(ev(id, "brand_new_kind", json!({})));
        id += 1;
    }
    events.push(acp(
        id,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
    ));
    let items = fold(&events, &none);
    let tool = items.iter().find(|i| i.id == "t1:tool:c1").unwrap();
    assert_eq!(tool.version, 2);
}

#[test]
fn growing_items_past_the_byte_budget_elides_the_turn() {
    let mut events = vec![turn(1, "t1")];
    let calls = GROUP_MAX_BYTES / TEXT_MAX_BYTES + 1;
    for i in 0..calls as i64 {
        events.push(acp(
            i + 2,
            json!({"sessionUpdate": "tool_call", "toolCallId": format!("c{i}")}),
        ));
    }
    let output = "o".repeat(TEXT_MAX_BYTES);
    for i in 0..calls as i64 {
        events.push(acp(
            1000 + i,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": format!("c{i}"), "rawOutput": output}),
        ));
    }
    let items = fold(&events, &none);
    let marker = items.last().unwrap();
    assert!(
        matches!(&marker.body, Body::Marker(m) if m.marker == MarkerKind::Elided && m.reason.as_deref() == Some("bytes"))
    );
    // The update that went past is the last one that changed anything.
    let changed = items
        .iter()
        .filter(|i| i.version >= 1000 && matches!(i.body, Body::ToolCall(_)))
        .count();
    // Before the outputs: the prompt (64, id, timestamp, turn id, its text
    // and 16) and each call (64, id, timestamp, turn id, its tool call id).
    // Each output then adds its text, and the update that goes past the
    // budget still lands.
    let ts = events[0].ts.len();
    let base = 64
        + "t1:0".len()
        + ts
        + "t1".len()
        + "go".len()
        + 16
        + (0..calls)
            .map(|i| 64 + format!("t1:tool:c{i}").len() + ts + "t1".len() + format!("c{i}").len())
            .sum::<usize>();
    let expected = (GROUP_MAX_BYTES - base) / TEXT_MAX_BYTES + 1;
    assert!(expected < calls);
    assert_eq!(changed, expected);
}

/// Locality with elision (the re-confirmation's N-3): a session whose
/// middle turns are elided three ways folds the same from any turn's start.
#[test]
fn a_fold_from_any_turn_is_the_same_when_turns_are_elided() {
    let mut events = vec![turn(1, "t0"), chunk(2, "agent_message_chunk", "hi")];
    let mut id = 3;
    let mut push = |events: &mut Vec<EventDto>, kind: &str, body: Value| {
        events.push(ev(id, kind, body));
        id += 1;
    };
    // Elided by item count.
    push(&mut events, "user_turn", json!({"turn_id": "t1", "content": []}));
    for _ in 0..GROUP_MAX_ITEMS + 3 {
        push(&mut events, "brand_new_kind", json!({}));
    }
    // Elided by bytes, grown by changes.
    push(&mut events, "user_turn", json!({"turn_id": "t2", "content": []}));
    let calls = GROUP_MAX_BYTES / TEXT_MAX_BYTES + 1;
    let update = |call: String, output: Option<&str>| {
        let mut update = json!({"sessionUpdate": "tool_call_update", "toolCallId": call});
        if let Some(output) = output {
            update["rawOutput"] = json!(output);
        }
        json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "a", "update": update}})
    };
    for i in 0..calls {
        push(&mut events, "acp_update", update(format!("c{i}"), None));
    }
    let output = "o".repeat(TEXT_MAX_BYTES);
    for i in 0..calls {
        push(&mut events, "acp_update", update(format!("c{i}"), Some(&output)));
    }
    // Elided by question count.
    push(&mut events, "user_turn", json!({"turn_id": "t3", "content": []}));
    for i in 0..GROUP_MAX_QUESTIONS + 2 {
        let pending = format!("p{i}");
        push(
            &mut events,
            "pending_opened",
            json!({"pending_id": pending, "indexed": {"pending": {"id": pending, "kind": "elicitation"}}, "payload": {"mode": "form", "message": "?"}}),
        );
    }
    push(&mut events, "user_turn", json!({"turn_id": "t4", "content": []}));
    push(&mut events, "operator_resumed", json!({}));
    let whole = fold(&events, &none);
    let elided = whole
        .iter()
        .filter(|i| matches!(&i.body, Body::Marker(m) if m.marker == MarkerKind::Elided))
        .count();
    assert_eq!(elided, 3);
    for start in (0..events.len()).filter(|&i| events[i].kind == "user_turn") {
        let window = fold(&events[start..], &none);
        let turns: Vec<Option<&str>> = window.iter().map(|i| i.turn_id.as_deref()).collect();
        let expected: Vec<&Item> = whole.iter().filter(|i| turns.contains(&i.turn_id.as_deref())).collect();
        assert_eq!(window.iter().collect::<Vec<_>>(), expected, "from event {start}");
    }
}

#[test]
fn a_free_text_pairing_past_its_cap_pairs_with_nothing() {
    let key = "k".repeat(ID_MAX_BYTES + 1);
    let payload = json!({"mode": "form", "message": "m", "requestedSchema": {"properties": {
        "note": {"type": "string", "_meta": {"codex": {"questionId": key}}},
    }}});
    let Request::Elicitation { fields, .. } = hennery_view::question::elicitation(&payload) else {
        panic!()
    };
    assert_eq!(fields[0].pairing, None);
    // At its cap it still pairs.
    let key = "k".repeat(ID_MAX_BYTES);
    let payload = json!({"mode": "form", "message": "m", "requestedSchema": {"properties": {
        "note": {"type": "string", "_meta": {"codex": {"questionId": key, "role": "user_note"}}},
    }}});
    let Request::Elicitation { fields, .. } = hennery_view::question::elicitation(&payload) else {
        panic!()
    };
    assert_eq!(
        fields[0].pairing,
        Some(Pairing {
            with: key,
            kind: PairingKind::Note
        })
    );
}

#[test]
fn review_answer_cancellation_reopens_only_undelivered_open_questions() {
    let opened = ev(
        2,
        "pending_opened",
        json!({"pending_id":"q","indexed":{"pending":{"id":"q","kind":"elicitation"}},"payload":{}}),
    );
    let mut f = Fold::new();
    f.apply(&opened, &none);
    f.apply(&ev(3, "answer_submitted", json!({"pending_id":"q"})), &none);
    f.take();
    assert!(f.apply(&ev(4, "answer_cancelled", json!({"pending_id":"q"})), &none));
    let changed = f.take();
    assert_eq!(changed.len(), 1);
    let Body::Question(q) = &changed[0].body else { panic!() };
    assert!(!q.answered && q.delivered.is_none());
    assert_eq!(changed[0].version, 4);
    f.apply(&ev(5, "answer_submitted", json!({"pending_id":"q"})), &none);
    f.apply(
        &ev(6, "answer_result", json!({"pending_id":"q","delivered":true})),
        &none,
    );
    f.take();
    f.apply(&ev(7, "answer_cancelled", json!({"pending_id":"q"})), &none);
    let Body::Question(q) = &f.current().get("question:q").unwrap().body else {
        panic!()
    };
    assert!(
        q.answered && q.delivered == Some(true),
        "delivered answers never reopen"
    );
    let mut f = Fold::new();
    f.apply(&opened, &none);
    f.apply(&ev(3, "answer_submitted", json!({"pending_id":"q"})), &none);
    f.apply(
        &ev(
            4,
            "pending_cancelled",
            json!({"pending_id":"q","reason":"host_restarted"}),
        ),
        &none,
    );
    f.take();
    assert!(!f.apply(&ev(5, "answer_cancelled", json!({"pending_id":"q"})), &none));
    let Body::Question(q) = &f.current().get("question:q").unwrap().body else {
        panic!()
    };
    assert_eq!(q.state, PendingState::Cancelled);
    assert!(
        q.answered && q.delivered == Some(false),
        "terminal questions never reopen"
    );
}

#[test]
fn confirmed_steering_adds_operator_input_without_resetting_the_group() {
    let items = fold(
        &[
            turn(1, "original"),
            chunk(2, "agent_message_chunk", "before"),
            ev(
                3,
                "steering_result",
                json!({"request_id":"r","outcome":{"kind":"injected"}}),
            ),
            ev(
                4,
                "user_steering",
                json!({"turn_id":"original","content":[{"type":"text","text":"steer"}],"origin":{"kind":"operator"}}),
            ),
            chunk(5, "agent_message_chunk", "after"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["user_turn", "message", "user_turn", "message"]);
    assert_eq!(items[2].id, "original:2");
    assert_eq!(serde_json::to_value(&items[2]).unwrap()["content"][0]["text"], "steer");
    assert!(items.iter().all(|i| i.turn_id.as_deref() == Some("original")));
}

#[test]
fn native_entities_patch_stream_and_seed_without_becoming_root_messages() {
    let mut f = Fold::new();
    let a = acp(
        1,
        json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Scout","state":{"state":"idle","stopReason":"end_turn","background":[]}}),
    );
    f.apply(&a, &none);
    let (seed, _) = f.entity_state(&a).expect("native child is projected");
    let v = serde_json::to_value(&seed).unwrap();
    assert_eq!(v["kind"], "subagent");
    assert_eq!(v["state"]["background_active"], 0);
    let mut patch = acp(
        2,
        json!({"sessionUpdate":"subagent_update","sessionId":"child","state":null}),
    );
    patch.body["_view_seed"] = serde_json::to_value(seed).unwrap();
    let mut partial = Fold::new();
    partial.apply(&patch, &none);
    let v = serde_json::to_value(partial.entity_state(&patch).unwrap().0).unwrap();
    assert_eq!(v["title"], "Scout");
    assert!(v["state"].is_null());
    let m = acp(
        3,
        json!({"sessionUpdate":"session_message_chunk","messageId":"m","content":{"type":"text","text":"hello"}}),
    );
    f.apply(&m, &none);
    let p = acp(
        4,
        json!({"sessionUpdate":"session_message","messageId":"m","senderSessionId":"child","recipientSessionId":"parent"}),
    );
    f.apply(&p, &none);
    let v = serde_json::to_value(f.entity_state(&p).unwrap().0).unwrap();
    assert_eq!(v["kind"], "session_message");
    assert_eq!(v["content"][0]["text"], "hello");
    assert_eq!(v["sender_session_id"], "child");
}

#[test]
fn native_messages_preserve_unknown_blocks_clear_and_scope_lineages() {
    let mut f = Fold::new();
    let a = acp(
        1,
        json!({"sessionUpdate":"session_message","messageId":"m","senderMessageId":"out","content":[{"type":"future","value":"evidence"}]}),
    );
    f.apply(&a, &none);
    let v = serde_json::to_value(f.entity_state(&a).unwrap().0).unwrap();
    assert_eq!(v["content"][0]["type"], "other");
    assert!(v["content"][0]["raw"].as_str().unwrap().contains("evidence"));
    let mut b = acp(2, json!({"sessionUpdate":"session_message","messageId":"m"}));
    b.body["payload"]["sessionId"] = json!("b");
    f.apply(&b, &none);
    assert_ne!(f.entity_state(&a).unwrap().0.id, f.entity_state(&b).unwrap().0.id);
    let clear = acp(
        3,
        json!({"sessionUpdate":"session_message","messageId":"m","content":null,"senderMessageId":null}),
    );
    f.apply(&clear, &none);
    let v = serde_json::to_value(f.entity_state(&clear).unwrap().0).unwrap();
    assert!(v["content"].is_null());
    assert!(v["sender_message_id"].is_null());
}

#[test]
fn native_child_snapshots_replace_and_message_content_is_bounded() {
    let mut f = Fold::new();
    let first = acp(
        1,
        json!({"sessionUpdate":"subagent_update","sessionId":"child","title":"Scout","description":"purpose","state":{"state":"idle","stopReason":"end_turn","background":[]}}),
    );
    f.apply(&first, &none);
    let running = acp(
        2,
        json!({"sessionUpdate":"subagent_update","sessionId":"child","title":null,"state":{"state":"running"}}),
    );
    f.apply(&running, &none);
    let v = serde_json::to_value(f.entity_state(&running).unwrap().0).unwrap();
    assert!(v["title"].is_null());
    assert_eq!(v["description"], "purpose");
    assert_eq!(v["state"]["state"], "running");
    assert!(v["state"]["stop_reason"].is_null());
    assert!(v["state"]["background_active"].is_null());
    let initial = acp(
        3,
        json!({"sessionUpdate":"session_message","messageId":"m","content":[]}),
    );
    f.apply(&initial, &none);
    for id in 4..100 {
        f.apply(
            &acp(
                id,
                json!({"sessionUpdate":"session_message_chunk","messageId":"m","content":{"type":"future","value":"x"}}),
            ),
            &none,
        );
    }
    let v = serde_json::to_value(f.entity_state(&initial).unwrap().0).unwrap();
    assert_eq!(
        v["content"].as_array().unwrap().len(),
        hennery_view::cap::CONTENT_MAX_BLOCKS
    );
    assert_eq!(v["truncated"], true);
    let malformed = acp(
        101,
        json!({"sessionUpdate":"session_message","messageId":"m","content":"evidence"}),
    );
    f.apply(&malformed, &none);
    assert!(f.take().iter().any(|i| matches!(i.body, Body::Unrecognised(_))));
}

#[test]
fn native_streamed_text_does_not_spend_one_block_per_fragment() {
    let mut fold = Fold::new();
    let first = acp(
        1,
        json!({"sessionUpdate":"session_message_chunk","messageId":"stream","content":{"type":"text","text":"x"}}),
    );
    for id in 1..=100 {
        let mut event = first.clone();
        event.event_id = id;
        fold.apply(&event, &none);
    }
    let value = serde_json::to_value(fold.entity_state(&first).unwrap().0).unwrap();
    let text: String = value["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|block| block["text"].as_str())
        .collect();
    assert_eq!(text, "x".repeat(100));
    assert_eq!(value["truncated"], false);
    fold.apply(
        &acp(101, json!({"sessionUpdate":"session_message_chunk","messageId":"stream","content":{"type":"text","text":"é".repeat(hennery_view::cap::TEXT_MAX_BYTES)}})),
        &none,
    );
    let value = serde_json::to_value(fold.entity_state(&first).unwrap().0).unwrap();
    assert_eq!(
        value["content"][0]["text"].as_str().unwrap().len(),
        hennery_view::cap::TEXT_MAX_BYTES
    );
    assert_eq!(value["truncated"], true);
}

/// A stored entity seed from before items named their subagent: read
/// back by a child's event, the item is the child's all the same. Whose
/// an item is comes from the event that reads it back, never from the
/// snapshot (the review's P1: the snapshot made a child's text the
/// root's again after a turn boundary).
#[test]
fn a_seed_without_a_subagent_is_the_childs_when_a_childs_event_reads_it_back() {
    let mut first = child(
        acp(
            2,
            json!({"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":"child "}}),
        ),
        "sub",
    );
    first.body["indexed"]["acp_protocol"] = json!(2);
    first.body["_view_entity_prefix"] = json!("lineage");
    let mut a = Fold::new();
    a.apply(&turn(1, "A"), &none);
    a.apply(&first, &none);
    let (mut seed, _) = a.entity_state(&first).unwrap();
    assert_eq!(subagent_of(&seed), Some("sub"));
    // Stored before `Item.subagent` existed.
    seed.subagent = None;
    let mut more = child(
        acp(
            4,
            json!({"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":"more"}}),
        ),
        "sub",
    );
    more.body["indexed"]["acp_protocol"] = json!(2);
    more.body["_view_entity_prefix"] = json!("lineage");
    more.body["_view_seed"] = serde_json::to_value(&seed).unwrap();
    let mut b = Fold::new();
    b.apply(&turn(3, "B"), &none);
    b.apply(&more, &none);
    let items = b.take();
    let item = items.iter().find(|i| i.id == seed.id).unwrap();
    assert_eq!(subagent_of(item), Some("sub"));
    assert_eq!(text(item), "child more");
}

/// Two terminals with the same id, the root's and a child's, neither
/// enriched with an entity prefix: the child's is keyed under its
/// lineage, as its enriched events would be, and the root's keeps the
/// id events without a session id always had.
#[test]
fn a_childs_terminal_without_a_prefix_does_not_overwrite_the_roots() {
    let root = acp(
        2,
        json!({"sessionUpdate":"terminal_update","terminalId":"1","command":"root cmd"}),
    );
    let sub = child(
        acp(
            3,
            json!({"sessionUpdate":"terminal_update","terminalId":"1","command":"child cmd"}),
        ),
        "sub",
    );
    let items = fold(&[turn(1, "t1"), root, sub], &none);
    let terminals: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.body {
            Body::Terminal { command, .. } => Some((i.id.as_str(), subagent_of(i), command.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(terminals.len(), 2, "{terminals:?}");
    assert_eq!(terminals[0], ("acp:v2:terminal:1", None, Some("root cmd")));
    assert_eq!(terminals[1].1, Some("sub"));
    assert_eq!(terminals[1].2, Some("child cmd"));
    assert_ne!(terminals[0].0, terminals[1].0);
}

/// A subagent's update: under the child's session id, marked by the
/// collector as a child's (`_view_child`), as `acp_view::Roots` marks it.
fn child(mut event: EventDto, id: &str) -> EventDto {
    event.body["payload"]["sessionId"] = json!(id);
    event.body["_view_child"] = json!(id);
    event
}

fn subagent_of(item: &Item) -> Option<&str> {
    item.subagent.as_deref()
}

/// Grok Build 1.0.116 streams a background subagent's text as
/// `agent_message_chunk` under the subagent's session id, without a
/// `messageId` and over ACP v1. Marked as a child's, the chunk starts the
/// child's own run: the root's message stays whole, with the child's
/// entry after it (the order items first appeared), and the child's items
/// name the subagent they are of.
#[test]
fn a_marked_childs_chunk_makes_its_own_message_and_leaves_the_roots_whole() {
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "root "),
            child(chunk(2, "agent_message_chunk", "[child] "), "sub"),
            chunk(3, "agent_message_chunk", "goes on"),
            child(chunk(4, "agent_message_chunk", "more"), "sub"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message", "message"]);
    assert_eq!(text(&items[0]), "root goes on");
    assert_eq!(text(&items[1]), "[child] more");
    assert_eq!(subagent_of(&items[0]), None);
    assert_eq!(subagent_of(&items[1]), Some("sub"));
    assert_eq!(items[1].first_event_id, 2);
}

/// The collector marks a child by the session's roots; an update it did
/// not mark is the root's, whatever its session id: nothing of the root's
/// is ever hidden by a missing root.
#[test]
fn an_unmarked_update_under_another_session_id_is_the_roots() {
    let mut other = chunk(2, "agent_message_chunk", "[child] ");
    other.body["payload"]["sessionId"] = json!("sub");
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "root "),
            other,
            chunk(3, "agent_message_chunk", "goes on"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message"]);
    assert_eq!(text(&items[0]), "root [child] goes on");
    assert_eq!(subagent_of(&items[0]), None);
}

/// A notice from a subagent's session is the subagent's: shown, named as
/// its own, and it cuts the child's text, never the root's message.
#[test]
fn a_childs_notice_is_the_childs_and_leaves_the_roots_message_whole() {
    let said = |id, title: &str| {
        acp(
            id,
            json!({"sessionUpdate": "notice", "severity": "error", "title": title}),
        )
    };
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "root "),
            child(chunk(2, "agent_message_chunk", "[child] "), "sub"),
            child(said(3, "the child's limit"), "sub"),
            chunk(4, "agent_message_chunk", "goes on"),
            child(chunk(5, "agent_message_chunk", "[after]"), "sub"),
            said(6, "the root's limit"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message", "message", "marker", "message", "marker"]);
    assert_eq!(text(&items[0]), "root goes on");
    let notices: Vec<_> = items
        .iter()
        .filter_map(|item| match &item.body {
            Body::Marker(marker) => Some((marker.marker, marker.text.as_deref(), subagent_of(item))),
            _ => None,
        })
        .collect();
    assert_eq!(
        notices,
        [
            (MarkerKind::Notice, Some("the child's limit"), Some("sub")),
            (MarkerKind::Notice, Some("the root's limit"), None),
        ]
    );
}

/// Two subagents at once: each has its own run, and each run is whole.
#[test]
fn two_children_keep_their_own_runs() {
    let items = fold(
        &[
            child(chunk(1, "agent_message_chunk", "a1 "), "sub-a"),
            child(chunk(2, "agent_message_chunk", "b1 "), "sub-b"),
            child(chunk(3, "agent_message_chunk", "a2"), "sub-a"),
            child(chunk(4, "agent_thought_chunk", "b thinks"), "sub-b"),
            child(chunk(5, "agent_message_chunk", "b2"), "sub-b"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["message", "message", "thinking", "message"]);
    assert_eq!(text(&items[0]), "a1 a2");
    assert_eq!(text(&items[1]), "b1 ");
    assert_eq!(text(&items[3]), "b2");
    assert_eq!(subagent_of(&items[2]), Some("sub-b"));
}

/// An update breaks the run of its own lineage alone: a child's tool call
/// between the child's chunks splits the child's text, as the root's
/// tool call splits the root's, and neither splits the other's. A
/// collector event (a turn's end) breaks every run.
#[test]
fn an_update_breaks_its_own_lineages_run_alone() {
    let call = |id: i64, call: &str| {
        acp(
            id,
            json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Read", "status": "pending"}),
        )
    };
    let items = fold(
        &[
            chunk(1, "agent_message_chunk", "root "),
            child(chunk(2, "agent_message_chunk", "c1 "), "sub"),
            child(call(3, "c-call"), "sub"),
            child(chunk(4, "agent_message_chunk", "c2"), "sub"),
            chunk(5, "agent_message_chunk", "goes on"),
            call(6, "r-call"),
            chunk(7, "agent_message_chunk", "root again"),
            child(chunk(8, "agent_message_chunk", " c3"), "sub"),
            ev(
                9,
                "turn_ended",
                json!({"kind": "turn_ended", "turn_id": "t", "outcome": "cancelled"}),
            ),
            chunk(10, "agent_message_chunk", "after"),
            child(chunk(11, "agent_message_chunk", "c4"), "sub"),
        ],
        &none,
    );
    assert_eq!(
        kinds(&items),
        [
            "message",
            "message",
            "tool_call",
            "message",
            "tool_call",
            "message",
            "marker",
            "message",
            "message"
        ]
    );
    assert_eq!(text(&items[0]), "root goes on");
    assert_eq!(text(&items[1]), "c1 ");
    assert_eq!(text(&items[3]), "c2 c3");
    assert_eq!(text(&items[5]), "root again");
    assert_eq!(text(&items[7]), "after");
    assert_eq!(text(&items[8]), "c4");
    assert_eq!(subagent_of(&items[2]), Some("sub"));
    assert_eq!(subagent_of(&items[4]), None);
}

/// A child's tool call with the root's `toolCallId` (ACP v1, where the id
/// has no session in it) is its own item, and its updates stay its own.
#[test]
fn a_childs_tool_call_does_not_overwrite_the_roots_in_v1() {
    let call = |id: i64, title: &str| {
        acp(
            id,
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": title, "status": "pending"}),
        )
    };
    let done = |id: i64| {
        acp(
            id,
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
        )
    };
    let items = fold(
        &[
            call(1, "root call"),
            child(call(2, "child call"), "sub"),
            child(done(3), "sub"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["tool_call", "tool_call"]);
    let calls: Vec<&hennery_view::ToolCall> = items
        .iter()
        .map(|i| match &i.body {
            Body::ToolCall(c) => c,
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(calls[0].title.as_deref(), Some("root call"));
    assert_eq!(calls[0].status.as_deref(), Some("pending"));
    assert_eq!(calls[1].title.as_deref(), Some("child call"));
    assert_eq!(calls[1].status.as_deref(), Some("completed"));
    assert_ne!(items[0].id, items[1].id);
    assert_eq!(subagent_of(&items[1]), Some("sub"));
}

/// A child's plan is its own item: the root's plan is not replaced.
#[test]
fn a_childs_plan_does_not_replace_the_roots() {
    let plan = |id: i64, step: &str| {
        acp(
            id,
            json!({"sessionUpdate": "plan", "entries": [{"content": step, "priority": "high", "status": "pending"}]}),
        )
    };
    let items = fold(
        &[
            turn(1, "t1"),
            plan(2, "root step"),
            child(plan(3, "child step"), "sub"),
            plan(4, "root step 2"),
        ],
        &none,
    );
    assert_eq!(kinds(&items), ["user_turn", "plan", "plan"]);
    let steps = |item: &Item| match &item.body {
        Body::Plan { entries, .. } => entries.iter().map(|e| e.content.clone()).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(steps(&items[1]), ["root step 2"]);
    assert_eq!(steps(&items[2]), ["child step"]);
    assert_eq!(subagent_of(&items[1]), None);
    assert_eq!(subagent_of(&items[2]), Some("sub"));
}

/// A permission a child's tool call asks for is a `pending_opened` of the
/// collector's: a question, shown as today, the root's to answer.
#[test]
fn a_childs_question_is_shown_as_today() {
    let items = fold(
        &[
            turn(1, "t1"),
            child(
                acp(
                    2,
                    json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Write", "status": "pending"}),
                ),
                "sub",
            ),
            opened(3, "p1", "permission"),
        ],
        &|id: &str| id == "p1",
    );
    assert_eq!(kinds(&items), ["user_turn", "tool_call", "question"]);
    assert_eq!(question(&items[2]).pending_id, "p1");
    assert_eq!(subagent_of(&items[2]), None);
    assert_eq!(subagent_of(&items[1]), Some("sub"));
}

#[test]
fn v2_plan_removal_adds_only_scoped_empty_snapshots_in_its_turn() {
    let v2 = |id, session, update| {
        let mut event = acp(id, update);
        event.body["payload"]["sessionId"] = json!(session);
        event.body["indexed"]["acp_protocol"] = json!(2);
        event
    };
    let plan = v2(
        2,
        "root",
        json!({
            "sessionUpdate": "plan_update", "plan": {"planId": "p", "entries": [{"content": "step"}]}
        }),
    );
    let remove = |id, session, key| v2(id, session, json!({"sessionUpdate":"plan_removed","planId":key}));
    let mut f = Fold::new();
    for event in [turn(1, "t1"), plan, turn(3, "t2")] {
        f.apply(&event, &none);
    }
    let before = f.take();
    assert!(f.apply(&remove(4, "root", "unknown"), &none));
    assert!(f.apply(&remove(5, "child", "p"), &none));
    assert!(f.apply(&remove(6, "root", "p"), &none));
    assert!(!f.apply(&remove(7, "root", "p"), &none));
    let after = f.take();
    assert_eq!(after.len(), 3);
    let Body::Plan { plan_key: root, .. } = &before[1].body else {
        panic!("root plan")
    };
    for (index, item) in after.iter().enumerate() {
        assert_eq!(item.turn_id.as_deref(), Some("t2"));
        let Body::Plan { plan_key, entries, .. } = &item.body else {
            panic!("plan snapshot")
        };
        assert!(entries.is_empty());
        assert_eq!(plan_key == root, index == 2);
    }
}

#[test]
fn compaction_chunks_and_status_update_the_same_item() {
    let events = [
        acp(
            1,
            json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"orphan","content":{"type":"text","text":"ignored"}}),
        ),
        acp(
            2,
            json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"in_progress"}),
        ),
        acp(
            3,
            json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"text","text":"first "}}),
        ),
        acp(
            4,
            json!({"sessionUpdate":"compaction_summary_chunk","compactionId":"c","content":{"type":"text","text":"second"}}),
        ),
        acp(
            5,
            json!({"sessionUpdate":"compaction_update","compactionId":"c","status":"completed"}),
        ),
    ];
    let items = fold(&events, &none);
    assert_eq!(kinds(&items), ["compaction"]);
    let item = serde_json::to_value(&items[0]).unwrap();
    assert_eq!(item["first_event_id"], 2);
    assert_eq!(item["status"], "completed");
    assert_eq!(item["summary"], "first second");

    let replacement = acp(
        6,
        json!({"sessionUpdate":"compaction_update","compactionId":"c","summary":[{"type":"text","text":"final"}]}),
    );
    let clear = acp(
        7,
        json!({"sessionUpdate":"compaction_update","compactionId":"c","summary":null}),
    );
    let mut f = Fold::new();
    for event in &events {
        f.apply(event, &none);
    }
    f.take();
    f.apply(&replacement, &none);
    let item = serde_json::to_value(&f.take()[0]).unwrap();
    assert_eq!(item["status"], "completed");
    assert_eq!(item["summary"], "final");
    f.apply(&clear, &none);
    assert_eq!(serde_json::to_value(&f.take()[0]).unwrap()["summary"], "");
}

#[test]
fn old_view_indexes_are_invalidated() {
    assert_eq!(hennery_view::FOLD_VERSION, 14);
}
