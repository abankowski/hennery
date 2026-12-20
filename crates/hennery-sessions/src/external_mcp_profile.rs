//! Dual-era HTTP framing. Logs contain fixed categories and server-generated IDs only.
use axum::{
    Json,
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

pub(crate) const MODERN_VERSION: &str = "2026-07-28";
pub(crate) const VERSIONS: &[&str] = &[MODERN_VERSION, "2025-11-25", "2025-06-18"];
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Profile {
    Legacy,
    Modern,
}

fn fixed_error(request: &Value, code: i32, reason: &'static str, data: Value) -> Box<Response> {
    let trace = uuid::Uuid::now_v7().to_string();
    let field = match data.get("header").and_then(Value::as_str) {
        Some("MCP-Protocol-Version") => "protocol_version",
        Some("Mcp-Method") => "method",
        Some("Mcp-Name") => "name",
        _ => "none",
    };
    tracing::warn!(target:"hennery_events", trace_id=%trace, profile="2026-07-28", lifecycle="protocol_rejected", reason, field, code, "MCP request rejected");
    let mut response = (StatusCode::BAD_REQUEST, Json(json!({"jsonrpc":"2.0", "id":request.get("id").cloned().unwrap_or(Value::Null),"error":{"code":code,"message":reason,"data":data}}))).into_response();
    response.headers_mut().insert(
        "x-hennery-trace-id",
        HeaderValue::from_str(&trace).expect("UUID header"),
    );
    response
        .headers_mut()
        .insert("cache-control", HeaderValue::from_static("no-store"));
    Box::new(response)
}
fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    Some(value)
}
fn decoded_name(value: &str) -> Option<String> {
    if let Some(encoded) = value.strip_prefix("=?base64?").and_then(|v| v.strip_suffix("?=")) {
        return String::from_utf8(STANDARD.decode(encoded).ok()?).ok();
    }
    if value.trim() != value || !value.bytes().all(|b| b == b'\t' || (0x20..=0x7e).contains(&b)) {
        return None;
    }
    Some(value.to_owned())
}
/// Legacy clients keep their existing initialization path. Presence of version
/// metadata, or a non-legacy version header, selects strict modern validation.
pub(crate) fn validate(headers: &HeaderMap, request: &Value) -> Result<Profile, Box<Response>> {
    let meta = request.pointer("/params/_meta");
    let body_version = meta.and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"));
    let version = header(headers, "mcp-protocol-version");
    let modern =
        body_version.is_some() || version.is_some_and(|v| !crate::external_mcp::PROTOCOL_VERSIONS.contains(&v));
    if !modern {
        if headers.get_all("mcp-protocol-version").iter().count() > 1 {
            return Err(fixed_error(
                request,
                -32020,
                "HeaderMismatch",
                json!({"header":"MCP-Protocol-Version"}),
            ));
        }
        return Ok(Profile::Legacy);
    }
    let Some(version) = version else {
        return Err(fixed_error(
            request,
            -32020,
            "HeaderMismatch",
            json!({"header":"MCP-Protocol-Version"}),
        ));
    };
    if body_version.and_then(Value::as_str) != Some(version) {
        return Err(fixed_error(
            request,
            -32020,
            "HeaderMismatch",
            json!({"header":"MCP-Protocol-Version"}),
        ));
    }
    if version != MODERN_VERSION {
        return Err(fixed_error(
            request,
            -32022,
            "Unsupported protocol version",
            json!({"supported":VERSIONS,"requested":version}),
        ));
    }
    if header(headers, "mcp-method") != request.get("method").and_then(Value::as_str) {
        return Err(fixed_error(
            request,
            -32020,
            "HeaderMismatch",
            json!({"header":"Mcp-Method"}),
        ));
    }
    let accept = headers
        .get_all("accept")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|v| v.trim().split(';').next().unwrap_or_default())
        .collect::<Vec<_>>();
    if !accept.contains(&"application/json") || !accept.contains(&"text/event-stream") {
        return Err(fixed_error(request, -32600, "invalid_accept", json!({})));
    }
    if !meta
        .and_then(|m| m.get("io.modelcontextprotocol/clientCapabilities"))
        .is_some_and(Value::is_object)
    {
        return Err(fixed_error(request, -32602, "invalid_client_capabilities", json!({})));
    }
    if let Some(info) = meta.and_then(|m| m.get("io.modelcontextprotocol/clientInfo"))
        && (!info.is_object()
            || !info.get("name").is_some_and(Value::is_string)
            || !info.get("version").is_some_and(Value::is_string))
    {
        return Err(fixed_error(request, -32602, "invalid_client_info", json!({})));
    }
    let key = match request.get("method").and_then(Value::as_str) {
        Some("tools/call" | "prompts/get") => Some("name"),
        Some("resources/read") => Some("uri"),
        _ => None,
    };
    if let Some(key) = key {
        let expected = request.get("params").and_then(|p| p.get(key)).and_then(Value::as_str);
        if expected.is_none() || header(headers, "mcp-name").and_then(decoded_name).as_deref() != expected {
            return Err(fixed_error(
                request,
                -32020,
                "HeaderMismatch",
                json!({"header":"Mcp-Name"}),
            ));
        }
    }
    Ok(Profile::Modern)
}

