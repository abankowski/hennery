//! Isolated process: capture the real endpoint's protocol diagnostics without racing subscribers.
use axum::{
    body::Body,
    extract::ConnectInfo,
    http::{Request, StatusCode},
};
use hennery_kernel::{hosts::Hosts, operator::Operator};
use hennery_sessions::{
    AppState,
    external_clients::{GrantScope, NewClient},
    store::Store,
};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Captured {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
#[tokio::test]
async fn protocol_logs_correlate_rejections_without_client_content() {
    let captured = Captured::default();
    let writer = captured.clone();
    tracing::subscriber::set_global_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .finish(),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let hosts = Hosts::open(&db).unwrap();
    let store = Store::open(&db).unwrap();
    let (_, token) = store
        .issue_external_client(&NewClient {
            label: "PRIVATE_CLIENT_NAME".into(),
            scope: Some(GrantScope {
                hat_ids: vec![],
                all_hats: true,
                roots: vec![],
                all_hosts: true,
            }),
            read_metadata: true,
            read_events: true,
            expires_in_days: 1,
            never_expires: false,
            ..Default::default()
        })
        .unwrap();
    let state = AppState::new(store, hosts, Operator::open(&db).unwrap());
    let body = json!({"jsonrpc":"2.0","id":"PRIVATE_REQUEST_ID","method":"events/stream","params":{
        "callback":"https://example.com/PRIVATE_CALLBACK","secret":"PRIVATE_SECRET","data":"PRIVATE_PAYLOAD",
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},
            "io.modelcontextprotocol/clientInfo":{"name":"PRIVATE_CLIENT_NAME","version":"PRIVATE_CLIENT_VERSION"}}
    }});
    let response = hennery_sessions::router(state)
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mcp/external/hennery")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .header("accept", "application/json, text/event-stream")
                .header("mcp-protocol-version", "2026-07-28")
                .header("mcp-method", "PRIVATE_UNKNOWN_METHOD")
                .extension(ConnectInfo("127.0.0.1:12345".parse::<std::net::SocketAddr>().unwrap()))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let trace = response.headers()["x-hennery-trace-id"].to_str().unwrap();
    let output = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains(trace), "missing correlated trace: {output}");
    assert!(output.contains("protocol_rejected"));
    assert!(output.contains("HeaderMismatch"));
    assert!(!output.contains("PRIVATE_"), "unexpected client data in logs");
    assert!(!output.contains(&token), "unexpected access token in logs");
}
