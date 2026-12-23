//! The view API over HTTP (client view spec §4, §7; plan 4a-ii): a real
//! collector, with the test writing events straight into its database, as
//! ingest would, and ringing the hub as ingest does.

use hennery_kernel::hosts::Hosts;
use hennery_kernel::operator::Operator;
use hennery_proto::rest::{EventDto, StoredBlock};
use hennery_sessions::AppState;
use hennery_sessions::store::{Deletion, Store};
use hennery_sessions::view::{COALESCE, LIST_COALESCE, RESUME_MAX_EVENTS, RESUME_MAX_GROUPS};
use hennery_view::api::{EntryPage, ItemPage, SessionSummary, SummaryPage, TurnContent, WaitingChanged};
use hennery_view::{Body, Item, fold};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::time::Instant;

/// A second owner, written straight into the database, as `owner.rs`
/// does: nothing in v1 makes one.
const OTHER: &str = "owner-00000000000000b2";

/// How long a test waits for anything the collector sends.
const WAIT: Duration = Duration::from_secs(20);

#[tokio::test]
async fn session_detail_exposes_the_native_id_and_both_list_apis_find_it() {
    use hennery_proto::frames::SessionBody;
    let c = Collector::start().await;
    c.state
        .store
        .create_session("hennery-id", "host-1", "claude", "/tmp", "hat", None)
        .unwrap();
    let client = c.client();
    let read = || client.get(c.url("/api/sessions/hennery-id")).send();
    let before: Value = read().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert!(before.get("agent_session_id").is_none());
    c.state
        .store
        .ingest(
            "hennery-id",
            1,
            &SessionBody::session_started("start", "native-session-42"),
        )
        .unwrap();
    let after: Value = read().await.unwrap().error_for_status().unwrap().json().await.unwrap();
    assert_eq!(after["session_id"], "hennery-id");
    assert_eq!(after["agent_session_id"], "native-session-42");
    for path in ["/api/sessions", "/api/view/sessions"] {
        for query in ["native-session-42", "session-42"] {
            let page: Value = client
                .get(c.url(path))
                .query(&[("q", query), ("hat", "hat")])
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .json()
                .await
                .unwrap();
            assert_eq!(page["sessions"].as_array().unwrap().len(), 1);
            assert_eq!(page["sessions"][0]["session_id"], "hennery-id");
        }
    }
}

