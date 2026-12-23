// The session list's tab counts and the hat switch's badges (redesign
// 2026-12 §4, §11.6): the server's, within a hat, every page.
use hennery_proto::frames::{Indexed, ParkReason, PendingExtract, PendingKind, SessionBody};
use hennery_sessions::store::Store;
use serde_json::json;

fn start(store: &Store, id: &str, hat: &str) {
    store.create_session(id, "host", "fake", "/tmp", hat, None).unwrap();
    store
        .ingest(id, 1, &SessionBody::session_started("start", "agent"))
        .unwrap();
}
fn run(store: &Store, id: &str) {
    let turn = format!("{id}-t1");
    assert!(
        store
            .open_turn(id, &turn, &[json!({"type":"text","text":"work"})])
            .unwrap()
    );
    store
        .ingest(
            id,
            2,
            &SessionBody::TurnStarted {
                request_id: turn.clone(),
                turn_id: turn,
            },
        )
        .unwrap();
}
fn ask(store: &Store, id: &str) {
    run(store, id);
    let pending = format!("{id}-permission");
    store
        .ingest(
            id,
            3,
            &SessionBody::PendingOpened {
                pending_id: pending.clone(),
                indexed: Indexed {
                    pending: Some(Box::new(PendingExtract {
                        id: pending,
                        kind: PendingKind::Permission,
                        option_ids: Some(vec!["allow".into()]),
                        title: None,
                    })),
                    ..Indexed::default()
                },
                payload: json!({"toolCall":{"toolCallId":"call"}}),
            },
        )
        .unwrap();
}

#[test]
fn tab_counts_follow_the_hat_and_count_each_session_once() {
    let store = Store::open_in_memory().unwrap();
    start(&store, "idle", "work");
    start(&store, "running", "work");
    run(&store, "running");
    start(&store, "asks", "work");
    ask(&store, "asks");
    start(&store, "asks-at-home", "home");
    ask(&store, "asks-at-home");
    start(&store, "parked", "home");
    store
        .ingest(
            "parked",
            2,
            &SessionBody::SessionParked {
                reason: ParkReason::Idle,
            },
        )
        .unwrap();
    start(&store, "failed", "work");
    store.mark_failed("failed", "adapter_failed").unwrap();

    let all = store.list_counts(None).unwrap();
    assert_eq!(
        (all.waiting, all.running, all.background, all.parked, all.failed),
        (2, 1, 0, 1, 1)
    );
    assert_eq!(all.waiting, store.operator_waiting_count(None).unwrap());
    let work = store.list_counts(Some("work")).unwrap();
    assert_eq!((work.waiting, work.running, work.parked, work.failed), (1, 1, 0, 1));
    let home = store.list_counts(Some("home")).unwrap();
    assert_eq!((home.waiting, home.running, home.parked, home.failed), (1, 0, 1, 0));
    assert_eq!(store.list_counts(Some("nobody")).unwrap(), Default::default());

    let hats = store.hats_waiting().unwrap();
    assert_eq!(
        hats.iter().map(|h| (h.hat_id.as_str(), h.waiting)).collect::<Vec<_>>(),
        [("home", 1), ("work", 1)]
    );
}

#[test]
fn a_summary_page_carries_the_counts() {
    let page: hennery_view::api::SummaryPage = serde_json::from_value(json!({
        "sessions": [], "revision": 1, "epoch": "e", "waiting": 2,
        "counts": {"waiting": 2, "running": 1, "background": 0, "parked": 0, "failed": 0},
        "hats_waiting": [{"hat_id": "work", "waiting": 2}]
    }))
    .unwrap();
    assert_eq!(page.counts.as_ref().map(|c| c.running), Some(1));
    assert_eq!(page.hats_waiting[0].waiting, 2);
    // An older collector's page, without them, still reads.
    let old: hennery_view::api::SummaryPage =
        serde_json::from_value(json!({"sessions": [], "revision": 1, "epoch": "e", "waiting": 0})).unwrap();
    assert!(old.counts.is_none() && old.hats_waiting.is_empty());
}