pub(crate) fn discover() -> Value {
    json!({"resultType":"complete","supportedVersions":VERSIONS,"capabilities":{"tools":{},"events":{}},"_meta":{"io.modelcontextprotocol/serverInfo":{"name":"hennery-external","version":env!("CARGO_PKG_VERSION")}}})
}
/// Add modern result framing to finite JSON responses; SSE bodies remain streaming.
pub(crate) async fn finish(response: Response, profile: Profile) -> Response {
    if profile == Profile::Legacy {
        return response;
    }
    let trace = response
        .headers()
        .get("x-hennery-trace-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| uuid::Uuid::parse_str(v).ok())
        .unwrap_or_else(uuid::Uuid::now_v7)
        .to_string();
    let (mut parts, body) = response.into_parts();
    parts.headers.insert(
        "x-hennery-trace-id",
        HeaderValue::from_str(&trace).expect("UUID header"),
    );
    if !parts
        .headers
        .get("content-type")
        .and_then(|h| h.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"))
    {
        tracing::debug!(target:"hennery_events",trace_id=%trace,profile=MODERN_VERSION,lifecycle="response",status=parts.status.as_u16(),"MCP response started");
        return Response::from_parts(parts, body);
    }
    let bytes = match axum::body::to_bytes(body, 1024 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => {
            tracing::warn!(target:"hennery_events",trace_id=%trace,profile=MODERN_VERSION,reason="response_encoding","MCP response failed");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"jsonrpc":"2.0","error":{"code":-32603,"message":"internal_error"}})),
            )
                .into_response();
        }
    };
    let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) else {
        return Response::from_parts(parts, axum::body::Body::from(bytes));
    };
    if let Some(result) = value.get_mut("result").and_then(Value::as_object_mut) {
        result.insert("resultType".into(), json!("complete"));
    }
    if value.pointer("/error/code").and_then(|v| v.as_i64()) == Some(-32601) {
        parts.status = StatusCode::NOT_FOUND;
    }
    parts.headers.remove("content-length");
    tracing::debug!(target:"hennery_events",trace_id=%trace,profile=MODERN_VERSION,lifecycle="response",status=parts.status.as_u16(),rpc_error=value.pointer("/error/code").and_then(|v| v.as_i64()),"MCP response completed");
    Response::from_parts(parts, axum::body::Body::from(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Value {
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"session_get","_meta":{"io.modelcontextprotocol/protocolVersion":MODERN_VERSION,"io.modelcontextprotocol/clientCapabilities":{}}}})
    }
    fn headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in [
            ("mcp-protocol-version", MODERN_VERSION),
            ("mcp-method", "tools/call"),
            ("mcp-name", "session_get"),
            ("accept", "application/json, text/event-stream"),
        ] {
            h.insert(k, HeaderValue::from_str(v).unwrap());
        }
        h
    }
    #[test]
    fn modern_requires_matching_headers_and_capabilities_but_client_info_is_optional() {
        assert!(validate(&headers(), &request()).is_ok());
        for name in ["mcp-method", "mcp-name", "mcp-protocol-version", "accept"] {
            let mut h = headers();
            h.remove(name);
            assert!(validate(&h, &request()).is_err(), "{name}");
        }
        let mut r = request();
        r["params"]["_meta"]
            .as_object_mut()
            .unwrap()
            .remove("io.modelcontextprotocol/clientCapabilities");
        assert!(validate(&headers(), &r).is_err());
    }
    #[test]
    fn modern_rejects_mismatches_duplicates_and_accepts_encoded_name() {
        let mut h = headers();
        h.append("mcp-method", HeaderValue::from_static("tools/call"));
        assert!(validate(&h, &request()).is_err());
        let mut h = headers();
        h.insert("mcp-name", HeaderValue::from_static("=?base64?c2Vzc2lvbl9nZXQ=?="));
        assert!(validate(&h, &request()).is_ok());
        h.insert("mcp-name", HeaderValue::from_static("different"));
        assert!(validate(&h, &request()).is_err());
    }
    #[tokio::test]
    async fn unknown_versions_have_modern_negotiation_error_and_supported_versions() {
        let mut h = headers();
        h.insert("mcp-protocol-version", HeaderValue::from_static("2099-01-01"));
        let mut r = request();
        r["params"]["_meta"]["io.modelcontextprotocol/protocolVersion"] = json!("2099-01-01");
        let e = validate(&h, &r).err().unwrap();
        assert_eq!(e.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(e.into_body(), 65536).await.unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["error"]["code"], -32022);
        assert_eq!(value["error"]["data"]["supported"][0], MODERN_VERSION);
    }
    #[tokio::test]
    async fn finite_modern_responses_are_tagged_and_unknown_methods_use_404() {
        let r = finish(
            Json(json!({"jsonrpc":"2.0","id":1,"result":{"tools":[]}})).into_response(),
            Profile::Modern,
        )
        .await;
        let b = axum::body::to_bytes(r.into_body(), 65536).await.unwrap();
        let v: Value = serde_json::from_slice(&b).unwrap();
        assert_eq!(v["result"]["resultType"], "complete");
        let r = finish(
            Json(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601}})).into_response(),
            Profile::Modern,
        )
        .await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert!(matches!(
            validate(&HeaderMap::new(), &json!({"method":"initialize"})),
            Ok(Profile::Legacy)
        ));
    }
}