#[tokio::test]
async fn work_snapshot_http_matches_list_metadata_and_does_not_acknowledge_results() {
    use hennery_proto::frames::{Indexed, SessionBody, TurnOutcome};
    let c = Collector::start().await;
    c.state
        .store
        .create_session("work-session", "h", "fake", "/tmp", "hat", None)
        .unwrap();
    c.state
        .store
        .ingest("work-session", 1, &SessionBody::session_started("start", "native"))
        .unwrap();
    assert!(
        c.state
            .store
            .open_turn("work-session", "turn", &[json!({"type":"text","text":"work"})])
            .unwrap()
    );
    for (n,body) in [
        SessionBody::TurnStarted {request_id:"turn".into(),turn_id:"turn".into()},
        SessionBody::AcpUpdate {indexed:Indexed {turn_id:Some("turn".into()),..Default::default()},
            payload:json!({"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Finished this turn"}}})},
        SessionBody::TurnEnded {usage:None,turn_id:"turn".into(),outcome:TurnOutcome::Completed,stop_reason:None,error:None},
    ].iter().enumerate() {
        c.state.store.ingest("work-session",n as u64+2,body).unwrap();
    }
    let before = c.state.store.events("work-session", 0, 100).unwrap();
    let client = c.client();
    let mut work: Value = client
        .get(c.url("/api/view/sessions/work-session/work"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(work["content"]["last_message"]["text"], "Finished this turn");
    assert_eq!(work["last_turn"]["outcome"], "completed");
    assert_eq!(work["background"], "not_reported");
    work.as_object_mut().unwrap().remove("content");
    let page: Value = client
        .get(c.url("/api/view/sessions"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["sessions"][0]["work"], work);
    assert!(
        c.state
            .store
            .family_summary("work-session")
            .unwrap()
            .unwrap()
            .review
            .is_some()
    );
    assert_eq!(c.state.store.events("work-session", 0, 100).unwrap(), before);
    assert_eq!(
        client
            .get(c.url("/api/view/sessions/unknown/work"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::NOT_FOUND
    );
    assert_eq!(
        reqwest::Client::new()
            .get(c.url("/api/view/sessions/work-session/work"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::UNAUTHORIZED
    );
}

fn complete_review_turn(c: &Collector, session: &str, name: &str, seq: u64) -> i64 {
    use hennery_proto::frames::{SessionBody, TurnOutcome};
    assert!(
        c.state
            .store
            .open_turn(session, name, &[json!({"type":"text","text":"work"})])
            .unwrap()
    );
    for (n, body) in [
        SessionBody::TurnStarted {
            request_id: name.into(),
            turn_id: name.into(),
        },
        SessionBody::TurnEnded {
            usage: None,
            turn_id: name.into(),
            outcome: TurnOutcome::Completed,
            stop_reason: None,
            error: None,
        },
    ]
    .iter()
    .enumerate()
    {
        for event in c.state.store.ingest(session, seq + n as u64, body).unwrap() {
            c.state.hub.publish(event);
        }
    }
    c.state
        .store
        .family_summary(session)
        .unwrap()
        .unwrap()
        .review
        .unwrap()
        .event_id
}

#[tokio::test]
async fn reading_a_result_updates_another_devices_list_and_does_not_hide_a_newer_completion() {
    let c = Collector::start().await;
    c.session(&c.owner(), "result");
    let first = complete_review_turn(&c, "result", "one", 1);
    let page = c.summaries("").await;
    assert_eq!(page.waiting, 0);
    let mut other_device = c
        .stream(
            "/api/stream/sessions",
            Some(&format!("{}:{}", page.epoch, page.revision)),
        )
        .await;
    assert_eq!(other_device.counted().await.0, 0);
    let reader = c.client();
    let response = reader
        .post(c.url("/api/view/sessions/result/read"))
        .json(&json!({"event_id":first}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert!(other_device.message().await.summary().review.is_none());
    let second = complete_review_turn(&c, "result", "two", 3);
    assert_eq!(
        reader
            .post(c.url("/api/view/sessions/result/read"))
            .json(&json!({"event_id":first}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let page = c.summaries("").await;
    assert_eq!(page.waiting, 0);
    assert_eq!(page.sessions[0].review.as_ref().unwrap().event_id, second);
    let items = c.page("result", "").await;
    assert!(
        items
            .items
            .iter()
            .all(|item| !matches!(&item.body, Body::Unrecognised(u) if u.update_kind == "result_read"))
    );
}

#[tokio::test]
async fn seeing_activity_updates_another_device_without_consuming_newer_work() {
    let c = Collector::start().await;
    c.session(&c.owner(), "result");
    let first = complete_review_turn(&c, "result", "one", 1);
    let page = c.summaries("").await;
    assert_eq!(page.waiting, 0);
    let mut other_device = c
        .stream(
            "/api/stream/sessions",
            Some(&format!("{}:{}", page.epoch, page.revision)),
        )
        .await;
    assert_eq!(other_device.counted().await.0, 0);
    let reader = c.client();
    let response = reader
        .post(c.url("/api/view/sessions/result/seen"))
        .json(&json!({"event_id":first}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert!(other_device.message().await.summary().unseen.is_none());
    let second = complete_review_turn(&c, "result", "two", 3);
    assert_eq!(
        reader
            .post(c.url("/api/view/sessions/result/seen"))
            .json(&json!({"event_id":first}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    let page = c.summaries("").await;
    assert_eq!(page.waiting, 0);
    assert_eq!(page.sessions[0].unseen.as_ref().unwrap().event_id, second);
    let items = c.page("result", "").await;
    assert!(
        items
            .items
            .iter()
            .all(|item| !matches!(&item.body, Body::Unrecognised(u) if u.update_kind == "session_seen"))
    );
}

#[tokio::test]
async fn result_read_route_is_operator_only_scoped_and_rejects_invalid_event_ids() {
    let c = Collector::start().await;
    c.session(&c.owner(), "result");
    c.other_owner("foreign");
    let event = complete_review_turn(&c, "result", "one", 1);
    let path = "/api/view/sessions/result/read";
    assert!(
        !reqwest::Client::new()
            .post(c.url(path))
            .json(&json!({"event_id":event}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    for id in ["foreign", "missing"] {
        assert_eq!(
            c.client()
                .post(c.url(&format!("/api/view/sessions/{id}/read")))
                .json(&json!({"event_id":event}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    for body in [
        json!({"event_id":0}),
        json!({"event_id":-1}),
        json!({"event_id":event,"extra":true}),
        json!({"event_id":"1"}),
    ] {
        assert_eq!(
            c.client().post(c.url(path)).json(&body).send().await.unwrap().status(),
            400
        );
    }
    assert_eq!(
        c.client()
            .post(c.url(path))
            .json(&json!({"event_id":event+100}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(c.summaries("").await.waiting, 0);
}

#[tokio::test]
async fn seen_route_is_operator_only_scoped_and_rejects_invalid_event_ids() {
    let c = Collector::start().await;
    c.session(&c.owner(), "result");
    c.other_owner("foreign");
    let event = complete_review_turn(&c, "result", "one", 1);
    let path = "/api/view/sessions/result/seen";
    assert!(
        !reqwest::Client::new()
            .post(c.url(path))
            .json(&json!({"event_id":event}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    for id in ["foreign", "missing"] {
        assert_eq!(
            c.client()
                .post(c.url(&format!("/api/view/sessions/{id}/seen")))
                .json(&json!({"event_id":event}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    for body in [
        json!({"event_id":0}),
        json!({"event_id":-1}),
        json!({"event_id":event,"extra":true}),
        json!({"event_id":"1"}),
    ] {
        assert_eq!(
            c.client().post(c.url(path)).json(&body).send().await.unwrap().status(),
            400
        );
    }
    assert_eq!(
        c.client()
            .post(c.url(path))
            .json(&json!({"event_id":event+100}))
            .send()
            .await
            .unwrap()
            .status(),
        409
    );
    assert_eq!(c.summaries("").await.waiting, 0);
}

#[tokio::test]
async fn history_id_search_finds_closed_and_failed_sessions_and_is_owner_scoped() {
    let c = Collector::start().await;
    let owner = c.owner();
    for (id, lifecycle) in [
        ("019a0180-1234-7000-8000-000000000001", "closed"),
        ("019a0180-1234-7000-8000-000000000002", "failed"),
    ] {
        c.session(&owner, id);
        c.write(&owner, id, "user_turn", &turn("history"));
        c.conn()
            .execute("UPDATE sessions SET lifecycle=?2 WHERE id=?1", params![id, lifecycle])
            .unwrap();
        let page = c.summaries(&format!("?q={id}&limit=100")).await;
        assert_eq!(page.sessions.len(), 1);
        assert_eq!(page.sessions[0].session.session_id, id);
        assert_eq!(page.sessions[0].session.lifecycle, lifecycle);
    }
    let foreign = "019a0180-1234-7000-8000-000000000003";
    c.other_owner(foreign);
    c.conn()
        .execute("UPDATE sessions SET lifecycle='closed' WHERE id=?1", [foreign])
        .unwrap();
    assert!(
        c.summaries(&format!("?q={foreign}&limit=100"))
            .await
            .sessions
            .is_empty()
    );
}

#[tokio::test]
async fn family_pages_are_operator_only_scoped_and_paginated() {
    let c = Collector::start().await;
    let owner = c.owner();
    let hennery_kernel::hats::HatChange::Done(hat) = c.state.hosts.create_hat("Family", None, 1).unwrap() else {
        panic!()
    };
    c.session(&owner, "parent");
    c.conn()
        .execute("UPDATE sessions SET hat_id=?1 WHERE id='parent'", [&hat.id])
        .unwrap();
    for id in ["child-a", "child-b"] {
        c.session(&owner, id);
        c.conn()
            .execute(
                "UPDATE sessions SET lifecycle='starting',hat_id=?2 WHERE id=?1",
                params![id, hat.id],
            )
            .unwrap();
        c.conn()
            .execute(
                "INSERT INTO session_families(owner_id,child_id,parent_id,root_id,hat_id,created_event_id)
            VALUES (?1,?2,'parent','parent',?3,0)",
                params![owner, id, hat.id],
            )
            .unwrap();
    }
    c.other_owner("foreign-family");
    let path = "/api/view/sessions/parent/family?limit=1";
    assert_eq!(reqwest::get(c.url(path)).await.unwrap().status(), 401);
    let page: Value = c
        .client()
        .get(c.url(path))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(page["children"].as_array().unwrap().len(), 1);
    assert_eq!(page["children"][0]["summary"]["session_id"], "child-a");
    assert_eq!(page["summary"]["family"]["child_counts"]["total"], 2);
    let next: Value = c
        .client()
        .get(c.url("/api/view/sessions/parent/family?limit=1&after=child-a"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(next["children"][0]["summary"]["session_id"], "child-b");
    assert!(next.get("next_cursor").is_none());
    for id in ["foreign-family", "missing", "parent"] {
        assert_eq!(
            c.client()
                .post(c.url(&format!("/api/view/sessions/{id}/takeover")))
                .json(&json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    for invalid in [json!([]), json!({"parent_id":"forged"})] {
        assert_eq!(
            c.client()
                .post(c.url("/api/view/sessions/child-b/takeover"))
                .json(&invalid)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(
        c.client()
            .post(c.url("/api/view/sessions/child-b/takeover"))
            .header("origin", "https://foreign.example")
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        c.client()
            .post(c.url("/api/view/sessions/child-b/takeover"))
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        204
    );
    for id in ["foreign-family", "missing"] {
        assert_eq!(
            c.client()
                .get(c.url(&format!("/api/view/sessions/{id}/family")))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    // Historical cross-hat edges never reveal the other endpoint, even to
    // an operator's family panel for the old hat.
    c.conn()
        .execute("UPDATE sessions SET hat_id='moved' WHERE id='child-a'", [])
        .unwrap();
    let page: Value = c.client().get(c.url(path)).send().await.unwrap().json().await.unwrap();
    assert_eq!(page["children"][0]["summary"]["session_id"], "child-b");
    let moved: Value = c
        .client()
        .get(c.url("/api/view/sessions/child-a/family"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(moved["summary"]["family"].is_null());
}

struct Collector {
    addr: SocketAddr,
    state: AppState,
    db: PathBuf,
    _dir: tempfile::TempDir,
}

impl Collector {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("hennery.db");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = AppState::new(
            Store::open(&db).unwrap(),
            Hosts::open(&db).unwrap(),
            Operator::open(&db).unwrap(),
        );
        tokio::spawn(hennery_sessions::serve(listener, state.clone()));
        Self {
            addr,
            state,
            db,
            _dir: dir,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.addr)
    }

    fn client(&self) -> reqwest::Client {
        hennery_testkit::operator_client(&self.state.operator)
    }

    fn owner(&self) -> String {
        self.state.store.owner_id().to_string()
    }

    /// A connection of the test's own to the collector's database.
    fn conn(&self) -> Connection {
        let conn = Connection::open(&self.db).unwrap();
        conn.busy_timeout(Duration::from_secs(10)).unwrap();
        conn
    }

    /// A session of `owner`'s, as `create_session` writes one.
    fn session(&self, owner: &str, id: &str) {
        self.conn()
            .execute(
                "INSERT INTO sessions(id, host_id, agent, cwd, lifecycle, created_at, last_event_at, owner_id)
                 VALUES (?1, 'host-1', 'fake', '/tmp', 'active', ?2, ?2, ?3)",
                params![id, "2026-10-01T00:00:00.000Z", owner],
            )
            .unwrap();
    }

    /// The second owner, and a session of theirs with one event.
    fn other_owner(&self, id: &str) {
        self.conn()
            .execute(
                "INSERT INTO owners(id, created_at, set_up_at) VALUES (?1, ?2, ?2)",
                params![OTHER, i64::MAX],
            )
            .unwrap();
        self.session(OTHER, id);
        self.write(OTHER, id, "user_turn", &turn("theirs"));
    }

    /// Store an event of `session`'s, stamped now, as the collector does,
    /// with the session's recency; nothing is told of it.
    fn write(&self, owner: &str, session: &str, kind: &str, body: &Value) -> EventDto {
        self.write_as(owner, session, kind, body, true)
    }

    fn write_as(&self, owner: &str, session: &str, kind: &str, body: &Value, recency: bool) -> EventDto {
        let conn = self.conn();
        conn.execute(
            "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
             VALUES (?1, NULL, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?4)",
            params![session, kind, body.to_string(), owner],
        )
        .unwrap();
        let event_id = conn.last_insert_rowid();
        let ts: String = conn
            .query_row("SELECT ts FROM events WHERE event_id = ?1", [event_id], |r| r.get(0))
            .unwrap();
        if recency {
            conn.execute(
                "UPDATE sessions SET last_event_at = ?1, last_event_id = ?2 WHERE id = ?3",
                params![ts, event_id, session],
            )
            .unwrap();
        }
        EventDto {
            event_id,
            session_id: session.to_string(),
            host_seq: None,
            kind: kind.to_string(),
            body: body.clone(),
            ts,
        }
    }

    /// Store `bodies` as acp updates of `session`'s in one transaction, and
    /// ring the hub once, for the last.
    fn events_at_once(&self, session: &str, bodies: &[Value]) -> EventDto {
        let mut conn = self.conn();
        let tx = conn.transaction().unwrap();
        let mut last = 0;
        for body in bodies {
            tx.execute(
                "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                 VALUES (?1, NULL, 'acp_update', ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?3)",
                params![session, body.to_string(), self.owner()],
            )
            .unwrap();
            last = tx.last_insert_rowid();
        }
        tx.commit().unwrap();
        let event = EventDto {
            event_id: last,
            session_id: session.to_string(),
            host_seq: None,
            kind: "acp_update".into(),
            body: bodies.last().unwrap().clone(),
            ts: String::new(),
        };
        self.state.hub.publish(event.clone());
        event
    }

    /// Store an event of the owner's and ring the hub, as ingest does.
    fn event(&self, session: &str, kind: &str, body: &Value) -> EventDto {
        let event = self.write(&self.owner(), session, kind, body);
        self.state.hub.publish(event.clone());
        event
    }

    /// A recorded session (`hennery-view`'s fixtures) stored as the
    /// owner's session `session`, read back as stored.
    fn recorded(&self, fixture: &str, session: &str) -> Vec<EventDto> {
        self.session(&self.owner(), session);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../hennery-view/tests/fixtures")
            .join(format!("{fixture}.jsonl"));
        let text = std::fs::read_to_string(path).unwrap();
        for line in text.lines() {
            let event: EventDto = serde_json::from_str(line).unwrap();
            self.write(&self.owner(), session, &event.kind, &event.body);
        }
        self.state.store.events(session, 0, u32::MAX).unwrap()
    }

    async fn page(&self, session: &str, query: &str) -> ItemPage {
        let resp = self
            .client()
            .get(self.url(&format!("/api/view/sessions/{session}{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        resp.json().await.unwrap()
    }

    async fn summaries(&self, query: &str) -> SummaryPage {
        let resp = self
            .client()
            .get(self.url(&format!("/api/view/sessions{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        resp.json().await.unwrap()
    }

    /// An SSE stream, with `Last-Event-ID` if given.
    async fn stream(&self, path: &str, last_event_id: Option<&str>) -> Sse {
        self.stream_as(&self.client(), path, last_event_id).await
    }

    /// An SSE stream of the operator's session `client` holds.
    async fn stream_as(&self, client: &reqwest::Client, path: &str, last_event_id: Option<&str>) -> Sse {
        let mut req = client.get(self.url(path));
        if let Some(id) = last_event_id {
            req = req.header("last-event-id", id);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), 200);
        Sse {
            resp,
            reader: Reader::default(),
        }
    }
}

fn turn(turn_id: &str) -> Value {
    json!({"turn_id": turn_id, "content": [{"type": "text", "text": "go"}]})
}

fn acp(update: Value) -> Value {
    json!({"kind": "acp_update", "indexed": {}, "payload": {"sessionId": "a", "update": update}})
}

fn chunk(text: &str) -> Value {
    acp(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}))
}

fn tool(call: &str, status: &str) -> Value {
    acp(json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Run", "status": status}))
}

/// One SSE message.
#[derive(Debug)]
struct Message {
    event: String,
    data: String,
    id: Option<String>,
}

impl Message {
    fn item(&self) -> Item {
        assert_eq!(self.event, "item", "{self:?}");
        serde_json::from_str(&self.data).unwrap()
    }

    fn summary(&self) -> SessionSummary {
        assert_eq!(self.event, "session_upsert", "{self:?}");
        serde_json::from_str(&self.data).unwrap()
    }
}

struct Sse {
    resp: reqwest::Response,
    reader: Reader,
}

/// The SSE wire format, read from raw chunks: a chunk may end anywhere,
/// inside a character too, so bytes are held until a message is whole,
/// and only a whole message is decoded.
#[derive(Default)]
struct Reader {
    buf: Vec<u8>,
}

impl Reader {
    fn feed(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// The next whole message, keep-alives skipped.
    fn next(&mut self) -> Option<Message> {
        // `\n` is never a byte of a multi-byte character: a split there
        // leaves every character whole.
        while let Some(end) = self.buf.windows(2).position(|w| w == b"\n\n") {
            let block: Vec<u8> = self.buf.drain(..end + 2).collect();
            let block = std::str::from_utf8(&block).expect("an SSE message in UTF-8");
            let mut message = Message {
                event: "message".into(),
                data: String::new(),
                id: None,
            };
            let mut fields = false;
            for line in block.lines() {
                let Some((field, value)) = line.split_once(':') else {
                    continue;
                };
                let value = value.strip_prefix(' ').unwrap_or(value).to_string();
                match field {
                    "event" => message.event = value,
                    "data" => message.data = value,
                    "id" => message.id = Some(value),
                    _ => continue,
                }
                fields = true;
            }
            if fields {
                return Some(message);
            }
        }
        None
    }
}

impl Sse {
    /// The next message, keep-alives skipped; `None` once the stream ends.
    async fn next(&mut self) -> Option<Message> {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(message) = self.reader.next() {
                return Some(message);
            }
            let chunk = tokio::time::timeout_at(deadline, self.resp.chunk())
                .await
                .expect("an SSE message in time")
                .unwrap()?;
            self.reader.feed(&chunk);
        }
    }

    async fn message(&mut self) -> Message {
        self.next().await.expect("the stream ended")
    }

    /// The list stream's next message is `waiting_changed`: its count and
    /// its id.
    async fn counted(&mut self) -> (u32, Option<String>) {
        let message = self.message().await;
        assert_eq!(message.event, "waiting_changed", "{message:?}");
        let count: WaitingChanged = serde_json::from_str(&message.data).unwrap();
        (count.count, message.id)
    }

    /// The stream sends `resync_required`, and ends.
    async fn resyncs(&mut self) {
        let message = self.message().await;
        assert_eq!(
            (message.event.as_str(), message.data.as_str()),
            ("resync_required", "{}")
        );
        assert!(self.next().await.is_none(), "the stream goes on after a resync");
    }
}

fn none_answerable(_: &str) -> bool {
    false
}

const RECORDINGS: [&str; 2] = ["claude-agent-acp-0.81.0", "codex-acp-1.13.0"];

/// A2: the tail page is the fold of the session's last `limit` groups, and
/// pages before it walk back to the start: every item once, and the
/// session's whole fold in all.
#[tokio::test]
async fn a_page_is_the_fold_of_its_last_turns_and_pages_walk_back_to_the_start() {
    let collector = Collector::start().await;
    for (n, recording) in RECORDINGS.iter().enumerate() {
        let session = format!("session-{n}");
        let events = collector.recorded(recording, &session);
        let starts: Vec<usize> = (0..events.len()).filter(|&i| events[i].kind == "user_turn").collect();
        let page = collector.page(&session, "?limit=3").await;
        let third_last = starts[starts.len() - 3];
        assert_eq!(page.items, fold(&events[third_last..], &none_answerable), "{recording}");
        assert!(page.older);
        assert_eq!(page.revision, events.last().unwrap().event_id);
        assert!(!page.epoch.is_empty());

        let mut pages = vec![collector.page(&session, "?limit=2").await];
        while pages.last().unwrap().older {
            let first = &pages.last().unwrap().items[0];
            let turn = first.turn_id.as_deref().expect("an older page's turn");
            pages.push(collector.page(&session, &format!("?limit=2&before_turn={turn}")).await);
            assert!(pages.len() <= starts.len(), "{recording}: pages never end");
        }
        let walked: Vec<Item> = pages.into_iter().rev().flat_map(|page| page.items).collect();
        assert_eq!(walked, fold(&events, &none_answerable), "{recording}");
    }
}

/// A2: a `before_turn` that names no turn of the session is refused.
#[tokio::test]
async fn a_page_refuses_a_turn_the_session_does_not_have() {
    let collector = Collector::start().await;
    collector.recorded(RECORDINGS[0], "s");
    for query in ["?before_turn=nope", "?before_turn=start", "?before_turn=event-1"] {
        let resp = collector
            .client()
            .get(collector.url(&format!("/api/view/sessions/s{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{query}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "invalid", "{query}");
    }
}

/// A2: a `limit` that is not a whole number is refused.
#[tokio::test]
async fn a_page_refuses_a_limit_that_is_not_a_number() {
    let collector = Collector::start().await;
    collector.recorded(RECORDINGS[0], "s");
    for query in ["?limit=x", "?limit=-1"] {
        let resp = collector
            .client()
            .get(collector.url(&format!("/api/view/sessions/s{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{query}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "invalid", "{query}");
    }
}

/// A1, F2: an unknown session and another owner's answer 404 on the page
/// and on the item stream, and read no event to say so.
#[tokio::test]
async fn an_unknown_or_foreign_session_is_404_and_reads_nothing() {
    let collector = Collector::start().await;
    collector.other_owner("theirs");
    let c = collector.client();
    let before = collector.state.store.view_reads();
    for session in ["nope", "theirs"] {
        for path in [
            format!("/api/view/sessions/{session}"),
            format!("/api/stream/view/sessions/{session}"),
            format!("/api/view/sessions/{session}/turns/lost"),
        ] {
            let resp = c.get(collector.url(&path)).send().await.unwrap();
            assert_eq!(resp.status(), 404, "{path}");
            assert_eq!(resp.json::<Value>().await.unwrap()["code"], "not_found", "{path}");
        }
    }
    assert_eq!(collector.state.store.view_reads(), before);
    // The control: the owner's own session is read.
    collector.session(&collector.owner(), "mine");
    collector.page("mine", "").await;
    assert!(collector.state.store.view_reads() > before);
}

/// Plan 4a-i's hand-off (frontend §6.1 "send again"): the prompt of a turn
/// that was not delivered is served whole, as stored; any other turn,
/// another session's included, is 404.
#[tokio::test]
async fn a_turn_not_delivered_is_served_to_send_again() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.session(&owner, "other");
    let long = "x".repeat(hennery_view::cap::TEXT_MAX_BYTES + 1);
    let image = json!({"type": "image", "mimeType": "image/png", "sha256": "ab".repeat(32), "size": 3});
    for (turn, session, state, content) in [
        (
            "lost",
            "s",
            "not_delivered",
            json!([{"type": "text", "text": "go"}, image]),
        ),
        ("long", "s", "not_delivered", json!([{"type": "text", "text": long}])),
        ("sent", "s", "ended", json!([{"type": "text", "text": "go"}])),
        (
            "elsewhere",
            "other",
            "not_delivered",
            json!([{"type": "text", "text": "go"}]),
        ),
    ] {
        collector
            .conn()
            .execute(
                "INSERT INTO turns(turn_id, session_id, content, created_at, owner_id, state)
                 VALUES (?1, ?2, ?3, '2026-10-01T00:00:00.000Z', ?4, ?5)",
                params![turn, session, content.to_string(), owner, state],
            )
            .unwrap();
    }
    let get = |turn: &str| {
        collector
            .client()
            .get(collector.url(&format!("/api/view/sessions/s/turns/{turn}")))
            .send()
    };
    let resp = get("lost").await.unwrap();
    assert_eq!(resp.status(), 200);
    let lost: TurnContent = resp.json().await.unwrap();
    assert_eq!(
        serde_json::to_value(&lost).unwrap(),
        json!({"turn_id": "lost", "content": [{"type": "text", "text": "go"}, image]})
    );
    // Whole, past the cap a `user_turn` item has (the security review's
    // B-4): sent again, it is the prompt as written.
    let long: TurnContent = get("long").await.unwrap().json().await.unwrap();
    assert!(
        matches!(&long.content[..], [StoredBlock::Text { text }] if text.len() == hennery_view::cap::TEXT_MAX_BYTES + 1)
    );
    for turn in ["sent", "elsewhere", "nope"] {
        let resp = get(turn).await.unwrap();
        assert_eq!(resp.status(), 404, "{turn}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "not_found", "{turn}");
    }
}

/// Client view §7: one owner never sees another's summaries, on the page
/// or on the list stream.
#[tokio::test]
async fn one_owner_never_sees_anothers_summaries() {
    let collector = Collector::start().await;
    collector.other_owner("theirs");
    collector.session(&collector.owner(), "mine");
    collector.write(&collector.owner(), "mine", "user_turn", &turn("t1"));
    let page = collector.summaries("").await;
    let listed: Vec<&str> = page.sessions.iter().map(|s| s.session.session_id.as_str()).collect();
    assert_eq!(listed, ["mine"]);
    assert!(collector.summaries("?q=theirs").await.sessions.is_empty());

    let after = format!("{}:{}", page.epoch, page.revision);
    let mut stream = collector
        .stream(&format!("/api/stream/sessions?after={after}"), None)
        .await;
    assert_eq!(stream.counted().await, (0, Some(after.clone())));
    let theirs = collector.write(OTHER, "theirs", "user_turn", &turn("t2"));
    collector.state.hub.publish(theirs);
    let mine = collector.event("mine", "user_turn", &turn("t3"));
    // The whole burst, up to the message carrying its id: only `mine`.
    let until = format!("{}:{}", page.epoch, mine.event_id);
    loop {
        let message = stream.message().await;
        if message.event == "session_upsert" {
            assert_eq!(message.summary().session.session_id, "mine");
        }
        if message.id.as_deref() == Some(until.as_str()) {
            break;
        }
    }
    // Nothing of theirs was held behind it: the next message is ours.
    collector.session(&collector.owner(), "sentinel");
    collector.event("sentinel", "user_turn", &turn("t4"));
    assert_eq!(stream.message().await.summary().session.session_id, "sentinel");
}

/// A7, the security review's B-5: `question_waits` is set by an open
/// question, an answer queued for it or not; a question no longer open
/// sets none.
#[tokio::test]
async fn a_summary_says_whether_a_question_waits() {
    let collector = Collector::start().await;
    for session in ["asks", "answered", "quiet", "withdrawn"] {
        collector.session(&collector.owner(), session);
        collector.write(&collector.owner(), session, "user_turn", &turn(session));
    }
    question(&collector, "asks", "p1", "asks");
    question(&collector, "answered", "p2", "answered");
    question(&collector, "withdrawn", "p3", "withdrawn");
    collector
        .conn()
        .execute("UPDATE pending SET state = 'cancelled' WHERE pending_id = 'p3'", [])
        .unwrap();
    let resp = collector
        .client()
        .post(collector.url("/api/sessions/answered/pending/p2/answer"))
        .json(&json!({"option_id": "allow"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 202);
    let page = collector.summaries("").await;
    let mut waits: Vec<(&str, bool)> = page
        .sessions
        .iter()
        .map(|s| (s.session.session_id.as_str(), s.question_waits))
        .collect();
    waits.sort();
    // Queued, not delivered: the agent still waits on it.
    assert_eq!(
        waits,
        [
            ("answered", true),
            ("asks", true),
            ("quiet", false),
            ("withdrawn", false)
        ]
    );
}

/// A permission question `pending_id` of `session`'s, asked in `turn`:
/// its event and its record, as ingest writes them; nothing is told.
fn question(collector: &Collector, session: &str, pending_id: &str, turn: &str) -> EventDto {
    let payload = json!({"toolCall": {"toolCallId": "c1", "title": "Write a.txt"},
                         "options": [{"optionId": "allow", "name": "Yes", "kind": "allow_once"}]});
    let event = collector.write(
        &collector.owner(),
        session,
        "pending_opened",
        &json!({"kind": "pending_opened", "pending_id": pending_id,
                "indexed": {"turn_id": turn, "pending": {"id": pending_id, "kind": "permission", "option_ids": ["allow"]}},
                "payload": payload}),
    );
    collector
        .conn()
        .execute(
            "INSERT INTO pending(pending_id, session_id, kind, turn_id, option_ids, payload, state, opened_at, owner_id)
             VALUES (?1, ?2, 'permission', ?3, '[\"allow\"]', ?4, 'open', ?5, ?6)",
            params![pending_id, session, turn, payload.to_string(), event.ts, collector.owner()],
        )
        .unwrap();
    event
}

#[tokio::test]
async fn question_lookup_is_owned_bounded_and_matches_the_live_overlay() {
    let c = Collector::start().await;
    c.session(&c.owner(), "s");
    c.session(&c.owner(), "elsewhere");
    c.other_owner("foreign");
    c.write(OTHER, "foreign", "pending_opened", &json!({"pending_id":"foreign-p"}));
    c.conn()
        .execute(
            "INSERT INTO pending(pending_id,session_id,kind,option_ids,payload,state,opened_at,owner_id)
        VALUES ('foreign-p','foreign','permission','[]','{}','open','t',?1)",
            [OTHER],
        )
        .unwrap();
    let opened = question(&c, "s", "p1", "outside");
    // An event naming an id is not proof the pending row belongs here.
    c.write(&c.owner(), "elsewhere", "pending_opened", &json!({"pending_id":"p1"}));
    let path = "/api/view/sessions/s/questions/p1";
    let response = c.client().get(c.url(path)).send().await.unwrap();
    assert_eq!(response.status(), 200);
    let before: Item = response.json().await.unwrap();
    assert_eq!(before.version, opened.event_id);
    assert_eq!(before.turn_id, None);
    let Body::Question(q) = &before.body else { panic!() };
    assert!(q.answerable);
    for path in [
        "/api/view/sessions/elsewhere/questions/p1",
        "/api/view/sessions/foreign/questions/p1",
        "/api/view/sessions/foreign/questions/foreign-p",
        "/api/view/sessions/unknown/questions/p1",
        "/api/view/sessions/s/questions/unknown",
    ] {
        assert_eq!(
            c.client().get(c.url(path)).send().await.unwrap().status(),
            404,
            "{path}"
        );
    }
    assert_eq!(
        c.client()
            .post(c.url("/api/sessions/s/pending/p1/answer"))
            .json(&json!({"option_id":"allow"}))
            .send()
            .await
            .unwrap()
            .status(),
        202
    );
    let after: Item = c.client().get(c.url(path)).send().await.unwrap().json().await.unwrap();
    assert!(after.version > before.version);
    let Body::Question(q) = &after.body else { panic!() };
    assert!(q.answered && !q.answerable);
    assert_eq!(
        c.page("s", "").await.items.iter().find(|i| i.id == after.id),
        Some(&after)
    );
    c.conn()
        .execute(
            "UPDATE pending SET state='cancelled', reason='agent_withdrew' WHERE pending_id='p1'",
            [],
        )
        .unwrap();
    c.write(
        &c.owner(),
        "s",
        "pending_cancelled",
        &json!({"pending_id":"p1", "reason":"agent_withdrew"}),
    );
    let cancelled: Item = c.client().get(c.url(path)).send().await.unwrap().json().await.unwrap();
    let Body::Question(q) = cancelled.body else { panic!() };
    assert!(!q.answerable);
    assert_eq!(q.state, hennery_proto::rest::PendingState::Cancelled);
    let long = "p".repeat(hennery_view::cap::ID_MAX_BYTES + 1);
    assert_eq!(
        c.client()
            .get(c.url(&format!("/api/view/sessions/s/questions/{long}")))
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
    c.conn()
        .execute("UPDATE sessions SET lifecycle='closed' WHERE id='s'", [])
        .unwrap();
    assert!(matches!(
        c.state.store.delete_session("s", None).unwrap(),
        Deletion::Done { .. }
    ));
    assert_eq!(c.client().get(c.url(path)).send().await.unwrap().status(), 404);
}

/// A session with a turn, whose page has been read: the stream's anchor.
async fn opened(collector: &Collector, session: &str) -> String {
    collector.session(&collector.owner(), session);
    collector.write(&collector.owner(), session, "user_turn", &turn("t1"));
    let page = collector.page(session, "").await;
    format!("{}:{}", page.epoch, page.revision)
}

/// Wait until `stream` follows live events: past its resume, which reads
/// whatever is stored by then and sends it at once, in one burst.
async fn live(collector: &Collector, stream: &mut Sse) {
    let event = collector.event("s", "acp_update", &tool("live", "pending"));
    let item = stream.message().await.item();
    assert_eq!((item.id.ends_with(":tool:live"), item.version), (true, event.event_id));
}

fn epoch_of(anchor: &str) -> &str {
    anchor.rsplit_once(':').unwrap().0
}

/// A-1: a stream opened at the page's revision sends nothing for what
/// the page has, then each change, its id the event that made it.
#[tokio::test]
async fn a_fresh_stream_sends_nothing_until_an_event_then_its_upsert() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    let event = collector.event("s", "acp_update", &tool("c1", "pending"));
    let message = stream.message().await;
    let item = message.item();
    assert_eq!(item.id, "t1:tool:c1");
    assert_eq!(item.version, event.event_id);
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), event.event_id)));
}

/// The stream subscribes before it reads anything: an event stored and
/// rung the moment its headers arrive is sent.
#[tokio::test]
async fn an_event_right_after_the_stream_opens_is_sent() {
    let collector = Collector::start().await;
    opened(&collector, "s").await;
    for n in 0..20 {
        let page = collector.page("s", "").await;
        let anchor = format!("{}:{}", page.epoch, page.revision);
        let mut stream = collector
            .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
            .await;
        let call = format!("c{n}");
        collector.event("s", "acp_update", &tool(&call, "pending"));
        assert_eq!(stream.message().await.item().id, format!("t1:tool:{call}"));
    }
}

/// A5, client view §7: a reconnect gets exactly what changed since its
/// id: each item once, as it stands, only the last message carrying the
/// id, which is the session's revision.
#[tokio::test]
async fn a_resume_sends_exactly_the_missed_items_once() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let owner = collector.owner();
    let tool_first = collector.write(&owner, "s", "acp_update", &tool("x", "pending"));
    collector.write(&owner, "s", "acp_update", &chunk("y1"));
    collector.write(&owner, "s", "acp_update", &chunk("y2"));
    collector.write(
        &owner,
        "s",
        "acp_update",
        &acp(json!({"sessionUpdate": "usage_update"})),
    );
    let tool_last = collector.write(&owner, "s", "acp_update", &tool("x", "completed"));
    let plan = collector.write(
        &owner,
        "s",
        "acp_update",
        &acp(json!({"sessionUpdate": "plan", "entries": [{"content": "z"}]})),
    );
    assert!(tool_first.event_id < tool_last.event_id);
    let mut stream = collector.stream("/api/stream/view/sessions/s", Some(&anchor)).await;
    let mut got = Vec::new();
    loop {
        let message = stream.message().await;
        let last = message.id.is_some();
        got.push(message);
        if last {
            break;
        }
    }
    let items: Vec<(String, i64)> = got.iter().map(|m| (m.item().id, m.item().version)).collect();
    assert_eq!(
        items,
        [
            ("t1:tool:x".to_string(), tool_last.event_id),
            ("t1:1".to_string(), tool_first.event_id + 2),
            ("t1:plan".to_string(), plan.event_id),
        ]
    );
    let Body::Message(text) = &got[1].item().body else {
        panic!("a message");
    };
    assert_eq!(text.text, "y1y2");
    assert_eq!(
        got.last().unwrap().id,
        Some(format!("{}:{}", epoch_of(&anchor), plan.event_id))
    );
}

const ITEMS: &str = "/api/stream/view/sessions/s";

/// A-1: an item stream with no anchor cannot resume: it resyncs.
#[tokio::test]
async fn an_item_stream_with_no_anchor_resyncs() {
    let collector = Collector::start().await;
    opened(&collector, "s").await;
    collector.stream(ITEMS, None).await.resyncs().await;
}

/// A-1: an anchor that is not `<epoch>:<revision>` resyncs.
#[tokio::test]
async fn an_item_stream_with_an_unreadable_anchor_resyncs() {
    let collector = Collector::start().await;
    opened(&collector, "s").await;
    collector
        .stream(&format!("{ITEMS}?after=nonsense"), None)
        .await
        .resyncs()
        .await;
}

/// A-1: an anchor of another collector process, or fold, resyncs.
#[tokio::test]
async fn an_item_stream_anchored_in_another_epoch_resyncs() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let revision = anchor.rsplit_once(':').unwrap().1;
    collector
        .stream(ITEMS, Some(&format!("1.0000000000000000:{revision}")))
        .await
        .resyncs()
        .await;
}

/// A5: a revision the session never reached resyncs.
#[tokio::test]
async fn an_item_stream_anchored_past_the_revision_resyncs() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let revision: i64 = anchor.rsplit_once(':').unwrap().1.parse().unwrap();
    collector
        .stream(ITEMS, Some(&format!("{}:{}", epoch_of(&anchor), revision + 1)))
        .await
        .resyncs()
        .await;
}

/// The review's A-1: `Last-Event-ID` decides, whatever `?after=` says.
#[tokio::test]
async fn the_last_event_id_header_wins_over_after() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    collector
        .stream(&format!("{ITEMS}?after={anchor}"), Some("nonsense"))
        .await
        .resyncs()
        .await;
}

/// A-10: past `RESUME_MAX_GROUPS` turns since the anchor, a resume
/// resyncs; at it, it is sent.
#[tokio::test]
async fn a_resume_past_its_turn_cap_resyncs() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let epoch = epoch_of(&anchor).to_string();
    for n in 0..=RESUME_MAX_GROUPS {
        collector.write(&collector.owner(), "s", "user_turn", &turn(&format!("g{n}")));
    }
    collector.stream(ITEMS, Some(&anchor)).await.resyncs().await;
    let groups = collector.page("s", "").await;
    let anchor = format!("{epoch}:{}", groups.revision);
    for n in 0..RESUME_MAX_GROUPS {
        collector.write(&collector.owner(), "s", "user_turn", &turn(&format!("h{n}")));
    }
    let mut stream = collector.stream(ITEMS, Some(&anchor)).await;
    assert_eq!(stream.message().await.item().id, "h0:0");
}

/// A-10: past `RESUME_MAX_EVENTS` events since the anchor, a resume
/// resyncs.
#[tokio::test]
async fn a_resume_past_its_event_cap_resyncs() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    collector
        .conn()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= ?1)
             INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
             SELECT 's', NULL, 'git_state', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
            params![RESUME_MAX_EVENTS, collector.owner()],
        )
        .unwrap();
    collector.stream(ITEMS, Some(&anchor)).await.resyncs().await;
}

/// A live turn far past the group's budget streams whole: every item
/// arrives, and nothing is elided (the stream's fold holds a window of
/// the group, not the group).
#[tokio::test]
async fn a_live_turn_past_the_group_budget_streams_whole() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    let made = hennery_view::cap::GROUP_MAX_ITEMS + 500;
    for n in 0..made - 1 {
        collector.write(
            &collector.owner(),
            "s",
            "acp_update",
            &tool(&format!("c{n}"), "completed"),
        );
    }
    collector.event("s", "acp_update", &tool(&format!("c{}", made - 1), "completed"));
    let mut seen = std::collections::BTreeSet::new();
    while seen.len() < made {
        let item = stream.message().await.item();
        assert!(
            !matches!(&item.body, Body::Marker(marker) if marker.marker == hennery_view::MarkerKind::Elided),
            "elided"
        );
        if let Some(call) = item.id.strip_prefix("t1:tool:c") {
            assert!(seen.insert(call.parse::<usize>().unwrap()), "{} twice", item.id);
        }
    }
    assert_eq!(seen.len(), made);
    assert_eq!(seen.iter().next_back(), Some(&(made - 1)));
}

/// An item the stream's window let go, changed by a later event of the
/// same turn, streams as it stands: read back from the index with what
/// it had, the change applied, rather than made again from the change
/// alone.
#[tokio::test]
async fn an_item_the_window_let_go_streams_its_change_as_it_stands() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    collector.event("s", "acp_update", &tool("old", "pending"));
    assert_eq!(stream.message().await.item().id, "t1:tool:old");
    let made = hennery_view::cap::WINDOW_MAX_ITEMS + 50;
    for n in 0..made - 1 {
        collector.write(
            &collector.owner(),
            "s",
            "acp_update",
            &tool(&format!("c{n}"), "completed"),
        );
    }
    collector.event("s", "acp_update", &tool(&format!("c{}", made - 1), "completed"));
    let mut seen = 0;
    while seen < made {
        let item = stream.message().await.item();
        assert!(item.id.starts_with("t1:tool:c"), "{}", item.id);
        seen += 1;
    }
    // The change alone: no title. The item keeps the title it had.
    let done = collector.event(
        "s",
        "acp_update",
        &acp(json!({"sessionUpdate": "tool_call_update", "toolCallId": "old", "status": "completed"})),
    );
    let item = stream.message().await.item();
    assert_eq!((item.id.as_str(), item.version), ("t1:tool:old", done.event_id));
    let Body::ToolCall(call) = &item.body else {
        panic!("{item:?}")
    };
    assert_eq!(
        (call.title.as_deref(), call.status.as_deref()),
        (Some("Run"), Some("completed"))
    );
}

/// A5: chunks read within `COALESCE` of the first are merged into one
/// upsert, sent no sooner than `COALESCE` after it.
#[tokio::test]
async fn chunks_are_held_and_sent_merged() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut stream).await;
    // Stored together and rung once (the plan review's 6): the stream
    // reads all three at once, whatever the machine's load.
    let start = Instant::now();
    let last = collector.events_at_once("s", &[chunk("a"), chunk("b"), chunk("c")]);
    let message = stream.message().await;
    assert!(start.elapsed() >= COALESCE, "sent after {:?}", start.elapsed());
    let item = message.item();
    let Body::Message(text) = &item.body else {
        panic!("a message: {item:?}");
    };
    assert_eq!((text.text.as_str(), item.version), ("abc", last.event_id));
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), last.event_id)));
}

/// A5: anything else flushes the held chunks first, in one burst.
#[tokio::test]
async fn a_tool_call_after_held_chunks_comes_after_their_message() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut stream).await;
    collector.event("s", "acp_update", &chunk("a"));
    let call = collector.event("s", "acp_update", &tool("c1", "pending"));
    assert_eq!(stream.message().await.item().id, "t1:1");
    let message = stream.message().await;
    assert_eq!(message.item().id, "t1:tool:c1");
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), call.event_id)));
}

/// Plan 4a-i decision 12: events read together across a new turn send
/// the ended turn's changes first, their id the event before the turn's:
/// the fold never holds two turns' changes.
#[tokio::test]
async fn a_new_turn_sends_what_the_last_turn_changed_first() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut stream).await;
    let owner = collector.owner();
    let said = collector.write(&owner, "s", "acp_update", &chunk("a"));
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    // One ring for the three: they are read in one batch.
    let call = collector.event("s", "acp_update", &tool("c1", "pending"));
    let message = stream.message().await;
    assert_eq!(message.item().id, "t1:1");
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), said.event_id)));
    let message = stream.message().await;
    assert_eq!((message.item().id.as_str(), message.id.as_deref()), ("t2:0", None));
    let message = stream.message().await;
    assert_eq!(message.item().id, "t2:tool:c1");
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), call.event_id)));
}

/// A4, the review's A-8: a question asked in a turn before the current
/// one, answered now, is sent as the store holds it: answered, no longer
/// answerable, in its own turn. The page shows it so too.
#[tokio::test]
async fn a_question_answered_after_the_next_prompt_is_sent_from_the_store() {
    let collector = Collector::start().await;
    collector.session(&collector.owner(), "s");
    collector.write(&collector.owner(), "s", "user_turn", &turn("t1"));
    question(&collector, "s", "p1", "t1");
    // The record's turn id is not where it is shown: the fold places a
    // question in the group its `pending_opened` is in, and so does the
    // store's (4a-i's whole-branch review).
    collector
        .conn()
        .execute("UPDATE pending SET turn_id = 'elsewhere' WHERE pending_id = 'p1'", [])
        .unwrap();
    collector.write(&collector.owner(), "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "").await;
    let anchor = format!("{}:{}", page.epoch, page.revision);
    let asked = page.items.iter().find(|i| i.id == "question:p1").unwrap();
    let Body::Question(q) = &asked.body else { panic!() };
    assert!(q.answerable && !q.answered);

    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut stream).await;
    let resp = collector
        .client()
        .post(collector.url("/api/sessions/s/pending/p1/answer"))
        .json(&json!({"option_id": "allow"}))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 202);
    let submitted = collector.state.store.revision("s").unwrap();
    let item = stream.message().await.item();
    assert_eq!((item.id.as_str(), item.turn_id.as_deref()), ("question:p1", Some("t1")));
    let lookup: Item = collector
        .client()
        .get(collector.url("/api/view/sessions/s/questions/p1"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lookup, item, "HTTP and SSE must agree at equal versions");
    assert_eq!(item.version, submitted);
    let Body::Question(q) = &item.body else { panic!() };
    assert!(q.answered && !q.answerable);

    let page = collector.page("s", "").await;
    let shown = page.items.iter().find(|i| i.id == "question:p1").unwrap();
    assert_eq!(shown, &item);
    // A page of its own turn alone, which holds no event of the answer:
    // the store's record says it is answered (A4).
    let earlier = collector.page("s", "?before_turn=t2").await;
    let shown = earlier.items.iter().find(|i| i.id == "question:p1").unwrap();
    assert_eq!(shown, &item);
    // A resume from before the answer: the question, from the store.
    let mut resumed = collector.stream("/api/stream/view/sessions/s", Some(&anchor)).await;
    let mut sent = Vec::new();
    loop {
        let message = resumed.message().await;
        let last = message.id.is_some();
        sent.push(message.item());
        if last {
            break;
        }
    }
    assert!(sent.contains(&item), "{sent:?}");
}

/// A8, ACP core §9: a resume sends one upsert per session changed since
/// its id, its last carrying the owner's revision; a summary equal to the
/// one this stream last sent is not sent again.
#[tokio::test]
async fn the_list_stream_resumes_once_per_session_and_never_repeats_a_summary() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    for session in ["a", "b", "c"] {
        collector.session(&owner, session);
        collector.write(&owner, session, "user_turn", &turn(session));
    }
    let page = collector.summaries("").await;
    let anchor = format!("{}:{}", page.epoch, page.revision);
    collector.write(&owner, "a", "acp_update", &chunk("1"));
    collector.write(&owner, "b", "acp_update", &chunk("1"));
    let last = collector.write(&owner, "a", "acp_update", &chunk("2"));
    let mut stream = collector.stream("/api/stream/sessions", Some(&anchor)).await;
    let first = stream.message().await;
    let second = stream.message().await;
    let sent: Vec<String> = [&first, &second]
        .iter()
        .map(|m| m.summary().session.session_id)
        .collect();
    assert_eq!(sent, ["b", "a"]);
    assert_eq!((first.id, second.id.as_deref()), (None, None));
    // The burst ends with the count, which carries the id.
    assert_eq!(
        stream.counted().await,
        (0, Some(format!("{}:{}", page.epoch, last.event_id)))
    );
    // The latest summary (the plan review's 3c): as of `a`'s last event.
    assert_eq!(second.summary().session.last_event_at, last.ts);

    // An event that leaves `a`'s summary as it was sends nothing for it.
    let same = collector.write_as(&owner, "a", "git_state", &json!({}), false);
    collector.state.hub.publish(same);
    let changed = collector.event("c", "acp_update", &chunk("1"));
    let message = stream.message().await;
    assert_eq!(message.summary().session.session_id, "c");
    assert_eq!(message.id, Some(format!("{}:{}", page.epoch, changed.event_id)));
}

const LIST: &str = "/api/stream/sessions";

#[tokio::test]
async fn sidebar_pins_persist_across_filters_and_stream_without_changing_idle_holds() {
    let c = Collector::start().await;
    c.session(&c.owner(), "saved");
    c.event("saved", "session_started", &json!({}));
    c.other_owner("foreign-pin");
    c.conn()
        .execute("UPDATE sessions SET sidebar_pinned=1 WHERE owner_id=?1", [OTHER])
        .unwrap();
    let before = c.summaries("").await;
    assert!(before.sidebar_pins.is_empty());
    let anchor = format!("{}:{}", before.epoch, before.revision);
    let mut stream = c.stream(LIST, Some(&anchor)).await;
    stream.counted().await;
    let response = c
        .client()
        .patch(c.url("/api/sessions/saved"))
        .json(&json!({"sidebar_pinned":true}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.json::<Value>().await.unwrap()["sidebar_pinned"], true);
    let changed = stream.message().await.summary();
    assert!(changed.session.sidebar_pinned);
    assert_eq!(changed.session.session_id, "saved");
    assert!(!c.state.store.idle_hold("saved").unwrap().unwrap().pinned);
    // A fresh connection sees the saved pin, even outside every overview filter.
    let reopened = Store::open(&c.db).unwrap();
    assert!(reopened.find_session_item("saved").unwrap().unwrap().sidebar_pinned);
    let filtered = c.summaries("?q=does-not-match&hat=other-hat&limit=1").await;
    assert!(filtered.sessions.is_empty());
    assert_eq!(filtered.sidebar_pins.len(), 1);
    assert_eq!(filtered.sidebar_pins[0].session.session_id, "saved");
    assert!(
        c.page("saved", "").await.items.is_empty(),
        "pinning must not add transcript content"
    );
    for id in ["foreign-pin", "missing"] {
        assert_eq!(
            c.client()
                .patch(c.url(&format!("/api/sessions/{id}")))
                .json(&json!({"sidebar_pinned":true}))
                .send()
                .await
                .unwrap()
                .status(),
            404
        );
    }
    assert_eq!(
        c.client()
            .patch(c.url("/api/sessions/saved"))
            .json(&json!({"sidebar_pinned":"true"}))
            .send()
            .await
            .unwrap()
            .status(),
        422
    );
    let response = c
        .client()
        .patch(c.url("/api/sessions/saved"))
        .json(&json!({"sidebar_pinned":false}))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert!(!stream.message().await.summary().session.sidebar_pinned);
    assert!(c.summaries("").await.sidebar_pins.is_empty());
    c.state.store.set_sidebar_pin("saved", true).unwrap();
    c.state.store.close_now("saved").unwrap();
    assert_eq!(c.summaries("").await.sidebar_pins[0].session.lifecycle, "closed");
    assert!(matches!(
        c.state.store.delete_session("saved", None).unwrap(),
        Deletion::Done { .. }
    ));
    assert!(c.summaries("").await.sidebar_pins.is_empty());
    assert!(c.state.store.set_sidebar_pin("saved", true).unwrap().is_none());
}

/// A session `a` of the owner's with one event, stamped long ago, and
/// the list's epoch.
async fn old_session(collector: &Collector) -> (EventDto, String) {
    let owner = collector.owner();
    collector.session(&owner, "a");
    let old = collector.write(&owner, "a", "user_turn", &turn("t1"));
    collector
        .conn()
        .execute(
            "UPDATE events SET ts = '2026-01-01T00:00:00.000Z' WHERE event_id = ?1",
            [old.event_id],
        )
        .unwrap();
    (old, collector.summaries("").await.epoch)
}

/// ACP core §9: an anchor with nothing since is followed, however old.
#[tokio::test]
async fn the_list_stream_follows_an_old_anchor_with_nothing_since() {
    let collector = Collector::start().await;
    let (old, epoch) = old_session(&collector).await;
    let mut idle = collector.stream(LIST, Some(&format!("{epoch}:{}", old.event_id))).await;
    // Nothing to replay: the count alone, at the anchor.
    assert_eq!(idle.counted().await, (0, Some(format!("{epoch}:{}", old.event_id))));
    collector.event("a", "acp_update", &chunk("1"));
    assert_eq!(idle.message().await.summary().session.session_id, "a");
}

/// ACP core §9: an anchor older than the 24 h window, with events since,
/// resyncs.
#[tokio::test]
async fn the_list_stream_resyncs_past_its_window() {
    let collector = Collector::start().await;
    let (old, epoch) = old_session(&collector).await;
    collector.write(&collector.owner(), "a", "acp_update", &chunk("1"));
    collector
        .stream(LIST, Some(&format!("{epoch}:{}", old.event_id)))
        .await
        .resyncs()
        .await;
}

/// The review's A-4: an anchor of another epoch resyncs, even with
/// nothing since.
#[tokio::test]
async fn the_list_stream_resyncs_for_another_epoch() {
    let collector = Collector::start().await;
    old_session(&collector).await;
    let revision = collector.state.store.max_event_id().unwrap();
    collector
        .stream(LIST, Some(&format!("1.0000000000000000:{revision}")))
        .await
        .resyncs()
        .await;
}

/// A-1: a list stream with no anchor resyncs.
#[tokio::test]
async fn the_list_stream_resyncs_with_no_anchor() {
    let collector = Collector::start().await;
    old_session(&collector).await;
    collector.stream(LIST, None).await.resyncs().await;
}

/// A-1: an anchor that is not `<epoch>:<revision>` resyncs.
#[tokio::test]
async fn the_list_stream_resyncs_with_an_unreadable_anchor() {
    let collector = Collector::start().await;
    old_session(&collector).await;
    collector.stream(LIST, Some("nonsense")).await.resyncs().await;
}

/// A8: an anchor past the owner's greatest event id resyncs.
#[tokio::test]
async fn the_list_stream_resyncs_past_the_owners_revision() {
    let collector = Collector::start().await;
    let (_, epoch) = old_session(&collector).await;
    let revision = collector.state.store.max_event_id().unwrap();
    collector
        .stream(LIST, Some(&format!("{epoch}:{}", revision + 1)))
        .await
        .resyncs()
        .await;
}

/// A8: an anchor that is no event of the owner's (another owner's, or
/// one gone with its session) resyncs: its age cannot be told.
#[tokio::test]
async fn the_list_stream_resyncs_when_its_anchor_is_no_event_of_the_owners() {
    let collector = Collector::start().await;
    collector.other_owner("theirs");
    let theirs: i64 = collector
        .conn()
        .query_row("SELECT MAX(event_id) FROM events", [], |r| r.get(0))
        .unwrap();
    collector.session(&collector.owner(), "a");
    collector.write(&collector.owner(), "a", "user_turn", &turn("t1"));
    let epoch = collector.summaries("").await.epoch;
    collector
        .stream(LIST, Some(&format!("{epoch}:{theirs}")))
        .await
        .resyncs()
        .await;
}

/// A5, A8 (3b decision 7): both streams end with the operator's session
/// that opened them, and when the collector shuts down.
#[tokio::test]
async fn the_streams_end_with_their_operator_session_and_on_shutdown() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let list = collector.summaries("").await;
    let list_anchor = format!("{}:{}", list.epoch, list.revision);
    let open = |client: reqwest::Client| {
        let collector = &collector;
        let (anchor, list_anchor) = (anchor.clone(), list_anchor.clone());
        async move {
            [
                collector
                    .stream_as(&client, "/api/stream/view/sessions/s", Some(&anchor))
                    .await,
                collector
                    .stream_as(&client, "/api/stream/sessions", Some(&list_anchor))
                    .await,
            ]
        }
    };
    let kept = collector.client();
    let mut streams = open(kept.clone()).await;
    streams[1].counted().await;
    let signed_out = collector.client();
    let mut ended = open(signed_out.clone()).await;
    ended[1].counted().await;
    let resp = signed_out.post(collector.url("/api/auth/logout")).send().await.unwrap();
    assert_eq!(resp.status(), 204);
    for stream in &mut ended {
        assert!(
            stream.next().await.is_none(),
            "a signed-out session's stream stayed open"
        );
    }
    // The control: another session's streams still follow.
    collector.event("s", "acp_update", &tool("c1", "pending"));
    assert_eq!(streams[0].message().await.item().id, "t1:tool:c1");
    assert_eq!(streams[1].message().await.summary().session.session_id, "s");

    collector.state.shutdown.cancel();
    for stream in &mut streams {
        assert!(stream.next().await.is_none(), "a stream outlived the collector");
    }
}

/// Plan 9a: a deleted session is 404 on every view route and gone from
/// the summaries; an item stream open on it ends; the list stream says
/// `session_removed` with the tombstone's event id.
#[tokio::test]
async fn a_deleted_session_leaves_the_view() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    let anchor = opened(&collector, "s").await;
    collector.session(&owner, "kept");
    collector.write(&owner, "kept", "user_turn", &turn("k"));
    let mut items = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut items).await;
    let list = collector.summaries("").await;
    let mut sessions = collector
        .stream(
            &format!("/api/stream/sessions?after={}:{}", list.epoch, list.revision),
            None,
        )
        .await;
    sessions.counted().await;

    collector
        .conn()
        .execute("UPDATE sessions SET lifecycle = 'closed' WHERE id = 's'", [])
        .unwrap();
    let Deletion::Done { event: deleted, .. } = collector.state.store.delete_session("s", None).unwrap() else {
        panic!("not deleted");
    };
    let rung = Instant::now();
    collector.state.hub.publish(deleted.clone());
    // Its last message says so, with no id (the security review's B-3).
    let gone = items.message().await;
    assert_eq!(
        (gone.event.as_str(), gone.data.as_str(), gone.id.as_deref()),
        ("session_removed", r#"{"session_id":"s"}"#, None)
    );
    assert!(items.next().await.is_none(), "the item stream outlived its session");
    let removed = sessions.message().await;
    // Read at once, not after the list's hold (the plan review's 3b).
    assert!(rung.elapsed() < LIST_COALESCE, "sent after {:?}", rung.elapsed());
    assert_eq!(
        (removed.event.as_str(), removed.data.as_str()),
        ("session_removed", r#"{"session_id":"s"}"#)
    );
    assert_eq!(removed.id, Some(format!("{}:{}", list.epoch, deleted.event_id)));
    // The list stream goes on.
    collector.event("kept", "acp_update", &chunk("1"));
    assert_eq!(sessions.message().await.summary().session.session_id, "kept");

    // A tombstone is not found, and nothing of it is read to say so (the
    // security review's B-6).
    let before = collector.state.store.view_reads();
    for path in [
        "/api/view/sessions/s",
        "/api/stream/view/sessions/s",
        "/api/view/sessions/s/turns/t1",
    ] {
        let resp = collector.client().get(collector.url(path)).send().await.unwrap();
        assert_eq!(resp.status(), 404, "{path}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "not_found", "{path}");
    }
    assert_eq!(collector.state.store.view_reads(), before);
    let listed: Vec<String> = collector
        .summaries("")
        .await
        .sessions
        .into_iter()
        .map(|s| s.session.session_id)
        .collect();
    assert_eq!(listed, ["kept"]);
    // A search matching its id too (a search lists every lifecycle).
    assert!(collector.summaries("?q=s").await.sessions.is_empty());
}

/// 4a-i's whole-branch review: a question whose id the fold refuses (past
/// `ID_MAX_BYTES`) is never built from the store's record either.
#[tokio::test]
async fn a_question_the_fold_refuses_is_never_sent_from_the_store() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let long = "p".repeat(hennery_view::cap::ID_MAX_BYTES + 1);
    question(&collector, "s", &long, "t1");
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "?limit=100").await;
    assert!(
        page.items.iter().all(|i| !matches!(i.body, Body::Question(_))),
        "{:?}",
        page.items
    );
    let anchor = format!("{}:{}", page.epoch, page.revision);
    // Its verdict comes after the anchor, then something else.
    collector.write(
        &owner,
        "s",
        "pending_cancelled",
        &json!({"pending_id": long, "reason": "agent_withdrew"}),
    );
    let call = collector.write(&owner, "s", "acp_update", &tool("c1", "pending"));
    let mut stream = collector.stream("/api/stream/view/sessions/s", Some(&anchor)).await;
    let message = stream.message().await;
    assert_eq!(message.item().id, "t2:tool:c1");
    assert_eq!(message.id, Some(format!("{}:{}", page.epoch, call.event_id)));
}

/// Plan 4a-i's hand-off (its review's 13): a question asked live is sent
/// answerable: the pending set is read after the event that opened it.
#[tokio::test]
async fn a_question_asked_live_is_answerable() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut stream).await;
    let asked = question(&collector, "s", "p1", "t1");
    collector.state.hub.publish(asked.clone());
    let item = stream.message().await.item();
    assert_eq!((item.id.as_str(), item.version), ("question:p1", asked.event_id));
    let Body::Question(q) = &item.body else {
        panic!("{item:?}")
    };
    assert!(q.answerable && !q.answered);
}

/// The security review's B-2, with the transcript index: every question
/// of an earlier turn an event changes is read back from the index and
/// sent as it stands, however many change at once (more than
/// `GROUP_MAX_QUESTIONS` here), live and on a resume: never one left out,
/// and no resync for it.
#[tokio::test]
async fn many_questions_of_earlier_turns_all_arrive() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let asked: Vec<String> = (0..=hennery_view::cap::GROUP_MAX_QUESTIONS)
        .map(|n| format!("p{n}"))
        .collect();
    for pending_id in &asked {
        question(&collector, "s", pending_id, "t1");
    }
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "").await;
    let anchor = format!("{}:{}", page.epoch, page.revision);
    let mut live_stream = collector
        .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
        .await;
    live(&collector, &mut live_stream).await;
    let mut last = None;
    for pending_id in &asked {
        last = Some(collector.write(
            &owner,
            "s",
            "pending_cancelled",
            &json!({"pending_id": pending_id, "reason": "agent_withdrew"}),
        ));
        collector
            .conn()
            .execute(
                "UPDATE pending SET state = 'cancelled' WHERE pending_id = ?1",
                [pending_id],
            )
            .unwrap();
    }
    collector.state.hub.publish(last.unwrap());
    // The burst, up to the message with the id that ends it: every
    // question, cancelled, once; on the resume also the tool call made
    // after the anchor.
    async fn burst(stream: &mut Sse) -> std::collections::BTreeSet<String> {
        let mut seen = std::collections::BTreeSet::new();
        loop {
            let message = stream.message().await;
            let item = message.item();
            if let Body::Question(q) = &item.body {
                assert_eq!(item.turn_id.as_deref(), Some("t1"));
                assert_eq!(q.state, hennery_proto::rest::PendingState::Cancelled);
                assert!(seen.insert(item.id), "an item sent twice");
            } else {
                assert_eq!(item.id, "t2:tool:live", "{item:?}");
            }
            if message.id.is_some() {
                return seen;
            }
        }
    }
    let live_ids = burst(&mut live_stream).await;
    assert_eq!(live_ids.len(), hennery_view::cap::GROUP_MAX_QUESTIONS + 1);
    let mut resumed = collector.stream("/api/stream/view/sessions/s", Some(&anchor)).await;
    assert_eq!(burst(&mut resumed).await, live_ids);
}

/// A turn with more questions than `GROUP_MAX_QUESTIONS`, finished or
/// still open, goes on: the fold within a window elides nothing, so the
/// answer that came after them is in the stream and on the page by
/// entries (and so in `session_read`, which reads the same index).
#[tokio::test]
async fn a_turn_with_more_questions_than_the_cap_keeps_what_came_after_them() {
    for open in [false, true] {
        let collector = Collector::start().await;
        let anchor = opened(&collector, "s").await;
        let mut stream = collector
            .stream(&format!("/api/stream/view/sessions/s?after={anchor}"), None)
            .await;
        live(&collector, &mut stream).await;
        let owner = collector.owner();
        for n in 0..=hennery_view::cap::GROUP_MAX_QUESTIONS {
            let pending_id = format!("p{n}");
            question(&collector, "s", &pending_id, "t1");
            if !open {
                collector.write(
                    &owner,
                    "s",
                    "pending_resolved",
                    &json!({"pending_id": pending_id, "resolution": "delivered"}),
                );
                collector
                    .conn()
                    .execute(
                        "UPDATE pending SET state = 'delivered' WHERE pending_id = ?1",
                        [&pending_id],
                    )
                    .unwrap();
            }
        }
        let answer = collector.event("s", "acp_update", &chunk("The answer after them."));
        let is_answer =
            |item: &Item| matches!(&item.body, Body::Message(text) if text.text == "The answer after them.");
        let (mut seen, mut questions) = (false, 0);
        loop {
            let message = stream.message().await;
            let item = message.item();
            if is_answer(&item) {
                assert_eq!(item.version, answer.event_id);
                seen = true;
            } else if matches!(item.body, Body::Question(_)) {
                questions += 1;
            } else {
                panic!("open {open}: {item:?}");
            }
            if message.id.is_some() {
                break;
            }
        }
        assert!(seen, "open {open}: the stream left the answer out");
        assert_eq!(questions, hennery_view::cap::GROUP_MAX_QUESTIONS + 1, "open {open}");
        let page = collector.entry_page("s", "?entries=1000").await;
        assert!(
            page.items.iter().any(is_answer),
            "open {open}: the page left the answer out"
        );
        assert!(
            !page
                .items
                .iter()
                .any(|item| matches!(&item.body, Body::Marker(m) if m.marker == hennery_view::MarkerKind::Elided)),
            "open {open}: elided"
        );
        assert_eq!(
            page.items
                .iter()
                .filter(|item| matches!(item.body, Body::Question(_)))
                .count(),
            hennery_view::cap::GROUP_MAX_QUESTIONS + 1,
            "open {open}"
        );
    }
}

/// A7: the summaries refuse what `GET /api/sessions` refuses, with its
/// codes (the shared `ListFilter::parse`).
#[tokio::test]
async fn the_summaries_refuse_a_filter_they_cannot_honour() {
    let collector = Collector::start().await;
    let long = format!("?q={}", "q".repeat(201));
    for (query, code) in [
        ("?cursor=zz", "invalid_cursor"),
        ("?limit=x", "invalid"),
        ("?limit=-1", "invalid"),
        ("?lifecycle=active,bogus", "invalid"),
        ("?hat=", "invalid"),
        (long.as_str(), "invalid"),
        ("?q=a%00b", "invalid"),
    ] {
        let resp = collector
            .client()
            .get(collector.url(&format!("/api/view/sessions{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{query}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], code, "{query}");
    }
    // The control: one it can honour.
    collector.summaries("?limit=1&lifecycle=active&hat=h&q=x").await;
}

/// The kind of an item as served, and of its marker if it is one.
fn kind_of(item: &Item) -> String {
    let value = serde_json::to_value(item).unwrap();
    match value["marker"].as_str() {
        Some(marker) => format!("marker/{marker}"),
        None => value["kind"].as_str().unwrap().to_string(),
    }
}

/// Client view §3 (the fleet's outcome rule): every item kind and every
/// marker kind the fold makes is served, on a page and on a resume, each
/// from the event that makes it.
#[tokio::test]
async fn every_item_and_marker_kind_is_served() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    let w = |kind: &str, body: Value| {
        collector.write(&owner, "s", kind, &body);
    };
    w("user_turn", turn("t1"));
    let mut expected = vec!["user_turn"];
    let mut each = |kind: &str, body: Value, served: &'static str| {
        w(kind, body);
        expected.push(served);
    };
    each("acp_update", chunk("said"), "message");
    each(
        "acp_update",
        acp(json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "hm"}})),
        "thinking",
    );
    each("acp_update", tool("c1", "pending"), "tool_call");
    each(
        "acp_update",
        acp(json!({"sessionUpdate": "plan", "entries": [{"content": "z"}]})),
        "plan",
    );
    each("acp_update", acp(json!({"sessionUpdate": "mystery"})), "unrecognised");
    each("session_parked", json!({"reason": "idle"}), "marker/parked");
    each("operator_resumed", json!({}), "marker/resumed");
    each("operator_closed", json!({}), "marker/closed");
    each("host_restarted", json!({}), "marker/host_restarted");
    each(
        "presumed_parked",
        json!({"reason": "host_offline"}),
        "marker/host_offline",
    );
    each("reattached", json!({}), "marker/host_back");
    each(
        "turn_ended",
        json!({"turn_id": "t1", "outcome": "interrupted"}),
        "marker/turn_interrupted",
    );
    each(
        "turn_ended_synthesized",
        json!({"turn_id": "t1"}),
        "marker/turn_interrupted",
    );
    each(
        "turn_ended",
        json!({"turn_id": "t1", "outcome": "failed", "error": "boom"}),
        "marker/turn_failed",
    );
    each(
        "turn_ended",
        json!({"turn_id": "t1", "outcome": "cancelled"}),
        "marker/turn_cancelled",
    );
    each(
        "turn_not_delivered",
        json!({"turn_id": "t0"}),
        "marker/turn_not_delivered",
    );
    each("start_not_delivered", json!({}), "marker/start_not_delivered");
    each(
        "start_failed",
        json!({"code": "spawn_failed", "message": "no"}),
        "marker/start_failed",
    );
    each(
        "adapter_exited",
        json!({"code": 1, "stderr_tail": "x"}),
        "marker/adapter_exited",
    );
    each(
        "transcript_gap",
        json!({"from_seq": 1, "to_seq": 2}),
        "marker/transcript_gap",
    );
    each(
        "host_note",
        json!({"note": "config_failed", "text": "x"}),
        "marker/host_note",
    );
    each("conflict", json!({"seq": 3, "received": {}}), "marker/conflict");
    each(
        "hat_reassigned",
        json!({"from": "a", "to": "b"}),
        "marker/hat_reassigned",
    );
    question(&collector, "s", "p1", "t1");
    expected.push("question");
    // A turn past its item budget: one `elided` marker, then nothing.
    w("user_turn", turn("t2"));
    collector
        .conn()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i <= ?1)
             INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
             SELECT 's', NULL, 'operator_resumed', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
            params![hennery_view::cap::GROUP_MAX_ITEMS as i64, owner],
        )
        .unwrap();

    let page = collector.page("s", "").await;
    let first: Vec<String> = page
        .items
        .iter()
        .filter(|i| i.turn_id.as_deref() == Some("t1"))
        .map(kind_of)
        .collect();
    assert_eq!(first, expected);
    let second: Vec<String> = page
        .items
        .iter()
        .filter(|i| i.turn_id.as_deref() == Some("t2"))
        .map(kind_of)
        .collect();
    assert_eq!(second.last().map(String::as_str), Some("marker/elided"));
    let mut served: Vec<String> = page.items.iter().map(kind_of).collect();
    served.sort();
    served.dedup();
    // Seven item kinds besides `marker`, and its eighteen kinds.
    assert_eq!(served.len(), 7 + 18, "{served:?}");

    // A resume from the session's start serves the same, but for the
    // turn past the page's budget: a stream has no budget, and serves
    // that turn whole where the page elided it.
    let mut stream = collector.stream(ITEMS, Some(&format!("{}:0", page.epoch))).await;
    let mut resumed = Vec::new();
    loop {
        let message = stream.message().await;
        // The attachment transitions in the resumed history close this
        // burst with the catalogue as it stands after those changes.
        if message.event == "catalog_changed" {
            assert!(message.id.is_some());
            break;
        }
        assert!(message.id.is_none());
        resumed.push(message.item());
    }
    let ids = |items: &[Item]| -> Vec<(String, String)> {
        let mut ids: Vec<(String, String)> = items.iter().map(|i| (i.id.clone(), kind_of(i))).collect();
        ids.sort();
        ids
    };
    let (whole, elided): (Vec<Item>, Vec<Item>) = page
        .items
        .into_iter()
        .partition(|i| i.turn_id.as_deref() != Some("t2") || kind_of(i) != "marker/elided");
    assert_eq!(elided.len(), 1);
    let (past, served): (Vec<Item>, Vec<Item>) = resumed
        .into_iter()
        .partition(|i| i.turn_id.as_deref() == Some("t2") && !whole.iter().any(|w| w.id == i.id));
    assert_eq!(ids(&served), ids(&whole));
    assert_eq!(
        past.iter().map(kind_of).collect::<Vec<_>>(),
        vec!["marker/resumed"; 2],
        "the items the page elided"
    );
}

/// The plan review's 1a: a verdict on a question of the turn that just
/// ended, live, is sent from the store, in its own turn.
#[tokio::test]
async fn a_verdict_on_the_last_turns_question_is_sent_live() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    let asked = question(&collector, "s", "p1", "t1");
    collector.state.hub.publish(asked);
    assert_eq!(stream.message().await.item().id, "question:p1");
    collector.event("s", "user_turn", &turn("t2"));
    assert_eq!(stream.message().await.item().id, "t2:0");
    let cancelled = cancel(&collector, "p1");
    let item = stream.message().await.item();
    assert_eq!(
        (item.id.as_str(), item.turn_id.as_deref(), item.version),
        ("question:p1", Some("t1"), cancelled.event_id)
    );
}

/// The plan review's 1b: after a resume that read a new turn, a verdict
/// on a question of the turn before is sent from the store.
#[tokio::test]
async fn a_verdict_after_a_resume_into_a_new_turn_is_sent() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    question(&collector, "s", "p1", "t1");
    collector.write(&collector.owner(), "s", "user_turn", &turn("t2"));
    let mut stream = collector.stream(ITEMS, Some(&anchor)).await;
    loop {
        if stream.message().await.id.is_some() {
            break;
        }
    }
    let cancelled = cancel(&collector, "p1");
    let item = stream.message().await.item();
    assert_eq!(
        (item.id.as_str(), item.turn_id.as_deref(), item.version),
        ("question:p1", Some("t1"), cancelled.event_id)
    );
}

/// Cancel the owner's question `pending_id` of session `s`, as the
/// collector does: its record and its event, rung.
fn cancel(collector: &Collector, pending_id: &str) -> EventDto {
    collector
        .conn()
        .execute(
            "UPDATE pending SET state = 'cancelled' WHERE pending_id = ?1",
            [pending_id],
        )
        .unwrap();
    collector.event(
        "s",
        "pending_cancelled",
        &json!({"pending_id": pending_id, "reason": "agent_withdrew"}),
    )
}

/// The plan review's 2: a page of exactly `limit` turns says `older` when
/// the session has items before its first turn, and the page before holds
/// them.
#[tokio::test]
async fn a_page_of_every_turn_says_older_when_the_preamble_has_items() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "operator_resumed", &json!({}));
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "?limit=2").await;
    assert!(page.older);
    let before = collector.page("s", "?before_turn=t1").await;
    let ids: Vec<(&str, Option<&str>)> = before
        .items
        .iter()
        .map(|i| (i.id.as_str(), i.turn_id.as_deref()))
        .collect();
    assert_eq!(ids, [("start:0", None)]);
    assert!(!before.older);
}

/// The plan review's 5: a question asked before the first turn is shown,
/// from the store, with no turn.
#[tokio::test]
async fn a_verdict_on_a_question_before_the_first_turn_has_no_turn() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    question(&collector, "s", "p1", "");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let page = collector.page("s", "").await;
    let mut stream = collector
        .stream(&format!("{ITEMS}?after={}:{}", page.epoch, page.revision), None)
        .await;
    live(&collector, &mut stream).await;
    cancel(&collector, "p1");
    let item = stream.message().await.item();
    assert_eq!((item.id.as_str(), item.turn_id), ("question:p1", None));
}

/// The plan review's 5: a question id the fold refuses never counts
/// toward `GROUP_MAX_QUESTIONS`: exactly that many shown ones, and one
/// refused, are sent with no resync.
#[tokio::test]
async fn a_refused_question_id_counts_toward_no_cap() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let mut asked: Vec<String> = (0..hennery_view::cap::GROUP_MAX_QUESTIONS)
        .map(|n| format!("p{n}"))
        .collect();
    asked.push("p".repeat(hennery_view::cap::ID_MAX_BYTES + 1));
    for pending_id in &asked {
        question(&collector, "s", pending_id, "t1");
    }
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "").await;
    let mut stream = collector
        .stream(&format!("{ITEMS}?after={}:{}", page.epoch, page.revision), None)
        .await;
    live(&collector, &mut stream).await;
    let mut last = None;
    for pending_id in &asked {
        collector
            .conn()
            .execute(
                "UPDATE pending SET state = 'cancelled' WHERE pending_id = ?1",
                [pending_id],
            )
            .unwrap();
        last = Some(collector.write(
            &owner,
            "s",
            "pending_cancelled",
            &json!({"pending_id": pending_id, "reason": "agent_withdrew"}),
        ));
    }
    collector.state.hub.publish(last.unwrap());
    let mut sent = 0;
    loop {
        let message = stream.message().await;
        assert_eq!(message.event, "item", "{message:?}");
        sent += 1;
        if message.id.is_some() {
            break;
        }
    }
    assert_eq!(sent, hennery_view::cap::GROUP_MAX_QUESTIONS);
}

/// The plan review's 5: a question of an earlier turn touched by many
/// events before a send counts once toward the cap, and is sent once.
#[tokio::test]
async fn a_question_touched_many_times_counts_once() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    question(&collector, "s", "p1", "t1");
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    let page = collector.page("s", "").await;
    let mut stream = collector
        .stream(&format!("{ITEMS}?after={}:{}", page.epoch, page.revision), None)
        .await;
    live(&collector, &mut stream).await;
    let mut last = None;
    for _ in 0..=hennery_view::cap::GROUP_MAX_QUESTIONS {
        last = Some(collector.write(
            &owner,
            "s",
            "answer_result",
            &json!({"pending_id": "p1", "delivered": false}),
        ));
    }
    collector.state.hub.publish(last.unwrap());
    let message = stream.message().await;
    assert_eq!(message.item().id, "question:p1");
    assert!(message.id.is_some(), "one message, the burst's last");
}

