use super::*;
use crate::store::Store;

fn setup() -> (Store, String) {
    let store = Store::open_in_memory().unwrap();
    let hat = store
        .conn()
        .query_row("SELECT id FROM hats WHERE owner_id=?1", [store.owner_id()], |r| {
            r.get(0)
        })
        .unwrap();
    (store, hat)
}
fn add_rule(s: &Store, hat: &str, id: &str, project: &str) {
    let rule = json!({"name":"Requests","project":project,"provider":"feed","source":"https://example.org/feed",
        "author":"owner","finish":"Provide evidence","authority":"Prepare","include_existing":true,"enabled":true});
    s.conn()
        .execute(
            "INSERT INTO native_work_rules(id,owner_id,hat_id,version,config,starts_at) VALUES(?1,?2,?3,1,?4,1)",
            params![id, s.owner_id(), hat, rule.to_string()],
        )
        .unwrap();
}
fn rule(s: &Store, hat: &str, id: &str) -> Saved {
    s.conn()
        .query_row(
            &format!("{SELECT} AND id=?2 AND hat_id=?3"),
            params![s.owner_id(), id, hat],
            saved,
        )
        .unwrap()
}
fn item(n: u32, revision: &str, steward: Option<&str>) -> Item {
    Item {
        url: format!("https://github.com/Test/Example/pull/{n}#details"),
        title: format!("Change {n}"),
        description: "Requested scope".into(),
        author: "owner".into(),
        created_at: 10,
        criteria: vec![],
        external_owner: steward.map(str::to_string),
        revision: revision.into(),
        observation: format!("Revision {revision}"),
    }
}
fn run(s: &Store, hat: &str, id: &str, items: &[Item]) {
    apply(s, &rule(s, hat, id), items, None).unwrap();
}
fn detail(s: &Store, hat: &str, id: &str) -> Value {
    let mut c = s.conn();
    let tx = c.transaction().unwrap();
    ticket_links_in(&tx, s, hat, id).unwrap()
}
fn edit(s: &Store, t: &Ticket, status: &str, key: &str) -> Ticket {
    let change = serde_json::from_value(
        json!({"request_key":key,"status":status,"expected_version":t.version,"next_action":"Wait for input"}),
    )
    .unwrap();
    s.update_ticket(&t.hat_id, &t.id, "operator", &change).unwrap()
}

