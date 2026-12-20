use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use hennery_gateway::{api::GatewayState, key::MasterKey, scope::ProxyStore, session::GatewayMcp, store::GatewayStore};
use hennery_kernel::{
    hats::HatChange,
    hosts::{Enrollment, Hosts},
    operator::Operator,
    secret::unix_now,
};
use hennery_proto::frames::{
    AgentIsolation, Capabilities, Capability, CollectorFrame, McpIsolation, McpServer, SessionBody,
};
use hennery_sessions::{
    AppState,
    store::{McpContext, Store},
};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

struct World {
    _dir: tempfile::TempDir,
    db: std::path::PathBuf,
    app: AppState,
    gateway: GatewayState,
    hat: String,
    other: String,
    _receivers: Vec<tokio::sync::mpsc::UnboundedReceiver<CollectorFrame>>,
}
impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("hennery.db");
        let hosts = Hosts::open(&db).unwrap();
        for (host, key) in [
            (
                "host",
                "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            ),
            (
                "host2",
                "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            ),
        ] {
            hosts
                .register(
                    host,
                    &Enrollment {
                        public_key: key.into(),
                        name: host.into(),
                        host_version: "0".into(),
                        platform: "linux".into(),
                    },
                    1,
                )
                .unwrap();
            hosts
                .record_hello(host, "0", &Capabilities(vec![Capability::McpServers]), unix_now())
                .unwrap();
            hosts
                .record_mcp_isolation(
                    host,
                    &AgentIsolation([("claude".into(), McpIsolation::ClaudeStrict)].into()),
                )
                .unwrap();
        }
        let hat = hosts.host("host").unwrap().unwrap().default_hat_id;
        let HatChange::Done(other) = hosts.create_hat("Other", None, 1).unwrap() else {
            panic!()
        };
        let operator = Arc::new(Operator::open(&db).unwrap());
        let token = operator.issue_setup_token(unix_now()).unwrap().unwrap();
        operator
            .set_up(&token, "correct horse battery", "https://hennery.example", unix_now())
            .unwrap();
        let gateway_store = Arc::new(GatewayStore::open(&db).unwrap());
        let gateway = GatewayState {
            runtime: Arc::new(hennery_gateway::runtime::Runtime::new(
                gateway_store.clone(),
                Arc::new(ProxyStore::open(&db).unwrap()),
                Arc::new(MasterKey::from_bytes([7; 32])),
                hennery_kernel::egress::Egress::new(hennery_kernel::egress::Timeouts::DEFAULT).unwrap(),
                Arc::new(hennery_gateway::notify::Silent),
            )),
            operator,
        };
        let app = AppState::new(
            Store::open(&db).unwrap(),
            Hosts::open(&db).unwrap(),
            Operator::open(&db).unwrap(),
        );
        app.store.set_session_mcp(Arc::new(GatewayMcp::for_collector(&gateway)));
        let mut receivers = Vec::new();
        for host in ["host", "host2"] {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            let r = app
                .hub
                .register(
                    host,
                    tx,
                    Capabilities(vec![Capability::McpServers, Capability::Steering]),
                    AgentIsolation([("claude".into(), McpIsolation::ClaudeStrict)].into()),
                )
                .unwrap();
            app.hub.mark_ready(host, r.conn_id);
            receivers.push(rx);
        }
        Self {
            _dir: dir,
            db,
            app,
            gateway,
            hat,
            other: other.id,
            _receivers: receivers,
        }
    }
    fn start(&self, id: &str, host: &str, hat: &str, active: bool) -> String {
        let mcp = self
            .app
            .store
            .create_session_with_mcp(
                id,
                host,
                "claude",
                "/project",
                hat,
                None,
                McpContext {
                    capable: true,
                    isolation: McpIsolation::ClaudeStrict,
                    rules_name_other_hats: false,
                    source_policy: false,
                    native_sources: false,
                },
            )
            .unwrap()
            .unwrap();
        let token = mcp
            .servers
            .iter()
            .find_map(|s| match s {
                McpServer::Http { name, headers, .. } if name == "hennery_notifications" => {
                    Some(headers[0].value.strip_prefix("Bearer ").unwrap().to_owned())
                }
                _ => None,
            })
            .unwrap();
        if active {
            let mut started = SessionBody::session_started("start", format!("agent-{id}"));
            if let SessionBody::SessionStarted { indexed, .. } = &mut started {
                indexed.steering_supported = true;
            }
            self.app.store.ingest(id, 1, &started).unwrap();
        }
        token
    }
    async fn rpc(&self, token: &str, method: &str, params: Value) -> (StatusCode, Value) {
        let response = hennery_sessions::builtin::router(self.app.clone(), self.gateway.clone())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp/builtin/notifications")
                    .header("content-type", "application/json")
                    .header("accept", "application/json")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(
                        json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), 512 * 1024).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap())
    }
    async fn tool(&self, token: &str, name: &str, args: Value) -> Value {
        let (status, body) = self
            .rpc(token, "tools/call", json!({"name":name,"arguments":args}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["result"].clone()
    }
}

#[tokio::test]
async fn permission_is_live_independent_and_hat_scoped() {
    let mut w = World::new();
    let (push, mut notices) = hennery_kernel::push::Push::new();
    w.app.push = push;
    let token = w.start("sender", "host", &w.hat, true);
    let other = w.start("other", "host2", &w.other, true);
    let (_, list) = w.rpc(&token, "tools/list", json!({})).await;
    assert_eq!(list["result"]["tools"], json!([]));
    let denied = w.tool(&token, "session_notify", json!({"message":"Ready"})).await;
    assert_eq!(denied["isError"], true);
    w.app
        .hosts
        .set_push_policy(
            &w.hat,
            hennery_kernel::push::PushPolicy {
                agent_notifications: true,
                ..Default::default()
            },
        )
        .unwrap();
    let (_, list) = w.rpc(&token, "tools/list", json!({})).await;
    assert_eq!(list["result"]["tools"][0]["name"], "session_notify");
    let sent = w
        .tool(&token, "session_notify", json!({"message":"Build finished"}))
        .await;
    assert_eq!(sent["isError"], false, "{sent}");
    assert_eq!(sent["structuredContent"]["status"], "submitted");
    let notice = notices.try_recv().unwrap();
    assert_eq!(notice.hat_id, w.hat);
    assert_eq!(notice.url, "/sessions/sender");
    assert_eq!(notice.detail.as_deref(), Some("Build finished"));
    let payload = hennery_kernel::delivery::payload_for(&notice, Default::default()).unwrap();
    assert!(!payload.body.contains("Build finished"));
    assert!(
        hennery_kernel::delivery::payload_for(
            &notice,
            hennery_kernel::push::PushPolicy {
                muted: true,
                ..Default::default()
            }
        )
        .is_none()
    );
    assert!(w.app.store.agent_notification_current(&notice).unwrap());
    assert_eq!(
        w.tool(&other, "session_notify", json!({"message":"Other"})).await["isError"],
        true
    );
    for args in [
        json!({"message":" "}),
        json!({"message":"\u{200b}"}),
        json!({"message":"x".repeat(1025)}),
        json!({"message":"Ready","hat_id":w.other}),
        json!({"message":"Ready","url":"https://example.com"}),
    ] {
        assert_eq!(w.tool(&token, "session_notify", args).await["isError"], true);
    }
    assert!(notices.try_recv().is_none());
    w.app.hosts.set_push_policy(&w.hat, Default::default()).unwrap();
    assert!(!w.app.store.agent_notification_current(&notice).unwrap());
    assert_eq!(
        w.tool(&token, "session_notify", json!({"message":"Again"})).await["isError"],
        true
    );
    assert!(notices.try_recv().is_none());
}

#[tokio::test]
async fn closing_or_revoking_the_sender_blocks_notifications() {
    let mut w = World::new();
    let (push, mut notices) = hennery_kernel::push::Push::new();
    w.app.push = push;
    w.app
        .hosts
        .set_push_policy(
            &w.hat,
            hennery_kernel::push::PushPolicy {
                agent_notifications: true,
                ..Default::default()
            },
        )
        .unwrap();
    let token = w.start("closing", "host", &w.hat, true);
    assert_eq!(
        w.tool(&token, "session_notify", json!({"message":"Before close"}))
            .await["isError"],
        false
    );
    let notice = notices.try_recv().unwrap();
    w.app.store.record_close_request("closing").unwrap();
    assert!(!w.app.store.agent_notification_current(&notice).unwrap());
    let (status, _) = w
        .rpc(
            &token,
            "tools/call",
            json!({"name":"session_notify","arguments":{"message":"After close"}}),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let token = w.start("revoking", "host", &w.hat, true);
    assert_eq!(
        w.tool(&token, "session_notify", json!({"message":"Before revoke"}))
            .await["isError"],
        false
    );
    notices.try_recv().unwrap();
    let conn = rusqlite::Connection::open(&w.db).unwrap();
    conn.execute("DELETE FROM gw_session_tokens WHERE session_id='revoking'", [])
        .unwrap();
    let (status, _) = w.rpc(&token, "tools/list", json!({})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(notices.try_recv().is_none());
}
