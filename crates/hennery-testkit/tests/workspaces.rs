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

/// A preparation whose host fell silent may still be running there: the
/// worktree stays `preparing`, so that "Run it again" or "Remove" cannot
/// run alongside the command, until the cleanup gives the preparation up
/// (on its tick, no restart needed). A host that refuses, or answers with
/// an error, settles the worktree at once.
#[tokio::test]
async fn a_silent_host_keeps_the_preparation_taken_until_the_cleanup_gives_it_up() {
    use hennery_host::identity::HostKey;
    use hennery_kernel::hosts::Enrollment;
    use hennery_proto::frames::{Capabilities, Capability, CollectorFrame, HostFrame};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let hosts = Hosts::open(&db).unwrap();
    hosts
        .register(
            "host",
            &Enrollment {
                public_key: HostKey::from_seed([9; 32]).public_key_hex(),
                name: "Host".into(),
                platform: "test".into(),
                host_version: "test".into(),
            },
            0,
        )
        .unwrap();
    let state = AppState::new(Store::open(&db).unwrap(), hosts, Operator::open(&db).unwrap());
    let client = hennery_testkit::operator_client(&state.operator);
    let rows = rusqlite::Connection::open(&db).unwrap();
    state
        .store
        .register_workspace(WorkspaceRegistration {
            id: "kept",
            host_id: "host",
            root: "/repo/kept",
            repository: "/repo/.git",
            profile_source: "/repo",
            branch: "hennery/task",
            base_commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        })
        .unwrap();
    rows.execute("UPDATE session_workspaces SET state = 'failed' WHERE id = 'kept'", [])
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(hennery_sessions::serve(listener, state.clone()));
    let state_of = || -> String {
        rows.query_row("SELECT state FROM session_workspaces WHERE id = 'kept'", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    // The host, as the hub sees it: a channel the collector's frames arrive on.
    let connect = || {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<CollectorFrame>();
        let registration = state
            .hub
            .register(
                "host",
                tx,
                Capabilities(vec![Capability::Workspaces, Capability::WorkspacePrepare]),
                Default::default(),
            )
            .expect("no live connection for host");
        state.hub.mark_ready("host", registration.conn_id);
        (registration.conn_id, rx)
    };
    let prepare = || {
        let client = client.clone();
        let url = url.clone();
        tokio::spawn(async move {
            let response = client
                .post(format!("{url}/api/workspaces/kept/prepare"))
                .json(&serde_json::json!({"files": []}))
                .send()
                .await
                .unwrap();
            (response.status().as_u16(), response.text().await.unwrap())
        })
    };
    /// The preparation's request, once the host hears it.
    async fn taken(rx: &mut tokio::sync::mpsc::UnboundedReceiver<CollectorFrame>) -> String {
        let frame = tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .expect("the host hears the preparation")
            .unwrap();
        match frame {
            CollectorFrame::Workspace { request_id, operation } => {
                assert_eq!(operation["kind"], "prepare");
                request_id
            }
            other => panic!("expected a workspace operation, got {other:?}"),
        }
    }

    // The host takes the request, then its connection ends without an answer.
    let (conn, mut rx) = connect();
    let pending = prepare();
    taken(&mut rx).await;
    assert_eq!(state_of(), "preparing");
    state.hub.unregister("host", conn);
    let (status, body) = pending.await.unwrap();
    assert_eq!(status, 409, "{body}");
    assert!(
        body.contains("outcome is unknown") && body.contains("tried again in about"),
        "{body}"
    );
    assert_eq!(state_of(), "preparing", "a silent host may still be at work");
    // Nothing takes it meanwhile, and the refusal says when it could.
    let (conn, _rx) = connect();
    let (status, body) = prepare().await.unwrap();
    assert_eq!((status, state_of().as_str()), (409, "preparing"), "{body}");
    assert!(
        body.contains("being prepared") && body.contains("tried again in about"),
        "{body}"
    );
    let response = client
        .post(format!("{url}/api/workspaces/kept/discard"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    assert_eq!(state_of(), "preparing");
    // Its time over, the cleanup's tick gives it up: kept, for another try.
    rows.execute(
        "UPDATE session_workspaces SET last_attempt = unixepoch() - 301 WHERE id = 'kept'",
        [],
    )
    .unwrap();
    hennery_sessions::workspaces::cleanup_page(&state).await.unwrap();
    assert_eq!(state_of(), "failed");
    state.hub.unregister("host", conn);

    // A host that refuses the request settles the worktree at once.
    let (conn, mut rx) = connect();
    let pending = prepare();
    let request = taken(&mut rx).await;
    assert!(
        state
            .hub
            .probe_rejected(conn, &request, "unsupported", "no preparation here")
    );
    let (status, body) = pending.await.unwrap();
    assert_eq!((status, state_of().as_str()), (409, "failed"), "{body}");
    assert!(body.contains("no preparation here"), "{body}");

    // So does one that ran the preparation and reports its failure.
    let pending = prepare();
    let request = taken(&mut rx).await;
    state.hub.probe_reply(
        "host",
        conn,
        HostFrame::WorkspaceResult {
            request_id: request,
            result: serde_json::json!({"error":"preparation command failed","cwd":"/repo/kept","exit_code":2}),
        },
    );
    let (status, body) = pending.await.unwrap();
    assert_eq!((status, state_of().as_str()), (409, "failed"), "{body}");
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], "workspace_prep_failed", "{body}");
    assert_eq!(body["workspace"]["exit_code"], 2, "{body}");
    state.shutdown.cancel();
}

/// Starting in a kept worktree ("Start without it", `workspace: {existing}`)
/// takes the worktree while the host is asked about it, so that a
/// preparation or removal cannot run alongside, writes `ready` only if it
/// still holds it, and gives it back when the adoption fails.
#[tokio::test]
async fn adopting_a_kept_worktree_takes_it_and_writes_only_while_it_holds_it() {
    use hennery_host::identity::HostKey;
    use hennery_kernel::hosts::Enrollment;
    use hennery_proto::frames::{Capabilities, Capability, CollectorFrame, HostFrame};
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let hosts = Hosts::open(&db).unwrap();
    hosts
        .register(
            "host",
            &Enrollment {
                public_key: HostKey::from_seed([11; 32]).public_key_hex(),
                name: "Host".into(),
                platform: "test".into(),
                host_version: "test".into(),
            },
            0,
        )
        .unwrap();
    let state = AppState::new(Store::open(&db).unwrap(), hosts, Operator::open(&db).unwrap());
    let client = hennery_testkit::operator_client(&state.operator);
    let rows = rusqlite::Connection::open(&db).unwrap();
    state
        .store
        .register_workspace(WorkspaceRegistration {
            id: "kept",
            host_id: "host",
            root: "/repo/kept",
            repository: "/repo/.git",
            profile_source: "/repo",
            branch: "hennery/task",
            base_commit: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        })
        .unwrap();
    rows.execute("UPDATE session_workspaces SET state = 'failed' WHERE id = 'kept'", [])
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(hennery_sessions::serve(listener, state.clone()));
    let state_of = || -> String {
        rows.query_row("SELECT state FROM session_workspaces WHERE id = 'kept'", [], |r| {
            r.get(0)
        })
        .unwrap()
    };
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CollectorFrame>();
    let registration = state
        .hub
        .register(
            "host",
            tx,
            Capabilities(vec![
                Capability::Workspaces,
                Capability::WorkspacePrepare,
                Capability::ResolvePath,
            ]),
            Default::default(),
        )
        .expect("no live connection for host");
    let conn = registration.conn_id;
    state.hub.mark_ready("host", conn);
    let start = || {
        let client = client.clone();
        let url = url.clone();
        tokio::spawn(async move {
            let response = client
                .post(format!("{url}/api/sessions"))
                .json(
                    &serde_json::json!({"host_id":"host","agent":"fake","cwd":"/repo","workspace":{"existing":"kept"}}),
                )
                .send()
                .await
                .unwrap();
            (response.status().as_u16(), response.text().await.unwrap())
        })
    };
    /// The next frame the host hears, within ten seconds.
    async fn heard(rx: &mut tokio::sync::mpsc::UnboundedReceiver<CollectorFrame>) -> CollectorFrame {
        tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv())
            .await
            .expect("the host hears the collector")
            .unwrap()
    }
    /// The host's answer to a path to resolve: it exists, as given.
    fn resolved(frame: CollectorFrame) -> HostFrame {
        match frame {
            CollectorFrame::ResolvePath { request_id, path } => HostFrame::ResolvedPath {
                request_id,
                canonical: path,
                exists: true,
                is_dir: true,
            },
            other => panic!("expected a path to resolve, got {other:?}"),
        }
    }
    /// The request id of the worktree inspection the host was asked for.
    fn inspected(frame: CollectorFrame) -> String {
        match frame {
            CollectorFrame::Workspace { request_id, operation } => {
                assert_eq!(operation["kind"], "inspect", "{operation}");
                request_id
            }
            other => panic!("expected a workspace inspection, got {other:?}"),
        }
    }

    // While the host is asked, the worktree is taken: a preparation and a
    // removal are refused, and nothing else may write it.
    let pending = start();
    state.hub.probe_reply("host", conn, resolved(heard(&mut rx).await));
    let request = inspected(heard(&mut rx).await);
    assert_eq!(state_of(), "preparing", "the adoption holds the worktree");
    let response = client
        .post(format!("{url}/api/workspaces/kept/prepare"))
        .json(&serde_json::json!({"files": []}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    let response = client
        .post(format!("{url}/api/workspaces/kept/discard"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 409);
    assert_eq!(state_of(), "preparing");
    // The host says the worktree came from another folder: given back as it was.
    state.hub.probe_reply(
        "host",
        conn,
        HostFrame::WorkspaceResult {
            request_id: request,
            result: serde_json::json!({"root":"/repo/kept","request":{"source":"/elsewhere"},"cwd":"/repo/kept"}),
        },
    );
    let (status, body) = pending.await.unwrap();
    assert_eq!(status, 409, "{body}");
    assert!(body.contains("another folder"), "{body}");
    assert_eq!(state_of(), "failed", "a failed adoption gives the worktree back");

    // A good answer makes it ready, and the start goes to the host in it.
    let pending = start();
    state.hub.probe_reply("host", conn, resolved(heard(&mut rx).await));
    let request = inspected(heard(&mut rx).await);
    state.hub.probe_reply(
        "host",
        conn,
        HostFrame::WorkspaceResult {
            request_id: request,
            result: serde_json::json!({"root":"/repo/kept","request":{"source":"/repo"},"cwd":"/repo/kept"}),
        },
    );
    let started = loop {
        match heard(&mut rx).await {
            CollectorFrame::StartSession { cwd, .. } => break cwd,
            frame @ CollectorFrame::ResolvePath { .. } => state.hub.probe_reply("host", conn, resolved(frame)),
            _ => {}
        }
    };
    assert_eq!(started, "/repo/kept");
    assert_eq!(state_of(), "ready");
    // The host goes away before it answers the start: the request ends.
    state.hub.unregister("host", conn);
    let (status, body) = pending.await.unwrap();
    assert_ne!(status, 200, "{body}");
    state.shutdown.cancel();
}
