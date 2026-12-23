use super::*;
use crate::store::Store;
use rusqlite::params;
use serde_json::{Value, json};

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
fn input(key: &str, fields: Value) -> CreateTicket {
    let mut v = json!({"request_key":key,"title":"Write the report"});
    v.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}
fn patch(t: &Ticket, key: &str, fields: Value) -> UpdateTicket {
    let mut v = json!({"request_key":key,"expected_version":t.version});
    v.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
    serde_json::from_value(v).unwrap()
}

#[test]
fn retry_replays_recorded_version_and_rejects_changed_payload() {
    let (s, h) = setup();
    let i = input("capture", json!({}));
    let t = s.create_ticket(&h, "operator", &i).unwrap();
    let u = patch(&t, "describe", json!({"description":"Monthly summary"}));
    let v2 = s.update_ticket(&h, &t.id, "operator", &u).unwrap();
    assert_eq!(v2.version, 2);
    assert_eq!(s.create_ticket(&h, "operator", &i).unwrap().version, 1);
    assert_eq!(s.update_ticket(&h, &t.id, "operator", &u).unwrap().version, 2);
    assert!(
        s.update_ticket(&h, &t.id, "operator", &patch(&t, "another", json!({"title":"Other"})))
            .is_err()
    );
    assert!(
        s.create_ticket(&h, "operator", &input("capture", json!({"title":"Changed"})))
            .is_err()
    );
    let saved = s.get_ticket(&h, &t.id).unwrap();
    assert_eq!(saved.description, "Monthly summary");
    assert_eq!(saved.original_request, "Write the report");
    assert_eq!(saved.history.len(), 2);
}

