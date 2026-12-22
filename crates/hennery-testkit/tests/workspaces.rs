//! Real operator HTTP contract for archival and retained shared workspaces.
use hennery_kernel::{hosts::Hosts, operator::Operator, secret::unix_now};
use hennery_sessions::{AppState, store::Store, workspaces::WorkspaceRegistration};
use hennery_testkit::{PUBLIC_URL, owner_phc};
use serde_json::Value;

#[tokio::test]
async fn archive_and_delete_release_only_their_own_workspace_membership() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let state = AppState::new(
        Store::open(&db).unwrap(),
        Hosts::open(&db).unwrap(),
        Operator::open(&db).unwrap(),
    );
    hennery_testkit::operator_client(&state.operator);
    let token = state
        .operator
        .open_session("test", &owner_phc(&state.operator), unix_now())
        .unwrap()
        .unwrap();
    let hat = state.hosts.hats().unwrap()[0].id.clone();
    state
        .store
        .register_workspace(WorkspaceRegistration {
            id: "workspace",
            host_id: "host",
            root: "/repo/worktree",
            repository: "/repo/.git",
            profile_source: "/repo",
            branch: "hennery/task",
            base_commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        })
        .unwrap();
    for id in ["parent", "reviewer"] {
        state
            .store
            .create_session(id, "host", "fake", "/repo/worktree", &hat, None)
            .unwrap();
        state.store.close_now(id).unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(hennery_sessions::serve(listener, state.clone()));
    let client = reqwest::Client::new();
    let request = |method: &str, path: &str| {
        client
            .request(method.parse().unwrap(), format!("{url}{path}"))
            .header("origin", PUBLIC_URL)
            .header("cookie", format!("__Host-hennery_session={token}"))
    };
    assert_eq!(
        request("POST", "/api/sessions/parent/archive")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        state.store.find_session("parent").unwrap().unwrap().lifecycle,
        "archived"
    );
    let reconciliation = state
        .store
        .reconcile_host(
            "host",
            &[hennery_proto::frames::AttachedSession {
                session_id: "parent".into(),
                last_seq: 0,
                open_turn_id: None,
                ending: Some(false),
            }],
        )
        .unwrap();
    assert!(
        reconciliation.close.iter().any(|id| id == "parent"),
        "archived sessions must close stale adapters after reconnect"
    );
    let detail: Value = request("GET", "/api/sessions/parent/workspace")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["users"], 1);
    assert!(!state.store.claim_workspace_cleanup("workspace").unwrap());
    assert_eq!(
        request("DELETE", "/api/sessions/parent").send().await.unwrap().status(),
        200
    );
    assert_eq!(
        request("POST", "/api/sessions/reviewer/archive")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let inventory: Value = request("GET", "/api/workspaces")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(inventory[0]["users"], 0);
    assert_eq!(inventory[0]["state"], "cleanup_pending");
    assert_eq!(
        request("POST", "/api/sessions/reviewer/resume")
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        state.store.find_session("reviewer").unwrap().unwrap().lifecycle,
        "archived"
    );
    state.shutdown.cancel();
}