/// The plan review's 3: a burst of events is held `LIST_COALESCE` and
/// sent as one upsert per session, with the latest summary, and no event
/// after it is needed for it to go (3a).
#[tokio::test]
async fn the_list_stream_holds_a_burst_into_one_upsert() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "a");
    collector.write(&owner, "a", "user_turn", &turn("t1"));
    let page = collector.summaries("").await;
    let mut stream = collector
        .stream(&format!("{LIST}?after={}:{}", page.epoch, page.revision), None)
        .await;
    stream.counted().await;
    let start = Instant::now();
    let mut last = None;
    for n in 0..5 {
        last = Some(collector.event("a", "acp_update", &chunk(&n.to_string())));
    }
    let last = last.unwrap();
    let message = stream.message().await;
    assert!(start.elapsed() >= LIST_COALESCE, "sent after {:?}", start.elapsed());
    assert_eq!(message.summary().session.last_event_at, last.ts);
    assert_eq!(message.id, Some(format!("{}:{}", page.epoch, last.event_id)));
    // Nothing more for `a`: the next message is another session's.
    collector.session(&owner, "b");
    collector.event("b", "user_turn", &turn("t1"));
    assert_eq!(stream.message().await.summary().session.session_id, "b");
}

/// The plan review's 3b over HTTP: a removal arrives and no upsert for
/// the session follows it. The exact no-hold requirement is checked with
/// paused time in view::tests::a_list_removal_bypasses_the_hold_and_leaves_no_upsert;
/// wall time here also includes database work, scheduling and HTTP.
#[tokio::test]
async fn the_list_stream_sends_a_removal_at_once_and_nothing_after_it() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "a");
    collector.write(&owner, "a", "user_turn", &turn("t1"));
    let page = collector.summaries("").await;
    let mut stream = collector
        .stream(&format!("{LIST}?after={}:{}", page.epoch, page.revision), None)
        .await;
    stream.counted().await;
    // An upsert sent, then one held, then the delete.
    collector.event("a", "acp_update", &chunk("0"));
    assert_eq!(stream.message().await.summary().session.session_id, "a");
    collector.event("a", "acp_update", &chunk("1"));
    collector
        .conn()
        .execute("UPDATE sessions SET lifecycle = 'closed' WHERE id = 'a'", [])
        .unwrap();
    let Deletion::Done { event: deleted, .. } = collector.state.store.delete_session("a", None).unwrap() else {
        panic!("not deleted");
    };
    collector.state.hub.publish(deleted);
    let removed = stream.message().await;
    assert_eq!(
        (removed.event.as_str(), removed.data.as_str()),
        ("session_removed", r#"{"session_id":"a"}"#)
    );
    // The next message is another session's: no stale upsert for `a`.
    collector.session(&owner, "b");
    collector.event("b", "user_turn", &turn("t1"));
    let next = stream.message().await;
    assert_eq!(next.summary().session.session_id, "b");
}