#[test]
fn discovery_and_manual_intake_share_one_source_and_hat_purge_cascades() {
    let (s, h) = setup();
    let source = json!({"url":"https://github.com/acme/demo/pull/42","provider":"github"});
    let t = s
        .create_ticket(&h, "operator", &input("manual", json!({"source":source})))
        .unwrap();
    let mut same = source;
    same["url"] = json!("https://github.com/acme/demo/pull/42#discussion-1");
    assert_eq!(
        s.create_ticket(&h, "rule:1", &input("scan", json!({"source":same})))
            .unwrap()
            .id,
        t.id
    );
    s.conn()
        .execute(
            "INSERT INTO hats(id,owner_id,name,colour,created_at) VALUES('other',?1,'Other','#aabbcc',1)",
            [s.owner_id()],
        )
        .unwrap();
    assert!(s.get_ticket("other", &t.id).is_err());
    assert!(
        s.create_ticket("other", "operator", &input("bad", json!({"parent_id":t.id})))
            .is_err()
    );
    let other = s
        .create_ticket(
            "other",
            "operator",
            &input("manual", json!({"source":same,"labels":["work"]})),
        )
        .unwrap();
    s.conn()
        .execute(
            "INSERT INTO purged_hats(hat_id,owner_id,purged_at) VALUES('other',?1,10)",
            [s.owner_id()],
        )
        .unwrap();
    assert!(s.get_ticket("other", &other.id).is_err());
    s.conn()
        .execute("DELETE FROM hats WHERE owner_id=?1 AND id='other'", [s.owner_id()])
        .unwrap();
    for table in [
        "work_tickets",
        "work_ticket_categories",
        "work_ticket_receipts",
        "work_category_receipts",
    ] {
        let n: i64 = s
            .conn()
            .query_row(&format!("SELECT count(*) FROM {table} WHERE hat_id='other'"), [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(n, 0);
    }
    assert_eq!(s.ticket_page(&h, "", 10).unwrap().tickets.len(), 1);
}

#[test]
fn child_cycle_cross_project_and_inconsistent_completion_are_rejected() {
    let (s, h) = setup();
    let p = s.create_ticket(&h, "operator", &input("p", json!({}))).unwrap();
    assert!(
        s.create_ticket(
            &h,
            "operator",
            &input("bad", json!({"project":"foreign","parent_id":p.id}))
        )
        .is_err()
    );
    let c = s
        .create_ticket(&h, "session:1", &input("child", json!({"parent_id":p.id})))
        .unwrap();
    let p = s.get_ticket(&h, &p.id).unwrap();
    let finish =
        json!({"criteria":[{"text":"Export exists","evidence":"file revision 1"}],"result":"report","status":"done"});
    assert!(
        s.update_ticket(&h, &p.id, "operator", &patch(&p, "cycle", json!({"parent_id":c.id})))
            .is_err()
    );
    assert!(
        s.update_ticket(&h, &p.id, "operator", &patch(&p, "finish", finish.clone()))
            .is_err()
    );
    let c = s
        .update_ticket(&h, &c.id, "session:1", &patch(&c, "finish", finish.clone()))
        .unwrap();
    assert!(
        s.update_ticket(&h, &p.id, "operator", &patch(&p, "stale-parent", finish.clone()))
            .is_err()
    );
    let p = s.get_ticket(&h, &p.id).unwrap();
    let p = s
        .update_ticket(&h, &p.id, "operator", &patch(&p, "finish", finish))
        .unwrap();
    assert_eq!(p.status, "done");
    let c = s
        .update_ticket(
            &h,
            &c.id,
            "operator",
            &patch(
                &c,
                "reopen",
                json!({"status":"queued","next_action":"Correct omitted source"}),
            ),
        )
        .unwrap();
    let p = s.get_ticket(&h, &p.id).unwrap();
    assert_eq!(p.status, "queued");
    s.update_ticket(
        &h,
        &p.id,
        "operator",
        &patch(&p, "cancel", json!({"status":"cancelled"})),
    )
    .unwrap();
    assert_eq!(s.get_ticket(&h, &c.id).unwrap().status, "cancelled");
    assert!(
        s.create_ticket(&h, "operator", &input("cancelled-child", json!({"parent_id":p.id})))
            .is_err()
    );
}

#[test]
fn unconfirmed_evidence_and_unobserved_reviews_do_not_close_work() {
    let (s, h) = setup();
    let t = s
        .create_ticket(
            &h,
            "operator",
            &input("draft", json!({"steps":[{"text":"Collect","done":true}]})),
        )
        .unwrap();
    assert!(
        s.update_ticket(
            &h,
            &t.id,
            "operator",
            &patch(
                &t,
                "done",
                json!({"status":"done","result":"Ready","criteria":[{"text":"Collected"}]})
            )
        )
        .is_err()
    );
    let v = s
        .update_ticket(
            &h,
            &t.id,
            "session:1",
            &patch(
                &t,
                "question",
                json!({"status":"blocked","next_action":"Which data source?"}),
            ),
        )
        .unwrap();
    assert!(s.mark_tickets_reviewed(&h, &[(t.id.clone(), v.version + 1)]).is_err());
    s.mark_tickets_reviewed(&h, &[(t.id.clone(), t.version)]).unwrap();
    let fresh = s.get_ticket(&h, &t.id).unwrap();
    assert_eq!(fresh.reviewed_version, t.version);
    assert_eq!(fresh.version, v.version);
    assert_eq!(fresh.status, "blocked");
}

#[test]
fn category_rename_respects_projects_and_paging_covers_all_ids() {
    let (s, h) = setup();
    for (name, project) in [("one", "default"), ("two", "default"), ("three", "other")] {
        s.create_ticket(
            &h,
            "operator",
            &input(name, json!({"project":project,"labels":["docs"],"milestone":"launch"})),
        )
        .unwrap();
    }
    let change:CategoryChange=serde_json::from_value(json!({"project":"default","kind":"label","name":"docs","new_name":"documentation","action":"rename","request_key":"rename"})).unwrap();
    s.change_ticket_category(&h, &change).unwrap();
    s.change_ticket_category(&h, &change).unwrap();
    let page = s.ticket_page(&h, "", 2).unwrap();
    assert_eq!(page.tickets.len(), 2);
    let next = s.ticket_page(&h, page.next_cursor.as_ref().unwrap(), 2).unwrap();
    assert_eq!(next.tickets.len(), 1);
    assert!(next.next_cursor.is_none());
    for t in page.tickets.iter().chain(&next.tickets) {
        let label = if t.project == "other" { "docs" } else { "documentation" };
        assert_eq!(t.labels, [label]);
        assert_eq!(t.version, if t.project == "other" { 1 } else { 2 });
    }
    assert_eq!(s.ticket_categories(&h, "default").unwrap().labels, ["documentation"]);
}

#[test]
fn stale_writer_cannot_erase_checklist_update_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collector.sqlite");
    let (hat, t) = {
        let s = Store::open(&path).unwrap();
        let h: String = s
            .conn()
            .query_row("SELECT id FROM hats WHERE owner_id=?1", params![s.owner_id()], |r| {
                r.get(0)
            })
            .unwrap();
        let t = s.create_ticket(&h, "operator", &input("one", json!({}))).unwrap();
        s.update_ticket(
            &h,
            &t.id,
            "session:2",
            &patch(&t, "steps", json!({"steps":[{"text":"Read","done":true}]})),
        )
        .unwrap();
        (h, t)
    };
    let s = Store::open(&path).unwrap();
    assert!(
        s.update_ticket(&hat, &t.id, "operator", &patch(&t, "edit", json!({"title":"Stale"})))
            .is_err()
    );
    assert!(s.get_ticket(&hat, &t.id).unwrap().steps[0].done);
}

#[test]
fn shared_dependencies_are_durable_blockers_without_inherited_cancellation() {
    let (store, hat) = setup();
    let data = store
        .create_ticket(&hat, "operator", &input("data", json!({})))
        .unwrap();
    let report = store
        .create_ticket(&hat, "operator", &input("report", json!({"dependencies":[data.id]})))
        .unwrap();
    let appendix = store
        .create_ticket(&hat, "operator", &input("appendix", json!({"parent_id":report.id})))
        .unwrap();
    let other = store
        .create_ticket(&hat, "operator", &input("other", json!({"dependencies":[data.id]})))
        .unwrap();
    let task = store.get_ticket(&hat, &report.id).unwrap();
    assert_eq!(task.dependency_blockers[0].id, data.id);
    // Mixed edges: data -> report -> owned appendix -> data.
    store
        .update_ticket(
            &hat,
            &appendix.id,
            "operator",
            &patch(&appendix, "requires-data", json!({"dependencies":[data.id]})),
        )
        .unwrap();
    let err = store
        .update_ticket(
            &hat,
            &data.id,
            "operator",
            &patch(&data, "cycle", json!({"dependencies":[report.id]})),
        )
        .unwrap_err();
    assert_eq!(err.to_string(), "ticket_dependency_cycle");
    let report = store.get_ticket(&hat, &report.id).unwrap();
    store
        .update_ticket(
            &hat,
            &report.id,
            "operator",
            &patch(&report, "cancel-report", json!({"status":"cancelled"})),
        )
        .unwrap();
    assert_eq!(store.get_ticket(&hat, &appendix.id).unwrap().status, "cancelled");
    assert_eq!(store.get_ticket(&hat, &data.id).unwrap().status, "queued");
    let finish =
        json!({"status":"done","result":"Delivered","criteria":[{"text":"Available","evidence":"file revision 1"}]});
    let err = store
        .update_ticket(
            &hat,
            &other.id,
            "operator",
            &patch(&other, "finish-early", finish.clone()),
        )
        .unwrap_err();
    assert_eq!(err.to_string(), "ticket_dependency_incomplete");
    store
        .update_ticket(&hat, &data.id, "operator", &patch(&data, "deliver", finish.clone()))
        .unwrap();
    let refreshed = store.get_ticket(&hat, &other.id).unwrap();
    assert!(refreshed.dependency_blockers.is_empty());
    assert!(refreshed.version > other.version);
    store
        .update_ticket(&hat, &other.id, "operator", &patch(&refreshed, "finish", finish))
        .unwrap();
}

#[test]
fn revising_authority_and_criteria_requires_an_operator_and_invalidates_old_proof() {
    let (store, hat) = setup();
    let t = store
        .create_ticket(
            &hat,
            "operator",
            &input(
                "capture",
                json!({"authority":"Prepare","criteria":[{"text":"Report exists","evidence":"Old artifact"}]}),
            ),
        )
        .unwrap();
    for (actor, confirmed) in [("operator", false), ("session:worker", true)] {
        let u = patch(
            &t,
            "expand",
            json!({"scope_confirmed":confirmed,"authority":"Send externally","criteria":[{"text":"Received","evidence":"Old artifact"}]}),
        );
        assert_eq!(
            store.update_ticket(&hat, &t.id, actor, &u).unwrap_err().to_string(),
            "ticket_scope_confirmation"
        );
    }
    let revised=store.update_ticket(&hat,&t.id,"operator",&patch(&t,"approve",json!({"scope_confirmed":true,"authority":"Send externally","criteria":[{"text":"Received","evidence":"Old artifact"}]}))).unwrap();
    assert_eq!(revised.authority, "Send externally");
    assert_eq!(revised.criteria[0].evidence, None);
}

#[test]
fn cancelled_child_blocks_its_independent_consumer_and_history_cursor_survives_new_edits() {
    let (s, h) = setup();
    let parent = s.create_ticket(&h, "operator", &input("parent", json!({}))).unwrap();
    let part = s
        .create_ticket(&h, "operator", &input("part", json!({"parent_id":parent.id})))
        .unwrap();
    let consumer = s
        .create_ticket(&h, "operator", &input("consume", json!({"dependencies":[part.id]})))
        .unwrap();
    let parent = s.get_ticket(&h, &parent.id).unwrap();
    s.update_ticket(
        &h,
        &parent.id,
        "operator",
        &patch(&parent, "cancel", json!({"status":"cancelled"})),
    )
    .unwrap();
    let blocked = s.get_ticket(&h, &consumer.id).unwrap();
    assert_eq!(blocked.status, "blocked");
    assert!(blocked.next_action.contains(&part.id));
    let recent = s.ticket_history(&h, &consumer.id, None, 1).unwrap();
    assert_eq!(recent["history"][0]["version"], blocked.version);
    s.update_ticket(
        &h,
        &consumer.id,
        "operator",
        &patch(&blocked, "tag", json!({"labels":["later"]})),
    )
    .unwrap();
    let earlier = s
        .ticket_history(&h, &consumer.id, recent["next_before"].as_i64(), 1)
        .unwrap();
    assert_eq!(earlier["history"][0]["version"], 1);
    assert!(earlier["next_before"].is_null());
}

#[test]
fn only_fresh_observations_of_the_actual_github_object_allow_unattended_link_delivery() {
    let (s, h) = setup();
    let t = s
        .create_ticket(
            &h,
            "operator",
            &input(
                "capture",
                json!({"criteria":[{"text":"Merged","evidence":"Commit verified"}]}),
            ),
        )
        .unwrap();
    let link = "https://github.com/acme/demo/pull/42";
    {
        let c = s.conn();
        c.execute("INSERT INTO native_work_rules(id,owner_id,hat_id,version,config,credential,starts_at,next_check) VALUES('r',?1,?2,1,'{\"provider\":\"feed\",\"project\":\"default\"}',x'01',0,unixepoch()+120)", params![s.owner_id(),h]).unwrap();
        c.execute(
            "INSERT INTO native_work_links(owner_id,hat_id,ticket_id,url,owns_object) VALUES(?1,?2,?3,?4,1)",
            params![s.owner_id(), h, t.id, link],
        )
        .unwrap();
        c.execute("INSERT INTO native_work_observations(owner_id,hat_id,rule,url,digest,ticket_id,detail,observed_at) VALUES(?1,?2,'r',?3,'revision',?4,'Merged',unixepoch())",params![s.owner_id(),h,link,t.id]).unwrap();
    }
    let finish = patch(
        &t,
        "finish",
        json!({"status":"done","result":format!("Merged change: {link}")}),
    );
    assert!(s.update_ticket(&h, &t.id, "session:worker", &finish).is_err());
    s.conn()
        .execute(
            "UPDATE native_work_rules SET config='{\"provider\":\"github\",\"project\":\"default\"}' WHERE owner_id = ?1 AND id='r'",
            [s.owner_id()],
        )
        .unwrap();
    s.conn()
        .execute(
            "UPDATE native_work_observations SET observed_at=unixepoch()-300 WHERE owner_id = ?1 AND rule='r'",
            [s.owner_id()],
        )
        .unwrap();
    assert!(s.update_ticket(&h, &t.id, "session:worker", &finish).is_err());
    s.conn()
        .execute(
            "UPDATE native_work_observations SET observed_at=unixepoch() WHERE owner_id = ?1 AND rule='r'",
            [s.owner_id()],
        )
        .unwrap();
    assert!(
        s.update_ticket(
            &h,
            &t.id,
            "session:worker",
            &patch(
                &t,
                "wrong",
                json!({"status":"done","result":"https://other.invalid/api/sessions/s/artifacts/a/1"})
            )
        )
        .is_err()
    );
    s.update_ticket(&h, &t.id, "session:worker", &finish).unwrap();
    let strict=s.create_ticket(&h,"operator",&input("strict",json!({"require_operator_access":true,"criteria":[{"text":"Open the published URL","evidence":"Shared"}]}))).unwrap();
    s.conn()
        .execute(
            "INSERT INTO native_work_links(owner_id,hat_id,ticket_id,url,owns_object) VALUES(?1,?2,?3,?4,0)",
            params![s.owner_id(), h, strict.id, link],
        )
        .unwrap();
    let strict_finish = patch(&strict, "strict-finish", json!({"status":"done","result":link}));
    assert!(
        s.update_ticket(&h, &strict.id, "session:worker", &strict_finish)
            .is_err()
    );
    let verified = patch(
        &strict,
        "verified",
        json!({"status":"done","result":link,"result_check":{"state":"available","note":"Opened in my browser"}}),
    );
    assert_eq!(
        s.update_ticket(&h, &strict.id, "operator", &verified).unwrap().status,
        "done"
    );
    let captured = serde_json::to_value(s.ticket_results(&h, &t.id, None).unwrap()).unwrap();
    assert_eq!(captured["results"][0]["availability"], "observed");
    assert_eq!(captured["results"][0]["observations"][0]["detail"], "Merged");
}

#[test]
fn local_result_paths_must_be_published_and_prose_with_dotted_words_stays_text() {
    let (store, hat) = setup();
    let t = store
        .create_ticket(
            &hat,
            "operator",
            &input(
                "open",
                json!({"criteria":[{"text":"Read result","evidence":"Reviewed"}]}),
            ),
        )
        .unwrap();
    for (i, result) in [
        "reports/out.pdf",
        "report.pdf",
        "./results",
        "/tmp/Final report.pdf",
        r"C:\work\out.pdf",
        "[Report](reports/out.pdf)",
        "Read [data](<Data files/report>)",
    ]
    .iter()
    .enumerate()
    {
        let edit = patch(&t, &format!("file-{i}"), json!({"status":"done","result":result}));
        let error = store.update_ticket(&hat, &t.id, "operator", &edit).unwrap_err();
        assert_eq!(error.to_string(), "ticket_result_unavailable");
    }
    for text in ["v2.17", "example.org", "Release v1.4 is ready."] {
        let t = store
            .create_ticket(
                &hat,
                "operator",
                &input(text, json!({"criteria":[{"text":"Readable","evidence":"Reviewed"}]})),
            )
            .unwrap();
        let edit = patch(&t, &format!("text-{text}"), json!({"status":"done","result":text}));
        assert_eq!(
            store.update_ticket(&hat, &t.id, "operator", &edit).unwrap().status,
            "done"
        );
    }
}

#[test]
fn shorthand_capture_keeps_the_request_and_only_allows_one_worker_title() {
    let (store, hat) = setup();
    let request = input("quick", json!({"title":"PR #42", "provisional_title":true}));
    let ticket = store.create_ticket(&hat, "operator", &request).unwrap();
    let enriched = store
        .update_ticket(
            &hat,
            &ticket.id,
            "session:worker",
            &patch(
                &ticket,
                "enrich",
                json!({"title":"Review the export fix","description":"Fixes export ordering."}),
            ),
        )
        .unwrap();
    assert_eq!(enriched.original_request, "PR #42");
    assert!(!enriched.provisional_title);
    assert!(
        store
            .update_ticket(
                &hat,
                &ticket.id,
                "session:worker",
                &patch(&enriched, "rename", json!({"title":"Something else"}))
            )
            .is_err()
    );
}

#[test]
fn quick_request_keeps_observed_authority_and_replays_after_runner_change() {
    let (store, hat) = setup();
    store.conn().execute("INSERT INTO work_runners(owner_id,hat_id,project,host_id,agent,cwd,enabled,concurrency,quick_request_authority) VALUES(?1,?2,'default','host','codex','/project',0,1,'Review only')",params![store.owner_id(),hat]).unwrap();
    let request = input(
        "capture",
        json!({"expected_runner_revision":1,"authority":"Review only"}),
    );
    let ticket = store.create_ticket(&hat, "operator", &request).unwrap();
    assert_eq!(ticket.authority, "Review only");
    store
        .conn()
        .execute(
            "UPDATE work_runners SET revision=2, quick_request_authority='Prepare a draft'",
            [],
        )
        .unwrap();
    assert_eq!(store.create_ticket(&hat, "operator", &request).unwrap().id, ticket.id);
    let stale = input("next", json!({"expected_runner_revision":1,"authority":"Review only"}));
    assert!(store.create_ticket(&hat, "operator", &stale).is_err());
    let wrong = input("next", json!({"expected_runner_revision":2,"authority":"Review only"}));
    assert!(store.create_ticket(&hat, "operator", &wrong).is_err());
}

#[test]
fn work_category_proposal_requires_the_same_catalog_and_project() {
    let (store, hat) = setup();
    let mut conn = store.conn();
    let tx = conn.transaction().unwrap();
    let was = json!({"labels":[],"milestones":[]});
    let change =
        json!({"project":"main","kind":"label","action":"create","name":"Backend","request_key":"proposal-key"});
    assert!(store.categories_config_in(&tx, &hat, "other", &was, &change).is_err());
    let now = store.categories_config_in(&tx, &hat, "main", &was, &change).unwrap();
    assert_eq!(now, json!({"labels":["Backend"],"milestones":[]}));
    assert!(store.categories_config_in(&tx, &hat, "main", &was, &change).is_err());
}

#[test]
fn list_counts_links_beyond_the_origin_source_without_storing_the_count() {
    let (s, h) = setup();
    let origin = "https://github.com/acme/demo/issues/7";
    let t = s
        .create_ticket(
            &h,
            "operator",
            &input(
                "linked",
                json!({"source":{"url":origin,"provider":"github","external_id":"7"}}),
            ),
        )
        .unwrap();
    let plain = s.create_ticket(&h, "operator", &input("plain", json!({}))).unwrap();
    {
        let c = s.conn();
        for url in [
            origin,
            "https://github.com/acme/demo/pull/42",
            "https://example.net/feed/9",
        ] {
            c.execute(
                "INSERT INTO native_work_links(owner_id,hat_id,ticket_id,url,owns_object) VALUES(?1,?2,?3,?4,0)",
                params![s.owner_id(), h, t.id, url],
            )
            .unwrap();
        }
    }
    let page = s.ticket_page(&h, "", 50).unwrap();
    let listed = |id: &str| page.tickets.iter().find(|x| x.id == id).unwrap();
    assert_eq!(listed(&t.id).linked_sources, 2);
    assert_eq!(listed(&plain.id).linked_sources, 0);
    assert_eq!(s.get_ticket(&h, &t.id).unwrap().linked_sources, 0);
    let body: String = s
        .conn()
        .query_row("SELECT body FROM work_tickets WHERE id=?1", [&t.id], |r| r.get(0))
        .unwrap();
    assert!(!body.contains("linked_sources"));
    assert!(!serde_json::to_string(&plain).unwrap().contains("linked_sources"));
}
