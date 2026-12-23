//! HTTP Events push adapter. No user-controlled protocol text enters tracing.
use crate::{AppState, external_clients::ExternalIdentity};
use axum::response::{IntoResponse, Response, Sse, sse::Event};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{convert::Infallible, time::Duration};

pub(crate) const NAMES: &[&str] = &[
    "hennery.turn.ended",
    "hennery.input.required",
    "hennery.input.closed",
    "hennery.session.unavailable",
];
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Arguments {
    pub session_id: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StreamRequest {
    name: String,
    arguments: Arguments,
    #[serde(default)]
    cursor: Option<Value>,
    #[serde(default, rename = "maxAgeMs")]
    _max_age_ms: Option<u64>,
    #[serde(default, rename = "_meta")]
    _meta: Option<Value>,
}
pub(crate) fn catalog() -> Value {
    json!({"events":NAMES.iter().map(|name|json!({"name":name,"description":match *name {
    "hennery.turn.ended"=>"A turn ended with an outcome. This does not establish session completion.",
    "hennery.input.required"=>"Input is required; read current state and category. Permissions remain in the operator UI.",
    "hennery.input.closed"=>"An input request closed, invalidating the earlier prompt. Read current state before acting.",
    _=>"The session may be unavailable. Read current session state before acting."
 },"delivery":["push","webhook"],
 "inputSchema":{"type":"object","properties":{"session_id":{"type":"string","minLength":1,"maxLength":128}},"required":["session_id"],"additionalProperties":false},
 "payloadSchema":{"type":"object","properties":{"schema_version":{"const":1},"session_id":{"type":"string"},"source_event_id":{"type":"integer"},"turn_id":{"type":"string"},"pending_id":{"type":"string"},"outcome":{"type":"string"},"reason":{"type":"string"},"category":{"type":"string"},"read_tool":{"type":"object"}},"required":["schema_version","session_id","source_event_id","read_tool"],"additionalProperties":false}})).collect::<Vec<_>>()})
}
fn notification(method: &str, mut params: Value, id: &Value) -> Event {
    params["_meta"] = json!({"io.modelcontextprotocol/subscriptionId":id});
    Event::default().data(json!({"jsonrpc":"2.0","method":method,"params":params}).to_string())
}
struct Cursor {
    state: AppState,
    identity: ExternalIdentity,
    id: Value,
    session: String,
    name: String,
    watermark: i64,
    initial: bool,
    ended: bool,
    final_sent: bool,
    trace: String,
    doorbell: tokio::sync::broadcast::Receiver<hennery_proto::rest::EventDto>,
    _permit: tokio::sync::OwnedSemaphorePermit,
    _session_permit: hennery_kernel::egress::Permit,
}
impl Drop for Cursor {
    fn drop(&mut self) {
        tracing::info!(target:"hennery_events", trace_id=%self.trace,profile="events-draft-2026-02-19",lifecycle="closed","Events stream closed");
    }
}
pub(crate) fn stream(
    state: AppState,
    identity: ExternalIdentity,
    id: Value,
    params: Value,
) -> anyhow::Result<Response> {
    let request: StreamRequest = serde_json::from_value(params)?;
    anyhow::ensure!(
        NAMES.contains(&request.name.as_str()) && request.arguments.session_id.len() <= 128,
        "invalid_arguments"
    );
    anyhow::ensure!(request.cursor.is_none(), "unsupported_cursor");
    anyhow::ensure!(identity.client.read_events, "external_forbidden");
    state
        .store
        .external_authorized_read(&identity, &request.arguments.session_id, false)?;
    static LIMIT: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
    let permit = LIMIT
        .get_or_init(|| std::sync::Arc::new(tokio::sync::Semaphore::new(100)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| anyhow::anyhow!("subscription_limit"))?;
    static SESSIONS: std::sync::OnceLock<hennery_kernel::egress::Limiter> = std::sync::OnceLock::new();
    let session_permit = SESSIONS
        .get_or_init(|| hennery_kernel::egress::Limiter::new(20))
        .try_acquire(&format!("{}:{}", state.store.owner_id(), request.arguments.session_id))
        .map_err(|_| anyhow::anyhow!("subscription_limit"))?;
    let doorbell = state.hub.subscribe();
    let watermark = state.store.conn().query_row(
        "SELECT COALESCE(MAX(sequence),0) FROM external_event_facts WHERE owner_id=?1",
        [state.store.owner_id()],
        |r| r.get(0),
    )?;
    let trace = uuid::Uuid::now_v7().to_string();
    tracing::info!(target:"hennery_events",trace_id=%trace,profile="events-draft-2026-02-19",method="events_stream",lifecycle="active","Events stream opened");
    let response_trace = trace.clone();
    let cursor = Cursor {
        state,
        identity,
        id,
        session: request.arguments.session_id,
        name: request.name,
        watermark,
        initial: true,
        ended: false,
        final_sent: false,
        trace,
        doorbell,
        _permit: permit,
        _session_permit: session_permit,
    };
    let output = futures::stream::unfold(cursor, |mut c| async move {
        if c.ended {
            if c.final_sent {
                return None;
            }
            c.final_sent = true;
            return Some((
                Ok::<_, Infallible>(Event::default().data(
                    json!({"jsonrpc":"2.0","id":c.id,"result":{"resultType":"complete","_meta":{}}}).to_string(),
                )),
                c,
            ));
        }
        if c.initial {
            if !c
                .state
                .store
                .external_events_identity(&c.identity.client.client_id, c.identity.client.revision)
                .ok()
                .flatten()
                .is_some_and(|identity| {
                    c.state
                        .store
                        .external_authorized_read(&identity, &c.session, false)
                        .is_ok()
                })
            {
                c.ended = true;
                return Some((
                    Ok(notification(
                        "notifications/events/terminated",
                        json!({"error":{"code":-32024,"message":"Forbidden"}}),
                        &c.id,
                    )),
                    c,
                ));
            }
            c.initial = false;
            return Some((
                Ok::<_, Infallible>(notification(
                    "notifications/events/active",
                    json!({"cursor":null,"truncated":false}),
                    &c.id,
                )),
                c,
            ));
        }
        loop {
            if c.state.shutdown.is_cancelled()
                || !c
                    .state
                    .store
                    .external_events_identity(&c.identity.client.client_id, c.identity.client.revision)
                    .ok()
                    .flatten()
                    .is_some_and(|identity| {
                        c.state
                            .store
                            .external_authorized_read(&identity, &c.session, false)
                            .is_ok()
                    })
            {
                c.ended = true;
                tracing::info!(target:"hennery_events",trace_id=%c.trace,lifecycle="terminated",reason="authority_or_shutdown","Events stream terminated");
                return Some((
                    Ok(notification(
                        "notifications/events/terminated",
                        json!({"error":{"code":-32024,"message":"Forbidden"}}),
                        &c.id,
                    )),
                    c,
                ));
            }
            let row: rusqlite::Result<Option<(i64, String, String, String)>> = {
                use rusqlite::OptionalExtension;
                c.state.store.conn().query_row("SELECT sequence,event_id,timestamp,data FROM external_event_facts WHERE owner_id=?1 AND session_id=?2 AND name=?3 AND sequence>?4 ORDER BY sequence LIMIT 1",params![c.state.store.owner_id(),c.session,c.name,c.watermark],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).optional()
            };
            match row {
                Ok(Some((seq, event_id, timestamp, data))) => {
                    c.watermark = seq;
                    let data: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                    tracing::debug!(target:"hennery_events",trace_id=%c.trace,event_id=%event_id,lifecycle="event","Events stream occurrence");
                    return Some((
                        Ok(notification(
                            "notifications/events/event",
                            json!({"eventId":event_id,"name":c.name,"timestamp":timestamp,"data":data,"cursor":null}),
                            &c.id,
                        )),
                        c,
                    ));
                }
                Err(_) => {
                    c.ended = true;
                    return Some((
                        Ok(notification(
                            "notifications/events/terminated",
                            json!({"error":{"code":-32603,"message":"InternalError"}}),
                            &c.id,
                        )),
                        c,
                    ));
                }
                _ => {}
            }
            tokio::select! {
              _=c.doorbell.recv()=>continue,
              _=tokio::time::sleep(Duration::from_secs(15))=>{},
              _=c.state.shutdown.cancelled()=>continue,
            }
            tracing::debug!(target:"hennery_events",trace_id=%c.trace,lifecycle="heartbeat","Events stream heartbeat");
            return Some((
                Ok(notification(
                    "notifications/events/heartbeat",
                    json!({"cursor":null}),
                    &c.id,
                )),
                c,
            ));
        }
    });
    let mut response = Sse::new(output).into_response();
    response
        .headers_mut()
        .insert("x-hennery-trace-id", response_trace.parse().expect("UUID header"));
    response
        .headers_mut()
        .insert("x-accel-buffering", axum::http::HeaderValue::from_static("no"));
    response
        .headers_mut()
        .insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    #[tokio::test]
    async fn stream_reads_committed_facts_and_terminates_after_grant_revocation() {
        use hennery_kernel::{
            hosts::{Enrollment, Hosts},
            operator::Operator,
        };
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let hosts = Hosts::open(&db).unwrap();
        hosts
            .register(
                "host",
                &Enrollment {
                    public_key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into(),
                    name: "test".into(),
                    host_version: "test".into(),
                    platform: "test".into(),
                },
                0,
            )
            .unwrap();
        let hat = hosts.host("host").unwrap().unwrap().default_hat_id;
        let store = crate::store::Store::open(&db).unwrap();
        store
            .create_session("s", "host", "fake", "/project", &hat, None)
            .unwrap();
        let (client, token) = store
            .issue_external_client(&crate::external_clients::NewClient {
                label: "test".into(),
                hat_id: hat,
                roots: vec![crate::external_clients::RootGrant {
                    host_id: "host".into(),
                    root: "/project".into(),
                }],
                read_metadata: true,
                read_events: true,
                existing_sessions: true,
                expires_in_days: 1,
                never_expires: false,
                ..Default::default()
            })
            .unwrap();
        let identity = store.authenticate_external(&token).unwrap().unwrap();
        let state = AppState::new(store, hosts, Operator::open(&db).unwrap());
        let response = stream(
            state.clone(),
            identity,
            json!(17),
            json!({"name":"hennery.turn.ended","arguments":{"session_id":"s"},"cursor":null}),
        )
        .unwrap();
        uuid::Uuid::parse_str(response.headers()["x-hennery-trace-id"].to_str().unwrap()).unwrap();
        let mut frames = response.into_body().into_data_stream();
        let active = frames.next().await.unwrap().unwrap();
        assert!(
            std::str::from_utf8(&active)
                .unwrap()
                .contains("notifications/events/active")
        );
        let fact = hennery_proto::rest::EventDto {
            event_id: 77,
            session_id: "s".into(),
            host_seq: None,
            kind: "turn_ended".into(),
            body: json!({"outcome":"completed","question":"private text"}),
            ts: "2026-12-20T12:00:00Z".into(),
        };
        {
            let mut conn = state.store.conn();
            let tx = conn.transaction().unwrap();
            super::super::external_events::record_in(&tx, state.store.owner_id(), &fact).unwrap();
            tx.commit().unwrap();
        }
        state.hub.publish(fact);
        let frame = tokio::time::timeout(Duration::from_secs(1), frames.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let text = std::str::from_utf8(&frame).unwrap();
        assert!(text.contains("notifications/events/event"));
        assert!(text.contains("subscriptionId\":17"));
        assert!(!text.contains("private text"));
        state.store.revoke_external_client(&client.client_id).unwrap();
        let frame = frames.next().await.unwrap().unwrap();
        assert!(
            std::str::from_utf8(&frame)
                .unwrap()
                .contains("notifications/events/terminated")
        );
        let frame = frames.next().await.unwrap().unwrap();
        assert!(std::str::from_utf8(&frame).unwrap().contains("resultType"));
        assert!(frames.next().await.is_none());
    }
}
