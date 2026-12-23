// What a delete leaves behind (redesign 2026-12 §5, §11.5): a tombstone is
// told apart from an id that never was a session, and remembers the
// managed worktree its session worked in while that worktree is kept.
use hennery_proto::frames::SessionBody;
use hennery_sessions::store::{Deletion, Store};
use hennery_sessions::workspaces::WorkspaceRegistration;
use rusqlite::Connection;

/// `id` on `host` in `cwd`, started and closed.
fn closed(store: &Store, id: &str, cwd: &str) {
    store.create_session(id, "h1", "claude", cwd, "hat-1", None).unwrap();
    store.ingest(id, 1, &SessionBody::session_started("r0", "a0")).unwrap();
    store.close_now(id).unwrap();
}

fn delete(store: &Store, id: &str) {
    match store.delete_session(id, None).unwrap() {
        Deletion::Done { .. } => {}
        other => panic!("not deleted: {other:?}"),
    }
}

#[test]
fn a_tombstone_is_not_an_unknown_id() {
    let store = Store::open_in_memory().unwrap();
    closed(&store, "s1", "/srv/app");
    assert!(!store.is_tombstone("s1").unwrap(), "a live session is no tombstone");
    delete(&store, "s1");
    assert!(store.is_tombstone("s1").unwrap());
    assert!(!store.is_tombstone("never").unwrap());
    assert_eq!(
        store.tombstone_workspace("s1").unwrap(),
        None,
        "no worktree: nothing kept"
    );
    assert_eq!(store.tombstone_workspace("never").unwrap(), None);
}

#[test]
fn a_tombstone_names_the_worktree_it_worked_in_while_it_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let store = Store::open(&db).unwrap();
    closed(&store, "s1", "/srv/worktrees/payout-retries");
    store
        .register_workspace(WorkspaceRegistration {
            profile_source: "",
            id: "w1",
            host_id: "h1",
            root: "/srv/worktrees/payout-retries",
            repository: "/srv/app",
            branch: "payout-retries",
            base_commit: "0123456789abcdef0123456789abcdef01234567",
        })
        .unwrap();
    assert_eq!(store.tombstone_workspace("s1").unwrap(), None, "not deleted yet");
    delete(&store, "s1");
    let kept = store.tombstone_workspace("s1").unwrap().expect("the worktree is kept");
    assert_eq!(kept.id, "w1");
    assert_eq!(kept.host_id, "h1");
    assert_eq!(kept.root, "/srv/worktrees/payout-retries");
    assert_eq!(kept.branch, "payout-retries");
    assert!(
        kept.state == "ready" || kept.state == "cleanup_pending",
        "state: {}",
        kept.state
    );
    // Once the worktree is removed, nothing is left to name.
    Connection::open(&db)
        .unwrap()
        .execute("UPDATE session_workspaces SET state = 'removed' WHERE id = 'w1'", [])
        .unwrap();
    assert_eq!(store.tombstone_workspace("s1").unwrap(), None);
}
