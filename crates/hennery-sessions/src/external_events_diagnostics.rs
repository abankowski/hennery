//! Operator-only bounded delivery diagnostics. No destination, secret or payload leaves this API.
use crate::AppState;
use axum::{
    Json, Router,
    extract::{Query, State},
    response::{IntoResponse, Response},
    routing::get,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    after: String,
}
fn error_category(value: Option<String>) -> Option<String> {
    value.map(|v| match v.as_str() {
        "authority_revoked" | "http_4xx" | "http_5xx" | "http_429" | "timeout" | "connection_refused" | "tls_error"
        | "challenge_failed" | "overflow" | "retention_gap" | "queue_capacity" | "event_rejected" | "expired" => v,
        _ => "internal_error".into(),
    })
}
fn read(state: &AppState, after: &str) -> anyhow::Result<Value> {
    let conn = state.store.conn();
    let mut statement=conn.prepare("SELECT s.id,s.grant_id,s.session_id,s.name,s.generation,s.expires_at,s.state,s.last_error,s.last_delivery_at,
        (SELECT count(*) FROM external_event_deliveries d WHERE d.owner_id=s.owner_id AND d.subscription_id=s.id AND d.state IN ('pending','leased')),
        (SELECT COALESCE(max(attempts),0) FROM external_event_deliveries d WHERE d.owner_id=s.owner_id AND d.subscription_id=s.id)
        FROM external_event_subscriptions s WHERE s.owner_id=?1 AND s.id>?2 ORDER BY s.id LIMIT 51")?;
    let mut rows=statement.query_map(params![state.store.owner_id(),after],|r|Ok(json!({
        "id":r.get::<_,String>(0)?,"grant_id":r.get::<_,String>(1)?,"session_id":r.get::<_,String>(2)?,
        "name":r.get::<_,String>(3)?,"generation":r.get::<_,i64>(4)?,"expires_at":r.get::<_,i64>(5)?,
        "state":r.get::<_,String>(6)?,"last_error":error_category(r.get(7)?),"last_delivery_at":r.get::<_,Option<i64>>(8)?,
        "pending_deliveries":r.get::<_,i64>(9)?,"max_attempts":r.get::<_,i64>(10)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let more = rows.len() > 50;
    rows.truncate(50);
    let next = if more {
        rows.last().and_then(|r| r.get("id")).cloned().unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(json!({"subscriptions":rows,"next_cursor":next,"delivery_acknowledgment":"endpoint_accepted"}))
}
async fn list(State(state): State<AppState>, Query(page): Query<Page>) -> Response {
    if page.after.len() > 128 {
        return crate::api::error(
            axum::http::StatusCode::BAD_REQUEST,
            "invalid_arguments",
            "invalid cursor",
        );
    }
    match read(&state, &page.after) {
        Ok(data) => {
            let mut response = Json(data).into_response();
            response
                .headers_mut()
                .insert("cache-control", axum::http::HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => crate::api::internal(error),
    }
}
pub(crate) fn router(state: AppState) -> Router {
    hennery_kernel::auth::operator_only(
        Router::new().route("/api/external-events", get(list)),
        state.operator.clone(),
    )
    .with_state(state)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostics_never_echo_unknown_failure_details() {
        assert_eq!(
            error_category(Some("https://example.com/PRIVATE_CALLBACK".into())).as_deref(),
            Some("internal_error")
        );
        assert_eq!(error_category(Some("timeout".into())).as_deref(), Some("timeout"));
    }
    #[tokio::test]
    async fn diagnostics_requires_operator_authentication() {
        use tower::ServiceExt;
        let state = AppState::new(
            crate::store::Store::open_in_memory().unwrap(),
            hennery_kernel::hosts::Hosts::open_in_memory().unwrap(),
            hennery_kernel::operator::Operator::open_in_memory().unwrap(),
        );
        let response = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .uri("/api/external-events")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::UNAUTHORIZED);
    }
    #[test]
    fn diagnostics_pages_metadata_without_destinations_secrets_or_raw_errors() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let hosts = hennery_kernel::hosts::Hosts::open(&db).unwrap();
        let hat = hosts.default_hat_for_new_hosts().unwrap();
        let store = crate::store::Store::open(&db).unwrap();
        store
            .create_session("s", "host", "fake", "/project", &hat, None)
            .unwrap();
        let (grant, _) = store
            .issue_external_client(&crate::external_clients::NewClient {
                label: "test".into(),
                scope: Some(crate::external_clients::GrantScope {
                    all_hats: true,
                    all_hosts: true,
                    hat_ids: vec![],
                    roots: vec![],
                }),
                read_metadata: true,
                read_events: true,
                expires_in_days: 1,
                never_expires: false,
                ..Default::default()
            })
            .unwrap();
        for i in 0..51 {
            store.conn().execute("INSERT INTO external_event_subscriptions(owner_id,id,grant_id,grant_revision,identity_hash,session_id,name,expires_at,state,activation_watermark,scan_watermark,destination,secret,last_error) VALUES(?1,?2,?3,1,?2,'s','hennery.turn.ended',9999999999,'active',0,0,?4,?5,'PRIVATE_ERROR')",params![store.owner_id(),format!("sub{i:03}"),grant.client_id,b"PRIVATE_CALLBACK".as_slice(),b"PRIVATE_SECRET".as_slice()]).unwrap();
        }
        let state = AppState::new(store, hosts, hennery_kernel::operator::Operator::open(&db).unwrap());
        let first = read(&state, "").unwrap();
        assert_eq!(first["subscriptions"].as_array().unwrap().len(), 50);
        assert_eq!(first["next_cursor"], "sub049");
        assert_eq!(first["subscriptions"][0]["last_error"], "internal_error");
        assert!(!first.to_string().contains("PRIVATE_"));
        let last = read(&state, first["next_cursor"].as_str().unwrap()).unwrap();
        assert_eq!(last["subscriptions"].as_array().unwrap().len(), 1);
        assert!(last["next_cursor"].is_null());
    }
}