/// An `available_commands_update` of session `s`'s naming `command`, with
/// the catalogue as ingest stores it; nothing is told.
fn commands(collector: &Collector, command: &str) -> EventDto {
    let list = json!([{"name": command, "description": "x"}]);
    let event = collector.write(
        &collector.owner(),
        "s",
        "acp_update",
        &json!({"kind": "acp_update", "indexed": {"commands": list},
                "payload": {"sessionId": "a", "update": {"sessionUpdate": "available_commands_update",
                                                       "availableCommands": list}}}),
    );
    collector
        .conn()
        .execute(
            "INSERT INTO session_catalog(session_id, config_options, updated_at, owner_id, commands)
             VALUES ('s', '[]', '2026-10-01T00:00:00.000Z', ?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET commands = excluded.commands",
            params![collector.owner(), list.to_string()],
        )
        .unwrap();
    event
}

/// Frontend §4.1 (4c's request): an event that changes the catalogue is
/// followed on the item stream by `catalog_changed`, the whole catalogue
/// as it stands, the burst's last message.
#[tokio::test]
async fn a_catalogue_change_is_sent_live_as_catalog_changed() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    // An item and the change, rung once: one burst, the catalogue last.
    collector.write(&collector.owner(), "s", "acp_update", &tool("c1", "pending"));
    let changed = commands(&collector, "review");
    collector.state.hub.publish(changed.clone());
    let item = stream.message().await;
    assert_eq!((item.item().id.as_str(), item.id), ("t1:tool:c1", None));
    let message = stream.message().await;
    assert_eq!(message.event, "catalog_changed");
    let catalog: Value = serde_json::from_str(&message.data).unwrap();
    assert_eq!(catalog["session_id"], "s");
    assert_eq!(catalog["commands"][0]["name"], "review");
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), changed.event_id)));
}