#[tokio::test]
async fn close_archive_body_and_empty_body_preserve_the_http_contract() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let state = AppState::new(
        Store::open(&db).unwrap(),
        Hosts::open(&db).unwrap(),
        Operator::open(&db).unwrap(),
    );
    hennery_testkit::operator_client(&state.operator);
    let token = state
        .operator
        .open_session("test", &owner_phc(&state.operator), unix_now())
        .unwrap()
        .unwrap();
    let hat = state.hosts.hats().unwrap()[0].id.clone();
    for id in ["ordinary", "archive", "invalid"] {
        state
            .store
            .create_session(id, "offline", "fake", "/tmp", &hat, None)
            .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(hennery_sessions::serve(listener, state.clone()));
    let client = reqwest::Client::new();
    let post = |path: &str| {
        client
            .post(format!("{url}/api/sessions/{path}"))
            .header("origin", PUBLIC_URL)
            .header("cookie", format!("__Host-hennery_session={token}"))
    };
    assert_eq!(post("ordinary/close").send().await.unwrap().status(), 202);
    assert_eq!(
        state.store.find_session("ordinary").unwrap().unwrap().lifecycle,
        "closed"
    );
    assert_eq!(
        post("archive/close")
            .json(&serde_json::json!({"archive":true}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    assert_eq!(
        state.store.find_session("archive").unwrap().unwrap().lifecycle,
        "archived"
    );
    assert_eq!(post("archive/archive").send().await.unwrap().status(), 200);
    assert_eq!(
        post("invalid/close")
            .header("content-type", "application/json")
            .body("{broken")
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(post("invalid/close").body("{}").send().await.unwrap().status(), 415);
    assert_eq!(
        post("invalid/close")
            .json(&serde_json::json!({"archive":true,"unknown":true}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    assert_eq!(
        post("invalid/close")
            .header("content-type", "application/json")
            .body(" ".repeat(1025))
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    for body in ["[true]", "[]", r#"{"archive":true,"archive":false}"#] {
        assert_eq!(
            post("invalid/close")
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await
                .unwrap()
                .status(),
            422,
            "body {body} must be refused"
        );
    }
    assert_eq!(
        state.store.find_session("invalid").unwrap().unwrap().lifecycle,
        "starting"
    );
}

/// `POST /api/workspaces/{id}/prepare` and `/discard` take only a kept
/// worktree nobody works in: one whose preparation failed. A ready one, or
/// one a session works in, is refused; a refusal leaves the state alone.
#[tokio::test]
async fn prepare_and_discard_take_only_an_unused_failed_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let state = AppState::new(
        Store::open(&db).unwrap(),
        Hosts::open(&db).unwrap(),
        Operator::open(&db).unwrap(),
    );
    let client = hennery_testkit::operator_client(&state.operator);
    let hat = state.hosts.hats().unwrap()[0].id.clone();
    let rows = rusqlite::Connection::open(&db).unwrap();
    for (id, root, workspace_state) in [
        ("ready-one", "/repo/ready", "ready"),
        ("used", "/repo/used", "failed"),
        ("kept", "/repo/kept", "failed"),
    ] {
        state
            .store
            .register_workspace(WorkspaceRegistration {
                id,
                host_id: "host",
                root,
                repository: "/repo/.git",
                profile_source: "/repo",
                branch: "hennery/task",
                base_commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            })
            .unwrap();
        rows.execute(
            "UPDATE session_workspaces SET state = ?2 WHERE id = ?1",
            rusqlite::params![id, workspace_state],
        )
        .unwrap();
    }
    state
        .store
        .create_session("worker", "host", "fake", "/repo/used", &hat, None)
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(hennery_sessions::serve(listener, state.clone()));
    let state_of = |id: &str| -> String {
        rows.query_row("SELECT state FROM session_workspaces WHERE id = ?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
    };
    let post = async |path: &str, body: Option<Value>| -> (u16, String) {
        let mut request = client.post(format!("{url}{path}"));
        if let Some(body) = body {
            request = request.json(&body);
        }
        let response = request.send().await.unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    };
    let empty = || Some(serde_json::json!({"files": []}));
    let (status, body) = post("/api/workspaces/ready-one/prepare", empty()).await;
    assert_eq!((status, state_of("ready-one").as_str()), (409, "ready"), "{body}");
    assert!(body.contains("not waiting"), "{body}");
    let (status, body) = post("/api/workspaces/used/prepare", empty()).await;
    assert_eq!((status, state_of("used").as_str()), (409, "failed"), "{body}");
    assert!(body.contains("in use"), "{body}");
    // The host is offline: the worktree was taken for the preparation and
    // is given back when it cannot run.
    let (status, body) = post("/api/workspaces/kept/prepare", empty()).await;
    assert_eq!((status, state_of("kept").as_str()), (409, "failed"), "{body}");
    assert!(body.contains("host offline"), "{body}");
    let (status, body) = post("/api/workspaces/ready-one/discard", None).await;
    assert_eq!((status, state_of("ready-one").as_str()), (409, "ready"), "{body}");
    assert!(body.contains("not waiting"), "{body}");
    let (status, body) = post("/api/workspaces/used/discard", None).await;
    assert_eq!((status, state_of("used").as_str()), (409, "failed"), "{body}");
    assert!(body.contains("in use"), "{body}");
    let (status, body) = post("/api/workspaces/kept/discard", None).await;
    assert_eq!((status, state_of("kept").as_str()), (409, "failed"), "{body}");
    assert!(body.contains("host offline"), "{body}");
    state.shutdown.cancel();
}