#[test]
fn normalized_revisions_are_idempotent_and_stale_scans_cannot_rewind_them() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    let stale = rule(&s, &hat, "r");
    apply(&s, &stale, &[item(1, "a", Some("bot"))], None).unwrap();
    let first = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    assert_eq!(first.status, "waiting");
    run(&s, &hat, "r", &[item(1, "a", Some("bot"))]);
    assert_eq!(s.get_ticket(&hat, &first.id).unwrap().version, first.version);
    apply(&s, &stale, &[item(1, "stale", None)], None).unwrap();
    assert_eq!(detail(&s, &hat, &first.id)["sources"][0]["external_owner"], "bot");
    let mut next = item(1, "new", None);
    next.url = "https://github.com/test/example/pull/1?view=diff".into();
    apply(&s, &rule(&s, &hat, "r"), &[next], Some("history unavailable")).unwrap();
    assert_eq!(s.get_ticket(&hat, &first.id).unwrap().status, "blocked");
    let source = detail(&s, &hat, &first.id);
    assert_eq!(source["sources"].as_array().unwrap().len(), 1);
    assert_eq!(source["sources"][0]["issue"], "history unavailable");
    assert!(source["sources"][0]["last_checked_at"].is_number());
    assert_eq!(source["sources"][0]["can_take_over"], false);
    run(&s, &hat, "r", &[item(1, "new", None)]);
    let t = s.get_ticket(&hat, &first.id).unwrap();
    let src = detail(&s, &hat, &t.id);
    let src = &src["sources"][0];
    assert_eq!(src["can_take_over"], true);
    let req = handoff::Handoff {
        url: src["url"].as_str().unwrap().into(),
        expected_version: t.version,
        snapshot: src["snapshot"].as_str().unwrap().into(),
        request_key: "take".into(),
        confirmed: true,
    };
    assert_eq!(handoff::transfer(&s, &hat, &t.id, &req).unwrap()["status"], "queued");
    assert_eq!(handoff::transfer(&s, &hat, &t.id, &req).unwrap()["status"], "queued");
    assert_eq!(detail(&s, &hat, &t.id)["sources"][0]["handoff_required"], false);
}
#[test]
fn uncertain_effect_defers_only_its_wake_and_replays_without_another_source_delivery() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(1, "a", None)]);
    let t = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    edit(&s, &t, "waiting", "wait");
    s.conn().execute("INSERT INTO work_attempts(owner_id,ticket_id,generation,session_id,host_id,agent,cwd,phase,budget,effect_pending) VALUES(?1,?2,1,'session','host','agent','/tmp','ended',1,1)",params![s.owner_id(),t.id]).unwrap();
    run(&s, &hat, "r", &[item(1, "new", None), item(2, "a", None)]);
    assert_eq!(s.ticket_page(&hat, "", 10).unwrap().tickets.len(), 2);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().status, "waiting");
    s.conn()
        .execute("UPDATE work_attempts SET effect_pending=0 WHERE ticket_id=?1", [&t.id])
        .unwrap();
    run(&s, &hat, "r", &[]);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().status, "queued");
}
#[test]
fn paused_and_other_project_tickets_preserve_their_operators_decisions() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "a", "one");
    add_rule(&s, &hat, "b", "two");
    run(&s, &hat, "a", &[item(1, "a", None)]);
    let t = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    run(&s, &hat, "b", &[item(1, "b", Some("bot"))]);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().version, t.version);
    let p = edit(&s, &t, "paused", "pause");
    run(&s, &hat, "a", &[item(1, "c", Some("bot"))]);
    assert_eq!(s.get_ticket(&hat, &p.id).unwrap().status, "paused");
    assert_eq!(detail(&s, &hat, &t.id)["sources"][0]["external_owner"], "bot");
    s.conn().execute("UPDATE native_work_rules SET config=json_set(config,'$.enabled',json('false')),version=version+1 WHERE id='a'",[]).unwrap();
    run(&s, &hat, "a", &[item(1, "d", None), item(2, "d", None)]);
    assert_eq!(s.ticket_page(&hat, "", 10).unwrap().tickets.len(), 1);
    assert_eq!(detail(&s, &hat, &t.id)["sources"][0]["handoff_required"], true);
}
#[test]
fn linked_observers_share_facts_but_keep_a_single_owner() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(1, "a", None)]);
    let primary = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    let watcher = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"watch","title":"Observe only","project":"demo"})).unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        link_ticket(&tx, &s, &hat, &watcher.id, &item(1, "a", None).url).unwrap();
        tx.commit().unwrap();
    }
    let other = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"other","title":"Private board","project":"other"})).unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        assert_eq!(
            link_ticket(&tx, &s, &hat, &other.id, &item(1, "a", None).url)
                .unwrap_err()
                .to_string(),
            "source_conflict"
        );
    }
    assert!(
        detail(&s, &hat, &watcher.id)["sources"][0]["external_owner"]
            .as_str()
            .unwrap()
            .contains(&primary.id)
    );
    assert!(detail(&s, &hat, &primary.id)["sources"][0]["external_owner"].is_null());
}

#[test]
fn native_handoff_rejects_stale_snapshot_and_makes_one_new_steward() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(4, "a", None)]);
    let prev = s.ticket_page(&hat, "", 5).unwrap().tickets.pop().unwrap();
    let watcher = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"watch1","title":"Prepare delivery","project":"demo"}))
                .unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        link_ticket(&tx, &s, &hat, &watcher.id, &item(4, "a", None).url).unwrap();
        tx.commit().unwrap();
    }
    let source = detail(&s, &hat, &watcher.id);
    let src = &source["sources"][0];
    let mut req = handoff::Handoff {
        url: src["url"].as_str().unwrap().into(),
        expected_version: watcher.version,
        snapshot: src["snapshot"].as_str().unwrap().into(),
        request_key: "take-ownership".into(),
        confirmed: true,
    };
    run(&s, &hat, "r", &[item(4, "updated", None)]);
    assert!(handoff::transfer(&s, &hat, &watcher.id, &req).is_err());
    req.expected_version = s.get_ticket(&hat, &watcher.id).unwrap().version;
    req.snapshot = detail(&s, &hat, &watcher.id)["sources"][0]["snapshot"]
        .as_str()
        .unwrap()
        .to_string();
    handoff::transfer(&s, &hat, &watcher.id, &req).unwrap();
    assert!(
        detail(&s, &hat, &prev.id)["sources"][0]["external_owner"]
            .as_str()
            .unwrap()
            .contains(&watcher.id)
    );
    assert!(detail(&s, &hat, &watcher.id)["sources"][0]["external_owner"].is_null());
    let t = s.get_ticket(&hat, &watcher.id).unwrap();
    edit(&s, &t, "waiting", "await-update");
    run(&s, &hat, "r", &[item(4, "new", None)]);
    assert_eq!(s.get_ticket(&hat, &watcher.id).unwrap().status, "queued");
}