/// A browser that opened its detail while the host was presumed parked
/// receives the original live attachment's restored steering catalogue.
#[tokio::test]
async fn reattached_steering_support_reaches_parked_catalogue_readers() {
    use hennery_proto::frames::{AttachedSession, SessionBody};
    let c = Collector::start().await;
    let store = &c.state.store;
    store
        .create_session("s", "host-1", "fake", "/tmp", "hat", None)
        .unwrap();
    let started = serde_json::from_value(json!({"kind":"session_started","agent_session_id":"native","request_id":"start","indexed":{"steering_supported":true}})).unwrap();
    store.ingest("s", 1, &started).unwrap();
    assert!(
        store
            .open_turn("s", "t1", &[json!({"type":"text","text":"work"})])
            .unwrap()
    );
    store
        .ingest(
            "s",
            2,
            &SessionBody::TurnStarted {
                request_id: "t1".into(),
                turn_id: "t1".into(),
            },
        )
        .unwrap();
    assert!(store.catalog("s").unwrap().unwrap().steering_supported);
    store.presume_parked("host-1").unwrap();
    let cat: Value = c
        .client()
        .get(c.url("/api/sessions/s/catalog"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_ne!(cat["steering_supported"], true);
    let page = c.page("s", "").await;
    let anchor = format!("{}:{}", page.epoch, page.revision);
    let mut stream = c.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&c, &mut stream).await;
    let reattached = store
        .reconcile_host(
            "host-1",
            &[AttachedSession {
                session_id: "s".into(),
                last_seq: 2,
                open_turn_id: Some("t1".into()),
                ending: None,
            }],
        )
        .unwrap();
    for event in reattached.events {
        c.state.hub.publish(event);
    }
    let marker = stream.message().await;
    assert_eq!(marker.event, "item");
    assert!(marker.id.is_none(), "restored catalogue must close the burst");
    let changed = stream.message().await;
    assert_eq!(changed.event, "catalog_changed");
    assert_eq!(
        serde_json::from_str::<Value>(&changed.data).unwrap()["steering_supported"],
        true
    );
}

/// A source-only attach acknowledgement must also reach the bounded detail
/// reader through the existing catalogue invalidation stream.
#[tokio::test]
async fn a_source_policy_ack_invalidates_details_even_without_config_or_lifecycle_delta() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    let changed = collector.write(
        &collector.owner(),
        "s",
        "session_started",
        &json!({
            "kind": "session_started", "request_id": "attach", "agent_session_id": "saved",
            "indexed": { "mcp_source_policy": {
                "policy": "managed_plus_native", "revision": 2, "request_id": "attach"
            } }
        }),
    );
    collector.state.hub.publish(changed.clone());
    let message = stream.message().await;
    assert_eq!(message.event, "catalog_changed");
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), changed.event_id)));
    assert_eq!(serde_json::from_str::<Value>(&message.data).unwrap()["session_id"], "s");
}

