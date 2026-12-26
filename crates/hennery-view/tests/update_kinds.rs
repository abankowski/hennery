//! `update-kinds.json` against the fold: the one list of ACP `sessionUpdate`
//! kinds Hennery knows (`packaging/update_kinds.py` reads the same file to
//! check the pinned adapters). Each entry's sample is folded under ACP v2:
//! a `handled` kind makes an item that is not `unrecognised`, a `silent` one
//! makes nothing, an `unhandled` one makes exactly the `unrecognised` item
//! the list says it does. A kind the list does not name is `unrecognised`.

use hennery_proto::rest::EventDto;
use hennery_view::fold::SILENT_UPDATES;
use hennery_view::{Body, fold};
use serde_json::{Value, json};

const LIST: &str = include_str!("../update-kinds.json");

fn kinds() -> serde_json::Map<String, Value> {
    let list: Value = serde_json::from_str(LIST).expect("update-kinds.json is JSON");
    assert_eq!(list["schema"], 1);
    list["kinds"].as_object().expect("a `kinds` object").clone()
}

fn event(kind: &str, sample: &Value) -> EventDto {
    let mut update = sample.clone();
    update["sessionUpdate"] = json!(kind);
    EventDto {
        event_id: 1,
        session_id: "s".into(),
        host_seq: None,
        kind: "acp_update".into(),
        body: json!({
            "kind": "acp_update",
            "indexed": {"acp_protocol": 2},
            "payload": {"sessionId": "a", "update": update}
        }),
        ts: "2026-12-26T20:00:00.000Z".into(),
    }
}

fn none(_: &str) -> bool {
    false
}

fn unrecognised_kinds(items: &[hennery_view::Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match &item.body {
            Body::Unrecognised(u) => Some(u.update_kind.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn every_listed_kind_folds_as_its_status_says() {
    let kinds = kinds();
    assert!(!kinds.is_empty());
    for (kind, entry) in &kinds {
        let status = entry["status"].as_str().unwrap_or_else(|| panic!("{kind}: a status"));
        let sample = entry.get("sample").unwrap_or_else(|| panic!("{kind}: a sample"));
        assert!(sample.is_object(), "{kind}: the sample is an object");
        assert!(
            sample.get("sessionUpdate").is_none(),
            "{kind}: the sample leaves `sessionUpdate` to the key"
        );
        let items = fold(&[event(kind, sample)], &none);
        let unrecognised = unrecognised_kinds(&items);
        match status {
            "handled" => {
                assert!(!items.is_empty(), "{kind}: handled, so its sample makes an item");
                assert!(
                    unrecognised.is_empty(),
                    "{kind}: handled, yet unrecognised: {unrecognised:?}"
                );
                assert!(entry.get("reason").is_none(), "{kind}: a handled kind needs no reason");
            }
            "silent" => {
                assert!(items.is_empty(), "{kind}: silent, yet it made {items:?}");
                assert!(
                    entry["reason"].as_str().is_some_and(|r| !r.is_empty()),
                    "{kind}: silent kinds say why"
                );
            }
            "unhandled" => {
                assert_eq!(items.len(), 1, "{kind}: unhandled, so exactly one item");
                assert_eq!(
                    unrecognised,
                    [format!("acp_update/{kind}")],
                    "{kind}: unhandled, so unrecognised"
                );
                assert!(
                    entry["reason"].as_str().is_some_and(|r| !r.is_empty()),
                    "{kind}: unhandled kinds say why"
                );
            }
            other => panic!("{kind}: unknown status {other:?}"),
        }
    }
}

#[test]
fn the_folds_silent_list_is_listed_as_silent() {
    let kinds = kinds();
    for kind in SILENT_UPDATES {
        assert_eq!(
            kinds[kind]["status"], "silent",
            "{kind}: in SILENT_UPDATES, so silent on the list"
        );
    }
}

#[test]
fn a_kind_the_list_does_not_name_is_unrecognised() {
    let kinds = kinds();
    for kind in ["token_usage_from_the_future", "something_else"] {
        assert!(!kinds.contains_key(kind));
        let items = fold(&[event(kind, &json!({"a": 1}))], &none);
        assert_eq!(unrecognised_kinds(&items), [format!("acp_update/{kind}")]);
    }
}

#[test]
fn the_list_is_sorted_and_its_names_are_wire_names() {
    let kinds = kinds();
    let names: Vec<&String> = kinds.keys().collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "keys sorted: diffs stay small");
    for name in names {
        assert!(
            name.len() <= 64
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit()),
            "{name}: a `sessionUpdate` name"
        );
    }
}