#[test]
fn unrelated_source_and_timer_only_waits_keep_their_condition() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(8, "a", None)]);
    let t = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    edit(&s, &t, "waiting", "wait");
    let uri = normalized(&item(8, "a", None).url).unwrap();
    s.conn().execute("INSERT INTO work_attempts(owner_id,ticket_id,generation,session_id,host_id,agent,cwd,phase,budget,wait_source) VALUES(?1,?2,1,'session','host','agent','/tmp','stopped',1,'')",params![s.owner_id(),t.id]).unwrap();
    run(&s, &hat, "r", &[item(8, "b", None)]);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().status, "waiting");
    s.conn()
        .execute(
            "UPDATE work_attempts SET wait_source='https://example.org/other' WHERE ticket_id=?1",
            [&t.id],
        )
        .unwrap();
    run(&s, &hat, "r", &[item(8, "c", None)]);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().status, "waiting");
    s.conn()
        .execute(
            "UPDATE work_attempts SET wait_source=?2 WHERE ticket_id=?1",
            params![t.id, uri],
        )
        .unwrap();
    run(&s, &hat, "r", &[item(8, "d", None)]);
    assert_eq!(s.get_ticket(&hat, &t.id).unwrap().status, "queued");
}

#[test]
fn observer_authority_follows_host_default_hat_and_revocation() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE purged_hats(owner_id TEXT,hat_id TEXT); CREATE TABLE hosts(owner_id TEXT,id TEXT,default_hat_id TEXT,revoked_at INT); INSERT INTO hosts VALUES('owner','workstation','work',NULL)").unwrap();
    assert!(observer_access(&db, "owner", "work", Some("workstation")).is_ok());
    assert!(observer_access(&db, "other", "work", Some("workstation")).is_err());
    assert!(observer_access(&db, "owner", "other", Some("workstation")).is_err());
    db.execute("UPDATE hosts SET revoked_at=1", []).unwrap();
    assert!(observer_access(&db, "owner", "work", Some("workstation")).is_err());
}

#[test]
fn repository_access_failure_only_blocks_affected_ticket_and_retains_its_cursor() {
    let (store, hat) = setup();
    add_rule(&store, &hat, "r", "demo");
    store.conn().execute("UPDATE native_work_rules SET config=json_set(config,'$.provider','github','$.source','test/example','$.repositories',json('[\"test/example\",\"test/other\"]')) WHERE owner_id=?1 AND hat_id=?2",params![store.owner_id(),hat]).unwrap();
    let good = item(1, "a", None);
    let mut bad = item(2, "b", None);
    bad.url = "https://github.com/test/other/pull/2".into();
    run(&store, &hat, "r", &[good.clone(), bad]);
    let progress = Coverage::from([
        (
            "test/example".into(),
            RepositoryCoverage {
                through: Some(200),
                issue: None,
            },
        ),
        (
            "test/other".into(),
            RepositoryCoverage {
                through: Some(100),
                issue: Some("Read access denied".into()),
            },
        ),
    ]);
    reconcile::apply_coverage(
        &store,
        &rule(&store, &hat, "r"),
        &[good],
        Some("test/other: Read access denied"),
        progress,
    )
    .unwrap();
    let readback = rule(&store, &hat, "r");
    assert_eq!(readback.repository_coverage["test/other"].through, Some(100));
    assert_eq!(readback.repository_coverage["test/example"].through, Some(200));
    let tickets = store.ticket_page(&hat, "", 10).unwrap().tickets;
    assert_eq!(tickets.len(), 2);
    for t in tickets {
        let details = detail(&store, &hat, &t.id);
        let source = &details["sources"][0];
        let failed = source["url"].as_str().unwrap().contains("/other/");
        assert_eq!(source["observation_uncertain"], failed);
        assert_eq!(source["issue"].is_null(), !failed);
    }
}