/// A resume whose events changed the catalogue sends one complete snapshot.
#[tokio::test]
async fn a_resume_over_catalogue_changes_sends_one_catalog_changed() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    commands(&collector, "first");
    collector.write(&collector.owner(), "s", "acp_update", &tool("c1", "pending"));
    let last = commands(&collector, "second");
    let mut stream = collector.stream(ITEMS, Some(&anchor)).await;
    let mut got = Vec::new();
    loop {
        let message = stream.message().await;
        let end = message.id.is_some();
        got.push(message);
        if end {
            break;
        }
    }
    let events: Vec<&str> = got.iter().map(|m| m.event.as_str()).collect();
    assert_eq!(events, ["item", "catalog_changed"]);
    let catalog: Value = serde_json::from_str(&got[1].data).unwrap();
    assert_eq!(catalog["commands"][0]["name"], "second");
    assert_eq!(got[1].id, Some(format!("{}:{}", epoch_of(&anchor), last.event_id)));
}

/// No event changed the catalogue: no `catalog_changed`, live or on a
/// resume.
#[tokio::test]
async fn no_catalogue_change_sends_no_catalog_changed() {
    let collector = Collector::start().await;
    opened(&collector, "s").await;
    commands(&collector, "before");
    let page = collector.page("s", "").await;
    let anchor = format!("{}:{}", page.epoch, page.revision);
    collector.write(&collector.owner(), "s", "acp_update", &tool("c1", "pending"));
    // A resume from after the catalogue's change sends only the item.
    let mut resumed = collector.stream(ITEMS, Some(&anchor)).await;
    let message = resumed.message().await;
    assert_eq!((message.event.as_str(), message.id.is_some()), ("item", true));
    // Live: each item alone, nothing after it.
    let page = collector.page("s", "").await;
    let mut stream = collector
        .stream(&format!("{ITEMS}?after={}:{}", page.epoch, page.revision), None)
        .await;
    for call in ["c2", "c3"] {
        collector.event("s", "acp_update", &tool(call, "pending"));
        let message = stream.message().await;
        assert_eq!((message.event.as_str(), message.id.is_some()), ("item", true));
    }
}

/// 4b's router fallback answers unknown `/api/*` paths: the view's routes
/// are routes, so an unknown session is the view's own 404, never the
/// fallback's.
#[tokio::test]
async fn the_view_routes_answer_their_own_404_not_the_fallbacks() {
    let collector = Collector::start().await;
    let c = collector.client();
    for path in [
        "/api/view/sessions/nope",
        "/api/stream/view/sessions/nope",
        "/api/view/sessions/nope/turns/t1",
    ] {
        let resp = c.get(collector.url(path)).send().await.unwrap();
        assert_eq!(resp.status(), 404, "{path}");
        let body: Value = resp.json().await.unwrap();
        assert_eq!(
            (body["code"].as_str(), body["message"].as_str()),
            (Some("not_found"), Some("no such session")),
            "{path}"
        );
    }
    // The control: a path no route claims is the fallback's.
    let resp = c
        .get(collector.url("/api/view/nothing/here/at/all"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 404);
    assert_eq!(resp.json::<Value>().await.unwrap()["message"], "no such route");
}

/// 4c's request: every id the item stream sends resumes it, the id of a
/// burst that `catalog_changed` ends included (live, or a resume's): a
/// reconnect with it is not resynced, and follows.
#[tokio::test]
async fn a_catalog_changed_id_resumes_the_item_stream() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    let mut stream = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut stream).await;
    // Live, the change rung alone: `catalog_changed` is the whole burst.
    let changed = commands(&collector, "review");
    collector.state.hub.publish(changed.clone());
    let message = stream.message().await;
    assert_eq!(message.event, "catalog_changed");
    let id = format!("{}:{}", epoch_of(&anchor), changed.event_id);
    assert_eq!(message.id.as_deref(), Some(id.as_str()));
    // A resume from just before it: the same burst, the same id.
    let before = format!("{}:{}", epoch_of(&anchor), changed.event_id - 1);
    let mut resumed = collector.stream(ITEMS, Some(&before)).await;
    let message = resumed.message().await;
    assert_eq!(
        (message.event.as_str(), message.id.as_deref()),
        ("catalog_changed", Some(id.as_str()))
    );
    // Reconnected with it: nothing to replay, then the next item.
    let mut again = collector.stream(ITEMS, Some(&id)).await;
    let event = collector.event("s", "acp_update", &tool("next", "pending"));
    let message = again.message().await;
    assert_eq!(message.item().version, event.event_id);
    assert_eq!(message.id, Some(format!("{}:{}", epoch_of(&anchor), event.event_id)));
}

/// A session `id` of the owner's, in `hat`, with a turn.
fn in_hat(collector: &Collector, id: &str, hat: &str) {
    collector.session(&collector.owner(), id);
    collector
        .conn()
        .execute("UPDATE sessions SET hat_id = ?1 WHERE id = ?2", params![hat, id])
        .unwrap();
    collector.write(&collector.owner(), id, "user_turn", &turn(id));
}

/// Session `id`'s agent waits on the operator in a turn; nothing is told.
fn block(collector: &Collector, id: &str) {
    collector
        .conn()
        .execute("UPDATE sessions SET activity = 'blocked' WHERE id = ?1", [id])
        .unwrap();
}

/// 4c's request: `waiting` counts the owner's sessions that wait for the
/// operator, blocked or with an open question, each once, in every
/// lifecycle but deleted, within the hat when one is named, whatever the
/// cursor, the search and the lifecycles the page lists.
#[tokio::test]
async fn the_summaries_count_the_sessions_waiting_whatever_the_page() {
    let collector = Collector::start().await;
    for (id, hat) in [
        ("blocked", "h"),
        ("asks", "h"),
        ("twice", "g"),
        ("parked", "g"),
        ("quiet", "h"),
        ("withdrawn", "h"),
        ("gone", "h"),
    ] {
        in_hat(&collector, id, hat);
    }
    // Blocked, with no question of its own open.
    block(&collector, "blocked");
    // Open questions, none setting `blocked` (asked outside a turn).
    question(&collector, "asks", "p1", "asks");
    question(&collector, "twice", "p2", "twice");
    question(&collector, "twice", "p3", "twice");
    question(&collector, "parked", "p4", "parked");
    question(&collector, "withdrawn", "p5", "withdrawn");
    block(&collector, "gone");
    collector.other_owner("theirs");
    block(&collector, "theirs");
    let conn = collector.conn();
    conn.execute_batch(
        "UPDATE sessions SET lifecycle = 'parked' WHERE id = 'parked';
         UPDATE pending SET state = 'cancelled' WHERE pending_id = 'p5';
         UPDATE sessions SET lifecycle = 'deleted' WHERE id = 'gone';",
    )
    .unwrap();

    let all = collector.summaries("").await;
    assert_eq!(all.waiting, 4);
    // The same as the list says of each session.
    let listed = all
        .sessions
        .iter()
        .filter(|s| s.session.activity.as_deref() == Some("blocked") || s.question_waits)
        .count();
    assert_eq!(listed, 4);
    let cursor = collector.summaries("?limit=1").await.next_cursor.unwrap();
    for query in [
        "?limit=1".to_string(),
        format!("?limit=1&cursor={cursor}"),
        "?q=quiet".into(),
        "?lifecycle=closed".into(),
        "?lifecycle=active".into(),
    ] {
        assert_eq!(collector.summaries(&query).await.waiting, 4, "{query}");
    }
    for (query, waiting) in [
        ("?hat=h", 2),
        ("?hat=g", 2),
        ("?hat=none", 0),
        ("?hat=h&lifecycle=parked&q=quiet&limit=1", 2),
    ] {
        assert_eq!(collector.summaries(query).await.waiting, waiting, "{query}");
    }
}