fn stewards(s: &Store, hat: &str, id: &str) -> Vec<String> {
    let c = s.conn();
    let mut q = c
        .prepare("SELECT steward FROM native_work_external_stewards WHERE owner_id=?1 AND hat_id=?2 AND ticket_id=?3")
        .unwrap();
    q.query_map(params![s.owner_id(), hat, id], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

fn owners(s: &Store, hat: &str, url: &str) -> Vec<String> {
    let c = s.conn();
    let mut q = c
        .prepare("SELECT ticket_id FROM native_work_links WHERE owner_id=?1 AND hat_id=?2 AND url=?3 AND owns_object=1")
        .unwrap();
    q.query_map(params![s.owner_id(), hat, normalized(url).unwrap()], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

#[test]
fn a_finished_ticket_does_not_steward_its_linked_source() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(9, "a", None)]);
    let url = item(9, "a", None).url;
    let primary = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    let watcher = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"early","title":"Linked while primary ran","project":"demo"}))
                .unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        link_ticket(&tx, &s, &hat, &watcher.id, &url).unwrap();
        tx.commit().unwrap();
    }
    // A live primary keeps the linked ticket observe-only.
    assert_eq!(stewards(&s, &hat, &watcher.id).len(), 1);
    edit(&s, &primary, "cancelled", "finish-primary");
    // Once the primary has finished it no longer stewards the object.
    assert!(stewards(&s, &hat, &watcher.id).is_empty());

    // A ticket linking the object after the primary finished takes ownership.
    let late = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"late","title":"Diagnose the source","project":"demo"}))
                .unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        link_ticket(&tx, &s, &hat, &late.id, &url).unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(owners(&s, &hat, &url), vec![late.id.clone()]);
    assert!(stewards(&s, &hat, &late.id).is_empty());
    // The earlier linked ticket now observes the new, active owner.
    assert!(stewards(&s, &hat, &watcher.id)[0].contains(&late.id));
    assert!(detail(&s, &hat, &primary.id)["sources"][0]["url"].is_string());
}

#[test]
fn rule_discovery_does_not_recreate_a_deleted_ticket_until_it_is_linked_again() {
    let (s, hat) = setup();
    add_rule(&s, &hat, "r", "demo");
    run(&s, &hat, "r", &[item(11, "a", None)]);
    let url = item(11, "a", None).url;
    let t = s.ticket_page(&hat, "", 10).unwrap().tickets.pop().unwrap();
    let t = s.get_ticket(&hat, &t.id).unwrap();
    {
        let owner = s.owner_id().to_owned();
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        tx.execute(
            "INSERT INTO work_deleted_sources(owner_id,hat_id,url) SELECT owner_id,hat_id,url FROM native_work_links WHERE owner_id=?1 AND ticket_id=?2 AND owns_object=1",
            params![owner, t.id],
        )
        .unwrap();
        tx.execute("DELETE FROM work_tickets WHERE id=?1", [&t.id]).unwrap();
        tx.commit().unwrap();
    }
    run(&s, &hat, "r", &[item(11, "b", None)]);
    assert!(s.ticket_page(&hat, "", 10).unwrap().tickets.is_empty());
    let again = s
        .create_ticket(
            &hat,
            "operator",
            &serde_json::from_value(json!({"request_key":"again","title":"Track it again","project":"demo"})).unwrap(),
        )
        .unwrap();
    {
        let mut c = s.conn();
        let tx = c.transaction().unwrap();
        link_ticket(&tx, &s, &hat, &again.id, &url).unwrap();
        tx.commit().unwrap();
    }
    let left: i64 = s
        .conn()
        .query_row("SELECT count(*) FROM work_deleted_sources", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
}