/// 4c's request: the list stream sends the count within its `?hat=` after
/// its resume, then whenever it changes, as its burst's last message. A
/// change outside the hat leaves that count alone, but it changes every
/// hat's waiting count (`hats_waiting`, redesign 2026-12 §11.6), so it
/// sends its upsert and then the counts, which end the burst with the
/// resume id. A client keeps the id of whichever message carries it.
#[tokio::test]
async fn the_list_stream_counts_the_sessions_waiting_within_its_hat() {
    let collector = Collector::start().await;
    in_hat(&collector, "a", "h");
    in_hat(&collector, "b", "g");
    in_hat(&collector, "c", "h");
    let page = collector.summaries("?hat=h").await;
    let at = |event: &EventDto| Some(format!("{}:{}", page.epoch, event.event_id));
    let mut stream = collector
        .stream(&format!("{LIST}?hat=h&after={}:{}", page.epoch, page.revision), None)
        .await;
    assert_eq!(
        stream.counted().await,
        (0, Some(format!("{}:{}", page.epoch, page.revision)))
    );
    // Outside the hat: the upsert, then the counts (this hat's unchanged,
    // the other hat's waiting count now 1), which end the burst.
    block(&collector, "b");
    let event = collector.event("b", "acp_update", &chunk("1"));
    let message = stream.message().await;
    assert_eq!(
        (message.summary().session.session_id.as_str(), message.id.as_deref()),
        ("b", None)
    );
    let counts = stream.message().await;
    assert_eq!((counts.event.as_str(), counts.id), ("waiting_changed", at(&event)));
    let counts: Value = serde_json::from_str(&counts.data).unwrap();
    assert_eq!(counts["count"], 0);
    assert_eq!(counts["hats_waiting"], json!([{"hat_id": "g", "waiting": 1}]));
    // Outside-hat tombstones are broadcast too, without changing this hat's
    // waiting count. Clients can prune Recent even when the row is filtered.
    // The other hat's count goes back to 0: the counts follow, with the id.
    collector
        .conn()
        .execute("UPDATE sessions SET lifecycle='closed' WHERE id='b'", [])
        .unwrap();
    let Deletion::Done { event: deleted, .. } = collector.state.store.delete_session("b", None).unwrap() else {
        panic!("not deleted");
    };
    collector.state.hub.publish(deleted.clone());
    let removed = stream.message().await;
    assert_eq!(
        (removed.event.as_str(), removed.data.as_str(), removed.id.as_deref()),
        ("session_removed", r#"{"session_id":"b"}"#, None)
    );
    assert_eq!(stream.counted().await, (0, at(&deleted)));
    // Within it: the upsert, then the count.
    block(&collector, "a");
    let event = collector.event("a", "acp_update", &chunk("1"));
    let message = stream.message().await;
    assert_eq!(
        (message.summary().session.session_id.as_str(), message.id.as_deref()),
        ("a", None)
    );
    assert_eq!(stream.counted().await, (1, at(&event)));
    // An open question counts too.
    question(&collector, "c", "p1", "c");
    let event = collector.event("c", "acp_update", &chunk("1"));
    let summary = stream.message().await.summary();
    assert_eq!(
        (summary.session.session_id.as_str(), summary.question_waits),
        ("c", true)
    );
    assert_eq!(stream.counted().await, (2, at(&event)));
    // Moved out of the hat, it is no longer counted.
    collector
        .conn()
        .execute("UPDATE sessions SET hat_id = 'g' WHERE id = 'a'", [])
        .unwrap();
    let event = collector.event("a", "acp_update", &chunk("2"));
    assert_eq!(stream.message().await.summary().session.hat_id, "g");
    assert_eq!(stream.counted().await, (1, at(&event)));
    // Deleted while it waits: the removal and the count, at once.
    collector
        .conn()
        .execute("UPDATE sessions SET lifecycle = 'closed' WHERE id = 'c'", [])
        .unwrap();
    let Deletion::Done { event: deleted, .. } = collector.state.store.delete_session("c", None).unwrap() else {
        panic!("not deleted");
    };
    let rung = Instant::now();
    collector.state.hub.publish(deleted.clone());
    let removed = stream.message().await;
    assert_eq!(
        (removed.event.as_str(), removed.data.as_str(), removed.id.as_deref()),
        ("session_removed", r#"{"session_id":"c"}"#, None)
    );
    assert_eq!(stream.counted().await, (0, at(&deleted)));
    assert!(rung.elapsed() < LIST_COALESCE, "sent after {:?}", rung.elapsed());
}

/// The list's rule (6b): an empty `hat=` names no hat, and is refused,
/// on the list stream as on the page.
#[tokio::test]
async fn the_list_stream_refuses_an_empty_hat() {
    let collector = Collector::start().await;
    let page = collector.summaries("").await;
    let after = format!("{}:{}", page.epoch, page.revision);
    let resp = collector
        .client()
        .get(collector.url(&format!("{LIST}?hat=&after={after}")))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);
    assert_eq!(resp.json::<Value>().await.unwrap()["code"], "invalid");
    // The control: a hat named.
    let mut stream = collector.stream(&format!("{LIST}?hat=h&after={after}"), None).await;
    assert_eq!(stream.counted().await, (0, Some(after)));
}

/// 4c's request: every id the list stream sends resumes it, the id a
/// `waiting_changed` carries included (a resume's, or a change's): a
/// reconnect with it is not resynced; its resume ends with the count.
#[tokio::test]
async fn a_waiting_changed_id_resumes_the_list_stream() {
    let collector = Collector::start().await;
    in_hat(&collector, "a", "h");
    let page = collector.summaries("").await;
    let mut stream = collector
        .stream(&format!("{LIST}?after={}:{}", page.epoch, page.revision), None)
        .await;
    let (_, resumed) = stream.counted().await;
    block(&collector, "a");
    collector.event("a", "acp_update", &chunk("1"));
    stream.message().await.summary();
    let (count, changed) = stream.counted().await;
    assert_eq!(count, 1);
    let (resumed, changed) = (resumed.unwrap(), changed.unwrap());
    // From the resume's id: what changed since, then the count.
    let mut again = collector.stream(LIST, Some(&resumed)).await;
    assert_eq!(again.message().await.summary().session.session_id, "a");
    assert_eq!(again.counted().await, (1, Some(changed.clone())));
    // From the change's: nothing to replay, the count, then what comes.
    let mut again = collector.stream(LIST, Some(&changed)).await;
    assert_eq!(again.counted().await, (1, Some(changed)));
    let event = collector.event("a", "acp_update", &chunk("2"));
    let message = again.message().await;
    assert_eq!(message.summary().session.session_id, "a");
    assert_eq!(message.id, Some(format!("{}:{}", page.epoch, event.event_id)));
}

/// The re-confirmation's ask: the count follows the store's own writes,
/// with nothing rung but what ingest stores: a question asked in a turn
/// blocks the session (1), and its verdict lets it run again (0).
#[tokio::test]
async fn the_count_follows_a_question_asked_and_resolved_in_a_turn() {
    use hennery_proto::frames::{Indexed, PendingExtract, PendingKind, PendingResolution, SessionBody};
    let collector = Collector::start().await;
    let store = &collector.state.store;
    let ring = |events: Vec<EventDto>| {
        for event in events {
            collector.state.hub.publish(event);
        }
    };
    assert!(store.create_session("s", "host-1", "fake", "/tmp", "h", None).unwrap());
    ring(store.ingest("s", 1, &SessionBody::session_started("r0", "a1")).unwrap());
    assert!(
        store
            .open_turn("s", "t1", &[json!({"type": "text", "text": "go"})])
            .unwrap()
    );
    let started = SessionBody::TurnStarted {
        request_id: "r1".into(),
        turn_id: "t1".into(),
    };
    ring(store.ingest("s", 2, &started).unwrap());
    let page = collector.summaries("").await;
    let mut stream = collector
        .stream(&format!("{LIST}?after={}:{}", page.epoch, page.revision), None)
        .await;
    assert_eq!(stream.counted().await.0, 0);

    let asked = SessionBody::PendingOpened {
        pending_id: "p1".into(),
        indexed: Indexed {
            turn_id: Some("t1".into()),
            pending: Some(Box::new(PendingExtract {
                id: "p1".into(),
                kind: PendingKind::Permission,
                option_ids: Some(vec!["allow".into()]),
                title: None,
            })),
            ..Indexed::default()
        },
        payload: json!({"toolCall": {"toolCallId": "call-1"}}),
    };
    ring(store.ingest("s", 3, &asked).unwrap());
    let summary = stream.message().await.summary();
    assert_eq!(summary.session.activity.as_deref(), Some("blocked"));
    assert_eq!(stream.counted().await.0, 1);

    let resolved = SessionBody::PendingResolved {
        pending_id: "p1".into(),
        resolution: PendingResolution::Cancelled,
        reason: None,
    };
    ring(store.ingest("s", 4, &resolved).unwrap());
    let summary = stream.message().await.summary();
    assert_eq!(
        (summary.session.activity.as_deref(), summary.question_waits),
        (Some("running"), false)
    );
    assert_eq!(stream.counted().await.0, 0);
}

/// Polish, a 4-byte emoji, box-drawing and CJK: what early testers write
/// and what agents print.
const SCRIPTS: &str = "Zażółć gęślą jaźń 🦀 ┌─┐│└┘ 漢字テスト";

/// An agent's reply in chunks, split inside characters as shown: between a
/// flag's two regional indicators, before a skin tone, before a combining
/// accent. An event cannot split a code point (its body is JSON text, and
/// a lone surrogate is refused), so these are the closest splits an
/// adapter can send; byte splits are the reader's and `cap`'s to test.
const SAID: [&str; 5] = [
    "Zażółć gęślą jaźń 🇵",
    "🇱 👍",
    "🏽 ┌─┐│└┘ cafe",
    "\u{301} 漢字",
    "テスト",
];

/// The user turn `t2`, the reply and the tool call `c1` hold their text
/// exactly as written: `str` equality is byte equality.
fn scripts_intact(items: &[Item], leg: &str) {
    let find = |id: &str| {
        items
            .iter()
            .find(|i| i.id == id)
            .unwrap_or_else(|| panic!("{leg}: no {id} in {items:?}"))
    };
    let Body::UserTurn { content, truncated, .. } = &find("t2:0").body else {
        panic!("{leg}: a user turn");
    };
    assert!(!truncated, "{leg}");
    assert!(
        matches!(&content[..], [StoredBlock::Text { text }] if text == SCRIPTS),
        "{leg}: {content:?}"
    );
    let Body::Message(said) = &find("t2:1").body else {
        panic!("{leg}: a message");
    };
    assert_eq!(said.text, SAID.concat(), "{leg}");
    let Body::ToolCall(call) = &find("t2:tool:c1").body else {
        panic!("{leg}: a tool call");
    };
    assert_eq!(call.title.as_deref(), Some(SCRIPTS), "{leg}");
    assert_eq!(call.output.as_deref(), Some(SCRIPTS), "{leg}");
    assert!(
        matches!(&call.content[..], [hennery_view::ToolContent::Text { text }] if text == SCRIPTS),
        "{leg}: {:?}",
        call.content
    );
    assert!(!call.truncated, "{leg}");
}

/// A summary shows the session's title, branch and cwd as stored.
fn summary_intact(summary: &SessionSummary, leg: &str) {
    let session = &summary.session;
    assert_eq!(session.title.as_deref(), Some(SCRIPTS), "{leg}");
    assert_eq!(session.git_branch.as_deref(), Some(BRANCH), "{leg}");
    assert_eq!(session.cwd, CWD, "{leg}");
}

const BRANCH: &str = "feature/zażółć-🦀-漢字";
const CWD: &str = "/tmp/jaźń/┌─┐/漢字テスト";

/// Early testers write Polish, and agents print emoji, box-drawing and
/// CJK: a prompt, a reply in chunks, a tool's output and the session's
/// summary arrive byte for byte on the page, on the item stream (live and
/// on a resume) and on the list.
#[tokio::test]
async fn text_in_any_script_crosses_the_view_api_intact() {
    let collector = Collector::start().await;
    let anchor = opened(&collector, "s").await;
    collector
        .conn()
        .execute(
            "UPDATE sessions SET title = ?1, git_branch = ?2, cwd = ?3 WHERE id = 's'",
            params![SCRIPTS, BRANCH, CWD],
        )
        .unwrap();
    let mut items = collector.stream(&format!("{ITEMS}?after={anchor}"), None).await;
    live(&collector, &mut items).await;
    let list = collector.summaries("").await;
    let [listed] = &list.sessions[..] else {
        panic!("{:?}", list.sessions);
    };
    summary_intact(listed, "list page");
    let mut sessions = collector
        .stream(&format!("{LIST}?after={}:{}", list.epoch, list.revision), None)
        .await;
    sessions.counted().await;

    collector.event(
        "s",
        "user_turn",
        &json!({"turn_id": "t2", "content": [{"type": "text", "text": SCRIPTS}]}),
    );
    let chunks: Vec<Value> = SAID.iter().map(|text| chunk(text)).collect();
    collector.events_at_once("s", &chunks);
    let call = collector.event(
        "s",
        "acp_update",
        &acp(
            json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": SCRIPTS,
                    "status": "completed", "rawOutput": SCRIPTS,
                    "content": [{"type": "content", "content": {"type": "text", "text": SCRIPTS}}]}),
        ),
    );
    let last = format!("{}:{}", epoch_of(&anchor), call.event_id);
    let mut sent = Vec::new();
    while sent.len() < 3 {
        sent.push(items.message().await.item());
    }
    scripts_intact(&sent, "live");

    scripts_intact(&collector.page("s", "").await.items, "page");

    let mut resumed = collector.stream(ITEMS, Some(&anchor)).await;
    let mut again = Vec::new();
    loop {
        let message = resumed.message().await;
        let end = message.id.is_some();
        again.push(message.item());
        if end {
            assert_eq!(message.id.as_deref(), Some(last.as_str()));
            break;
        }
    }
    scripts_intact(&again, "resume");

    // The list: each upsert of the burst shows the summary as stored.
    let until = format!("{}:{}", list.epoch, call.event_id);
    let mut upserts = 0;
    loop {
        let message = sessions.message().await;
        if message.event == "session_upsert" {
            summary_intact(&message.summary(), "list stream");
            upserts += 1;
        }
        if message.id.as_deref() == Some(until.as_str()) {
            break;
        }
    }
    assert!(upserts > 0);
    let [listed] = &collector.summaries("").await.sessions[..] else {
        panic!("one session");
    };
    summary_intact(listed, "list page after");
}

/// The reader holds a chunk that ends inside a character until the rest
/// comes: a 4-byte emoji split after each of its bytes, a 3-byte and a
/// 2-byte character likewise, and a message fed a byte at a time.
#[test]
fn the_sse_reader_decodes_a_character_split_across_chunks() {
    let wire = "event: item\ndata: {\"t\":\"a🦀b漢cż\"}\nid: e:1\n\n";
    let whole = |message: Option<Message>| {
        let message = message.expect("a message");
        assert_eq!(
            (message.event.as_str(), message.data.as_str(), message.id.as_deref()),
            ("item", "{\"t\":\"a🦀b漢cż\"}", Some("e:1"))
        );
    };
    let starts = |c: &str| wire.find(c).unwrap();
    let mut splits = Vec::new();
    for (c, len) in [("🦀", 4), ("漢", 3), ("ż", 2)] {
        for inside in 1..len {
            splits.push(starts(c) + inside);
        }
    }
    assert_eq!(splits.len(), 3 + 2 + 1);
    for at in splits {
        assert!(!wire.is_char_boundary(at));
        let mut reader = Reader::default();
        reader.feed(&wire.as_bytes()[..at]);
        assert!(reader.next().is_none(), "split at {at}");
        reader.feed(&wire.as_bytes()[at..]);
        whole(reader.next());
        assert!(reader.next().is_none());
    }
    let mut reader = Reader::default();
    let bytes = wire.as_bytes();
    for (n, byte) in bytes.iter().enumerate() {
        reader.feed(std::slice::from_ref(byte));
        if n + 1 < bytes.len() {
            assert!(reader.next().is_none(), "a message after {} bytes", n + 1);
        }
    }
    whole(reader.next());
}

/// Start and patches share identity; group paging hydrates late updates.
#[tokio::test]
async fn tool_lifecycle_keeps_one_card_live_replayed_and_group_paged() {
    use hennery_proto::frames::{Indexed, SessionBody};
    use std::collections::BTreeMap;
    for protocol in [1, 2] {
        let c = Collector::start().await;
        let store = &c.state.store;
        store.create_session("s", "h", "claude", "/tmp", "hat", None).unwrap();
        store
            .ingest(
                "s",
                1,
                &SessionBody::SessionStarted {
                    request_id: "r".into(),
                    agent_session_id: "lineage".into(),
                    indexed: Indexed {
                        acp_protocol: Some(protocol),
                        ..Default::default()
                    },
                    agent_home: None,
                },
            )
            .unwrap();
        let mut live = hennery_view::Fold::new();
        let mut cards = BTreeMap::new();
        let updates = [
            json!({"sessionUpdate":"tool_call","toolCallId":"call","title":"Read fixture","kind":"read","status":"pending","rawInput":{"path":"fixture.txt"}}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call","status":"in_progress"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call","status":"completed"}),
        ];
        for (i, update) in updates.into_iter().enumerate() {
            let events = store
                .ingest(
                    "s",
                    i as u64 + 2,
                    &SessionBody::AcpUpdate {
                        indexed: Indexed {
                            acp_protocol: Some(protocol),
                            ..Default::default()
                        },
                        payload: json!({"sessionId":"lineage","update":update}),
                    },
                )
                .unwrap();
            for event in events {
                live.apply(&event, &none_answerable);
                for item in live.take() {
                    if matches!(item.body, Body::ToolCall(_)) {
                        cards.insert(item.id.clone(), item);
                    }
                }
            }
            assert_eq!(cards.len(), 1, "protocol {protocol}, stage {i}");
        }
        let check = |items: &[Item]| {
            let calls: Vec<_> = items
                .iter()
                .filter(|item| matches!(item.body, Body::ToolCall(_)))
                .collect();
            assert_eq!(calls.len(), 1, "protocol {protocol}: {calls:?}");
            let value = serde_json::to_value(calls[0]).unwrap();
            assert_eq!(value["title"], "Read fixture");
            assert_eq!(value["input"], json!({"path":"fixture.txt"}));
            assert_eq!(value["status"], "completed");
        };
        check(&cards.into_values().collect::<Vec<_>>());
        check(&fold(&store.events("s", 0, 100).unwrap(), &none_answerable));
        check(&c.page("s", "?limit=1").await.items);
        if protocol == 2 {
            // Force a new browser page whose first tool event is an update.
            assert!(store.open_turn("s", "next", &[]).unwrap());
            store
                .ingest(
                    "s",
                    5,
                    &SessionBody::TurnStarted {
                        request_id: "next".into(),
                        turn_id: "next".into(),
                    },
                )
                .unwrap();
            store.ingest("s", 6, &SessionBody::AcpUpdate {
                indexed: Indexed { acp_protocol:Some(2), turn_id:Some("next".into()), ..Default::default() },
                payload:json!({"sessionId":"lineage","update":{"sessionUpdate":"tool_call_update","toolCallId":"call","status":"completed"}}),
            }).unwrap();
            let page = c.page("s", "?limit=1").await;
            check(&page.items);
            assert!(page.older);
            let cursor = page.before_turn.as_deref().unwrap();
            let older = c.page("s", &format!("?limit=1&before_turn={cursor}")).await;
            check(&older.items);
            assert!(!older.older);
            // Browser pages upsert stable ids, keeping the newest version.
            let mut merged = BTreeMap::<String, Item>::new();
            for item in page.items.iter().chain(&older.items) {
                if merged.get(&item.id).is_none_or(|old| old.version <= item.version) {
                    merged.insert(item.id.clone(), item.clone());
                }
            }
            check(&merged.into_values().collect::<Vec<_>>());
            let tool_id = |items: &[Item]| {
                items
                    .iter()
                    .find(|item| matches!(item.body, Body::ToolCall(_)))
                    .unwrap()
                    .id
                    .clone()
            };
            assert_eq!(tool_id(&page.items), tool_id(&older.items));
        }
    }
}

/// Every item the session's events ever made, each id once, as it last
/// stood, in the order each first appeared: an unbounded windowed fold
/// kept in memory (the entry pages' reference, correction 2).
fn whole_history(events: &[EventDto]) -> Vec<Item> {
    use std::sync::{Arc, Mutex};
    type Kept = (Vec<String>, std::collections::HashMap<String, (Item, Vec<u8>)>);
    let kept: Arc<Mutex<Kept>> = Arc::default();
    let source = kept.clone();
    let mut fold = hennery_view::Fold::windowed(hennery_view::Window::UNBOUNDED, move |id: &str| {
        source.lock().unwrap().1.get(id).cloned()
    });
    for event in events {
        fold.apply(event, &none_answerable);
        let mut kept = kept.lock().unwrap();
        for (item, bytes) in fold.drain() {
            if !kept.1.contains_key(&item.id) {
                kept.0.push(item.id.clone());
            }
            kept.1.insert(item.id.clone(), (item, bytes));
        }
    }
    let kept = kept.lock().unwrap();
    kept.0.iter().map(|id| kept.1[id].0.clone()).collect()
}

impl Collector {
    async fn entry_page(&self, session: &str, query: &str) -> EntryPage {
        let resp = self
            .client()
            .get(self.url(&format!("/api/view/sessions/{session}{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200, "{query}");
        resp.json().await.unwrap()
    }

    /// Every entry page of the session, `entries` at a time, walked back
    /// from the last to the first; oldest first.
    async fn entry_pages(&self, session: &str, entries: u32) -> Vec<EntryPage> {
        let mut pages = vec![self.entry_page(session, &format!("?entries={entries}")).await];
        while pages.last().unwrap().older {
            let before = pages.last().unwrap().before.clone().expect("a cursor when older");
            pages.push(
                self.entry_page(session, &format!("?entries={entries}&before={before}"))
                    .await,
            );
            assert!(pages.len() < 10_000, "pages never end");
        }
        assert!(pages.last().unwrap().before.is_none());
        pages.reverse();
        pages
    }
}

/// An entry page's items against the whole history: the same items, with
/// the same ids, versions, content and order, each with its entry.
fn same_history(label: &str, got: &[Item], want: &[Item]) {
    assert_eq!(got.len(), want.len(), "{label}: how many items");
    for (at, (got, want)) in got.iter().zip(want).enumerate() {
        assert_eq!(got.entry, Some(at as i64 + 1), "{label}: the entry at {at}");
        assert_eq!(got.id, want.id, "{label}: the id at {at}");
        assert_eq!(got.version, want.version, "{label}: {}'s version", got.id);
        assert_eq!(
            got.first_event_id, want.first_event_id,
            "{label}: {}'s first event",
            got.id
        );
        assert_eq!(got.turn_id, want.turn_id, "{label}: {}'s turn", got.id);
        assert_eq!(got.ts, want.ts, "{label}: {}'s time", got.id);
        assert_eq!(got.body, want.body, "{label}: {}'s content", got.id);
    }
}

/// An entry page tells the hat's history limit (`limit`, slice 9) when
/// the session's hat has one, and nothing otherwise: what the client stops
/// loading a turn at is the hat's setting, read with the page.
#[tokio::test]
async fn an_entry_page_tells_the_hats_history_limit() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    collector.session(&owner, "s");
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    assert_eq!(collector.entry_page("s", "?entries=100").await.limit, None);
    let hennery_kernel::hats::HatChange::Done(hat) = collector.state.hosts.create_hat("Family", None, 1).unwrap()
    else {
        panic!()
    };
    collector
        .conn()
        .execute("UPDATE sessions SET hat_id = ?1 WHERE id = 's'", [&hat.id])
        .unwrap();
    assert_eq!(collector.entry_page("s", "?entries=100").await.limit, None);
    assert_eq!(
        collector.state.store.set_hat_history(&hat.id, Some(2000)).unwrap(),
        hennery_sessions::history::HatHistoryChange::Done(Some(2000))
    );
    assert_eq!(collector.entry_page("s", "?entries=100").await.limit, Some(2000));
    let legacy: Value = collector
        .client()
        .get(collector.url("/api/view/sessions/s"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(legacy.get("limit").is_none(), "not the legacy page's");
    assert_eq!(
        collector.state.store.set_hat_history(&hat.id, None).unwrap(),
        hennery_sessions::history::HatHistoryChange::Done(None)
    );
    assert_eq!(collector.entry_page("s", "?entries=100").await.limit, None);
}

/// Entry pages (`?entries=`) walk back from the last item to the first
/// through their cursors, and together hold every item of the whole
/// history once, numbered densely; each page tells the turn it starts
/// in, with the prompt's start and times, whether or not that prompt is
/// on the page.
#[tokio::test]
async fn entry_pages_walk_back_to_the_start_and_hold_the_whole_history_once() {
    let collector = Collector::start().await;
    for (n, recording) in RECORDINGS.iter().enumerate() {
        let session = format!("session-{n}");
        let events = collector.recorded(recording, &session);
        let whole = whole_history(&events);
        // The recordings never reach a group's budget: the fold of whole
        // turns agrees too.
        let mut legacy = fold(&events, &none_answerable);
        legacy.dedup_by(|a, b| a.id == b.id);
        assert_eq!(legacy.len(), whole.len(), "{recording}");
        let last = collector.entry_page(&session, "?entries=7").await;
        assert_eq!(last.entries, whole.len() as i64, "{recording}");
        assert_eq!(last.revision, events.last().unwrap().event_id, "{recording}");
        assert_eq!(last.generation, 1);
        assert!(!last.epoch.is_empty());
        assert!(last.pinned.is_empty(), "{recording}: no question is open");
        assert_eq!(last.items.len(), 7);
        assert!(last.older);
        let pages = collector.entry_pages(&session, 7).await;
        let walked: Vec<Item> = pages.iter().flat_map(|page| page.items.clone()).collect();
        same_history(recording, &walked, &whole);
        for page in &pages {
            let first = &page.items[0];
            let turn = page.turn.as_ref().expect("the turn the page starts in");
            let group = first.turn_id.clone().unwrap_or_else(|| "start".into());
            assert_eq!(turn.group_id, group, "{recording}");
            // From the walked pages: the reference items carry no entry.
            let of_turn: Vec<&Item> = walked.iter().filter(|item| item.turn_id == first.turn_id).collect();
            assert_eq!(turn.entries, of_turn.len() as i64, "{recording}: {group}'s entries");
            let before = of_turn.iter().filter(|item| item.entry < first.entry).count();
            assert_eq!(
                turn.entries_before, before as i64,
                "{recording}: {group}'s entries before"
            );
            match of_turn.iter().find(|item| matches!(&item.body, Body::UserTurn { .. })) {
                Some(prompt) => {
                    assert_eq!(turn.entry, prompt.entry, "{recording}: {group}'s prompt");
                    assert_eq!(turn.started_at, prompt.ts, "{recording}: {group}'s start");
                    let Body::UserTurn { content, .. } = &prompt.body else {
                        panic!()
                    };
                    let text = content
                        .iter()
                        .filter_map(|block| match block {
                            StoredBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join(" ");
                    assert!(text.starts_with(&turn.text), "{recording}: {group}'s text");
                    // A turn ends by its `turn_ended`, or by the end the
                    // collector synthesizes for one cut short.
                    let ended = events.iter().any(|event| {
                        ["turn_ended", "turn_ended_synthesized"].contains(&event.kind.as_str())
                            && event.body["turn_id"] == group.as_str()
                    });
                    assert_eq!(turn.ended_at.is_some(), ended, "{recording}: {group} ended");
                }
                None => {
                    assert_eq!(group, "start");
                    assert!(turn.entry.is_none());
                }
            }
        }
        // A page of everything at once is the same history.
        let all = collector.entry_page(&session, "?entries=1000").await;
        assert!(!all.older);
        assert!(all.before.is_none());
        same_history(recording, &all.items, &whole);
    }
}

/// A page from an entry on (`?from=`) reads the session's start without
/// walking back to it: the first page holds the first entries, in order,
/// and tells the first turn, for its first message; a page from further
/// on has a cursor to the entries before it; a page from past the end is
/// empty; `from` below 1, or with `before`, is refused.
#[tokio::test]
async fn an_entry_page_from_an_entry_on_reads_the_start_without_walking_back() {
    let collector = Collector::start().await;
    let events = collector.recorded(RECORDINGS[0], "s");
    let whole = whole_history(&events);
    let first = collector.entry_page("s", "?entries=3&from=1").await;
    assert!(!first.older);
    assert!(first.before.is_none());
    assert_eq!(first.items.len(), 3);
    assert_eq!(
        first.items.iter().map(|item| item.entry).collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3)]
    );
    for (got, want) in first.items.iter().zip(&whole) {
        assert_eq!(got.id, want.id);
    }
    let turn = first.turn.as_ref().expect("the turn the start is in");
    let prompt = whole
        .iter()
        .find(|item| matches!(&item.body, Body::UserTurn { .. }))
        .expect("a first prompt");
    assert_eq!(turn.group_id, prompt.turn_id.clone().unwrap());
    let Body::UserTurn { content, .. } = &prompt.body else {
        panic!()
    };
    let text = content
        .iter()
        .filter_map(|block| match block {
            StoredBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(text.starts_with(&turn.text), "the first turn's text");
    assert_eq!(first.entries, whole.len() as i64);
    assert_eq!(first.revision, events.last().unwrap().event_id);
    // From further on: the entries before are a page back by the cursor.
    let later = collector.entry_page("s", "?entries=3&from=4").await;
    assert!(later.older);
    assert_eq!(
        later.items.iter().map(|item| item.entry).collect::<Vec<_>>(),
        [Some(4), Some(5), Some(6)]
    );
    let back = collector
        .entry_page("s", &format!("?entries=3&before={}", later.before.clone().unwrap()))
        .await;
    assert_eq!(
        back.items.iter().map(|item| item.entry).collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3)]
    );
    // From past the end: nothing, with everything older, and a cursor to
    // the entries before, as every page that is `older` has (the client
    // takes a page with none for no page by entries).
    let past = collector
        .entry_page("s", &format!("?entries=3&from={}", whole.len() + 10))
        .await;
    assert!(past.items.is_empty());
    assert!(past.older);
    assert!(past.turn.is_none());
    let last = collector
        .entry_page(
            "s",
            &format!(
                "?entries=3&before={}",
                past.before.clone().expect("a cursor when older")
            ),
        )
        .await;
    let n = whole.len() as i64;
    assert_eq!(
        last.items.iter().map(|item| item.entry).collect::<Vec<_>>(),
        [Some(n - 2), Some(n - 1), Some(n)]
    );
    for query in ["?entries=3&from=0", "?entries=3&from=x", "?entries=3&from=1&before=x"] {
        let resp = collector
            .client()
            .get(collector.url(&format!("/api/view/sessions/s{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{query}");
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "invalid", "{query}");
    }
}

/// A turn far past the group's budget is whole by entries, in pages of
/// bounded size, while the page by turns elides it as before.
#[tokio::test]
async fn a_turn_past_the_group_budget_pages_whole_by_entries() {
    let collector = Collector::start().await;
    collector.session(&collector.owner(), "s");
    let owner = collector.owner();
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let made = hennery_view::cap::GROUP_MAX_ITEMS as i64 + 3000;
    collector
        .conn()
        .execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
             SELECT 's', NULL, 'operator_resumed', '{}', strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?2 FROM n",
            params![made, owner],
        )
        .unwrap();
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    collector.write(&owner, "s", "acp_update", &chunk("done"));
    let legacy = collector.page("s", "").await;
    assert_eq!(
        kind_of(
            legacy
                .items
                .iter()
                .rfind(|i| i.turn_id.as_deref() == Some("t1"))
                .unwrap()
        ),
        "marker/elided"
    );
    let pages = collector.entry_pages("s", 1000).await;
    let walked: Vec<Item> = pages.iter().flat_map(|page| page.items.clone()).collect();
    assert_eq!(walked.len() as i64, 1 + made + 2);
    assert!(walked.iter().all(|item| kind_of(item) != "marker/elided"));
    assert_eq!(pages.len(), 6);
    assert!(pages.iter().all(|page| page.items.len() <= 1000));
    // A page in the middle of the long turn still names the turn and its
    // prompt, which it does not hold.
    let middle = &pages[2];
    assert!(
        middle
            .items
            .iter()
            .all(|item| !matches!(&item.body, Body::UserTurn { .. }))
    );
    let strip = middle.turn.as_ref().unwrap();
    assert_eq!(strip.group_id, "t1");
    assert_eq!(strip.entry, Some(1));
    assert_eq!(strip.text, "go");
    assert_eq!(strip.entries, made + 1);
    assert_eq!(strip.entries_before, middle.items[0].entry.unwrap() - 1);
    assert!(strip.ended_at.is_none());
    for (at, item) in walked.iter().enumerate() {
        assert_eq!(item.entry, Some(at as i64 + 1));
    }
    assert_eq!(walked[made as usize].id, format!("t1:{made}"));
    assert_eq!(walked.last().unwrap().id, "t2:1");
}

/// A cursor that is not this session's, or that is of another generation
/// of its index, is refused: 400 `invalid`, or 400 `stale_cursor` with
/// the last page to be read again.
#[tokio::test]
async fn an_entry_cursor_is_refused_when_foreign_or_stale() {
    let collector = Collector::start().await;
    collector.recorded(RECORDINGS[0], "s");
    collector.recorded(RECORDINGS[1], "other");
    let page = collector.entry_page("s", "?entries=3").await;
    let cursor = page.before.clone().unwrap();
    async fn refused(collector: &Collector, query: &str) -> Value {
        let resp = collector
            .client()
            .get(collector.url(&format!("/api/view/sessions/s{query}")))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 400, "{query}");
        resp.json::<Value>().await.unwrap()
    }
    assert_eq!(
        refused(&collector, "?entries=3&before=not-a-cursor").await["code"],
        "invalid"
    );
    assert_eq!(refused(&collector, "?entries=x").await["code"], "invalid");
    let others = collector.entry_page("other", "?entries=3").await;
    assert_eq!(
        refused(&collector, &format!("?entries=3&before={}", others.before.unwrap())).await["code"],
        "invalid"
    );
    // The index rebuilt (another fold version, a late admission): a new
    // generation, and the old cursor is stale.
    collector
        .conn()
        .execute(
            "UPDATE view_index_state SET fold_version = 0 WHERE session_id = 's'",
            [],
        )
        .unwrap();
    let again = collector.entry_page("s", "?entries=3").await;
    assert_eq!(again.generation, 2);
    assert_eq!(again.items, page.items);
    assert_eq!(
        refused(&collector, &format!("?entries=3&before={cursor}")).await["code"],
        "stale_cursor"
    );
    assert_eq!(
        collector
            .entry_page("s", &format!("?entries=3&before={}", again.before.unwrap()))
            .await
            .items
            .len(),
        3
    );
}

/// A session opens by entries whatever its index's state: an index that
/// cannot be read back is rebuilt once, under a new generation, and one
/// that cannot be rebuilt either is said so, in a reply of its own that
/// sends the client to the page by turns, which still opens the session.
#[tokio::test]
async fn a_session_opens_by_entries_with_a_broken_index_and_says_so_when_it_cannot_be_rebuilt() {
    let collector = Collector::start().await;
    collector.recorded(RECORDINGS[0], "s");
    let page = collector.entry_page("s", "?entries=5").await;
    assert_eq!(page.generation, 1);
    collector
        .conn()
        .execute(
            "UPDATE view_index_state SET fold_state = 'garbage' WHERE session_id = 's'",
            [],
        )
        .unwrap();
    collector.write(&collector.owner(), "s", "user_turn", &turn("tn"));
    let rebuilt = collector.entry_page("s", "?entries=5").await;
    assert_eq!(rebuilt.generation, 2);
    assert_eq!(rebuilt.items.last().unwrap().id, "tn:0");
    assert_eq!(rebuilt.entries, page.entries + 1);
    assert_eq!(rebuilt.items[..4], page.items[1..]);
    // Nothing to rebuild into: the table is gone.
    collector.conn().execute_batch("DROP TABLE view_entries").unwrap();
    let resp = collector
        .client()
        .get(collector.url("/api/view/sessions/s?entries=5"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 503);
    assert_eq!(resp.json::<Value>().await.unwrap()["code"], "index_unavailable");
    let by_turns = collector.page("s", "").await;
    assert_eq!(by_turns.items.last().unwrap().id, "tn:0");
}

/// An index corrupt again right after its rebuild is not rebuilt on every
/// request: the first page resets and builds it once, and this and every
/// later page answer 503 `index_unavailable` with no further reset, while
/// the page by turns opens the session.
#[tokio::test]
async fn a_corrupt_index_is_rebuilt_once_not_on_every_page() {
    let collector = Collector::start().await;
    collector.recorded(RECORDINGS[0], "s");
    assert_eq!(collector.entry_page("s", "?entries=5").await.generation, 1);
    // Every entry written from now on is spoiled: a rebuild cannot help.
    collector
        .conn()
        .execute_batch(
            "CREATE TRIGGER spoil_insert AFTER INSERT ON view_entries BEGIN
                 UPDATE view_entries SET item = X'00' WHERE session_id = NEW.session_id AND entry = NEW.entry; END;
             CREATE TRIGGER spoil_update AFTER UPDATE ON view_entries BEGIN
                 UPDATE view_entries SET item = X'00' WHERE session_id = NEW.session_id AND entry = NEW.entry; END;
             UPDATE view_entries SET item = X'00' WHERE session_id = 's';",
        )
        .unwrap();
    let generation = || -> i64 {
        collector
            .conn()
            .query_row(
                "SELECT generation FROM view_index_state WHERE session_id = 's'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    for _ in 0..2 {
        let resp = collector
            .client()
            .get(collector.url("/api/view/sessions/s?entries=5"))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 503);
        assert_eq!(resp.json::<Value>().await.unwrap()["code"], "index_unavailable");
        assert_eq!(generation(), 2, "rebuilt once");
    }
    assert!(!collector.page("s", "").await.items.is_empty());
}

/// The index task's scan goes on after a session it stopped for is up:
/// at a start with many sessions behind the index, each longer than a
/// batch, every one is indexed in one go, not one per round of
/// `SCAN_EVERY`.
#[tokio::test]
async fn the_scan_indexes_every_session_behind_without_waiting_for_the_next_round() {
    let collector = Collector::start().await;
    let owner = collector.owner();
    let sessions = ["a", "b", "c"];
    for id in sessions {
        collector.session(&owner, id);
        collector.write(&owner, id, "user_turn", &turn("t1"));
        let mut conn = collector.conn();
        let tx = conn.transaction().unwrap();
        for n in 0..hennery_sessions::history::BATCH + 50 {
            tx.execute(
                "INSERT INTO events(session_id, host_seq, kind, body, ts, owner_id)
                 VALUES (?1, NULL, 'acp_update', ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?3)",
                params![id, tool(&format!("c{n}"), "completed").to_string(), owner],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    // Nothing rang for them: only the scan finds them, as at a start.
    let task = hennery_sessions::history::after_startup(&collector.state);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let store = &collector.state.store;
        let done = sessions.iter().all(|id| {
            store
                .index_state(id)
                .unwrap()
                .is_some_and(|state| state.indexed_to == store.revision(id).unwrap())
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the scan waited for its next round: {:?}",
            sessions
                .iter()
                .map(|id| store.index_state(id).unwrap().map(|s| s.indexed_to))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    task.abort();
}

/// An open question is on every entry page: among its items where the
/// page holds it, pinned where it does not, as the store has it, with
/// its entry and its first event either way (the record's overlay takes
/// neither away), also as the page's first entry, where a jump reads it.
#[tokio::test]
async fn an_entry_page_pins_the_open_questions_it_does_not_hold() {
    let collector = Collector::start().await;
    collector.session(&collector.owner(), "s");
    let owner = collector.owner();
    collector.write(&owner, "s", "user_turn", &turn("t1"));
    let asked = question(&collector, "s", "p1", "t1");
    collector.write(&owner, "s", "user_turn", &turn("t2"));
    for i in 0..20 {
        collector.write(&owner, "s", "acp_update", &tool(&format!("c{i}"), "pending"));
    }
    let last = collector.entry_page("s", "?entries=5").await;
    assert!(last.items.iter().all(|item| item.id != "question:p1"));
    assert_eq!(last.pinned.len(), 1);
    let pinned = &last.pinned[0];
    assert_eq!(pinned.id, "question:p1");
    assert_eq!(pinned.entry, Some(2));
    assert_eq!(pinned.first_event_id, asked.event_id);
    let Body::Question(question) = &pinned.body else {
        panic!()
    };
    assert!(question.answerable);
    // The question as the page's first entry: numbered.
    let from_question = collector.entry_page("s", "?entries=22").await;
    assert_eq!(from_question.items[0].id, "question:p1");
    assert_eq!(from_question.items[0].entry, Some(2));
    assert_eq!(from_question.items[0].first_event_id, asked.event_id);
    assert!(from_question.pinned.is_empty());
    let all = collector.entry_page("s", "?entries=1000").await;
    assert!(all.pinned.is_empty());
    let held = all.items.iter().find(|item| item.id == "question:p1").unwrap();
    assert_eq!(held.entry, Some(2));
    let Body::Question(question) = &held.body else { panic!() };
    assert!(
        question.answerable,
        "the overlay decides answerable on an entry page too"
    );
}
