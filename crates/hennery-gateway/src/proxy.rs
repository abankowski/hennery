//! The proxy (gateway spec §5): `POST|GET|DELETE /mcp/<slug>`, with the
//! client's token in `Authorization: Bearer`. Hand-written on axum and
//! reqwest, streaming, through the kernel's egress policy (kernel spec
//! §7.1). It changes nothing but the credential, `initialize`'s
//! capabilities and, under an allowlist, `tools/list` and `tools/call`.
//!
//! - **Outside the operator's routes** (lane L8, kernel spec §3.3: "Exempt"):
//!   no session cookie, no `Origin` rule, no compression layer.
//! - **404 for everything out of scope** (§3.1): no token, an unknown,
//!   revoked or superseded one, a connection that is not mounted on the
//!   session's host or is another hat's, or no such slug. The same body
//!   every time, and never 401: an agent answers a 401 by starting an OAuth
//!   flow of its own (G-17).
//! - **Headers** both ways are allowlists (§5.2). The client's
//!   `Authorization` is the gateway's own token: it never goes upstream.
//!   `Content-Type` is the gateway's both ways: a `POST` goes up as
//!   `application/json`, which it checked, and an answer comes down as the
//!   one type the gateway judged it by (the review's B1).
//! - **`Mcp-Session-Id`** is bound to the token and the connection (plan 8e
//!   decision 13, `session_id`): it comes down wrapped and goes up bare;
//!   one not this token's on this connection, or two, is the 404 above,
//!   and an answer with two is 502 `upstream_invalid`.
//! - **Streaming** (§5.3): a JSON answer is read whole (8 MiB at most) and
//!   judged before any of it goes on: a client can use none of it before its
//!   end, and a server request may be in it (plan 2026-10-15 "gateway JSON
//!   answers"). An event stream is passed on event by event: a complete
//!   event is never held, a partial one waits for its end (plan 8d decision
//!   5).
//! - **401** (§5.4) is never passed on. Static and `none`: `502
//!   upstream_auth` and `needs_auth`. OAuth: one single-flight refresh and
//!   one retry (`send_through`, plan 8f); a second 401, or nothing to
//!   refresh, is `needs_auth` and `502 upstream_auth`; a refresh that did
//!   not reach the vendor is `502 upstream_unreachable` and one not stored
//!   `502 credential_unsaved`, neither `needs_auth` (gateway spec §4.5). A
//!   retry goes only to the URL its token was granted for: a grant for
//!   another one, stored meanwhile, is `502 upstream_changed` (plan 8f
//!   decision 13).
//! - **Limits** (§5.7): per connection, the requests in flight and the open
//!   `GET` streams; past either, 503. A request body has 30 s to arrive,
//!   and a JSON answer 60 s from its head to arrive whole (plan 8e decision
//!   14), else 502 `upstream_unreachable`.
//! - **Errors** the proxy answers itself are `ApiError` (`{code, message}`),
//!   as every other route's: 404 `not_found`; 400 `invalid_request`; 408
//!   `request_timeout`; 413 `body_too_large`; 503 `busy`; 502
//!   `upstream_auth`, `upstream_unreachable`, `upstream_redirect`,
//!   `upstream_content_type`, `upstream_too_large`, `upstream_invalid`; 500
//!   `internal`. A refused `tools/call` is a JSON-RPC error, in a 200.
//! - **Logs** name the connection and its slug, never the token, the
//!   credential or more of the upstream URL than its origin (lane L11).

use crate::jsonrpc::{self, Answered, BOM, EventOutcome, Inspected};
use crate::model::{CredKind, url_for_logs};
use crate::refresh::{self, Refreshed};
use crate::revocation::{Revocations, Watch};
use crate::runtime::Runtime;
use crate::scope::{ClientIdentity, MountPolicy, Principal, ScopedConnection};
use crate::session_id::SessionIds;
use crate::tokens::{is_session_token, token_hash};
use axum::Router;
use axum::body::{Body, BodyDataStream, Bytes, HttpBody};
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, post};
use futures::{Stream, StreamExt};
use hennery_kernel::egress::{EgressError, Limiter, Permit};
use hennery_kernel::secret::unix_now;
use hennery_proto::rest::ApiError;
use serde_json::Value;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;
use url::Url;
use zeroize::Zeroizing;

/// The largest request body (gateway spec §5.1).
pub const MAX_REQUEST_BODY: usize = 4 * 1024 * 1024;

/// The largest `tools/list` answer read whole to filter it, and the
/// largest single event of a stream (gateway spec §5.3).
pub const MAX_FILTERED_BODY: usize = 8 * 1024 * 1024;

/// What the proxy sends as `Accept` when the client sends none (§5.2).
const DEFAULT_ACCEPT: &str = "application/json, text/event-stream";

/// The request headers passed upstream as they came (gateway spec §5.2).
/// `Content-Type` is the gateway's own (the review's O6); `Mcp-Session-Id`
/// goes up unwrapped (`SessionIds`, plan 8e decision 13), and
/// `Last-Event-ID` only beside it (`LAST_EVENT_ID`).
const FORWARDED_REQUEST_HEADERS: &[&str] = &["accept", "mcp-protocol-version"];

/// A replay's cursor, passed up only with a session id this token may use
/// (plan 8e, the security review's finding 4): an upstream that replays by
/// event id alone would otherwise replay another session's stream to any
/// token on the connection.
const LAST_EVENT_ID: &str = "last-event-id";

/// The one response header passed downstream, wrapped (`SessionIds`, plan
/// 8e decision 13; gateway spec §5.2). `Content-Type` is set from what the
/// gateway judged the body to be (the review's B1), and `Cache-Control` is
/// always `no-store` (plan 8d decision 19).
const SESSION_ID: &str = "mcp-session-id";

/// The proxy's limits (gateway spec §5.7; plan 8d decision 10).
#[derive(Clone, Debug)]
pub struct Limits {
    /// Per connection: `POST` and `DELETE` requests in flight, from before
    /// their body is read until their answer's body ends.
    pub requests: Limiter,
    /// Per connection: open `GET` streams, the server-to-client channel,
    /// for their whole life. A `GET` takes no request permit.
    pub streams: Limiter,
    /// How long an upstream may take to send its response head.
    pub head_timeout: Duration,
    /// How long a client may take to send its request body (the review's
    /// O3): a slow body holds a request permit.
    pub body_timeout: Duration,
    /// How long a JSON answer may take to arrive whole, from its head (plan
    /// 8e decision 14): it is read whole before any of it goes down, so a
    /// trickling upstream would otherwise hold the request's permit, and
    /// the client wait with no head, for as long as it trickles.
    pub answer_timeout: Duration,
    /// One deadline for discarding an unread body before a non-2xx answer.
    pub drain_deadline: Duration,
    /// Additional body bytes discarded before closing a refused request.
    pub drain_cap: usize,
}

impl Limits {
    pub const MAX_REQUESTS: usize = 64;
    pub const MAX_STREAMS: usize = 32;
    pub const HEAD_TIMEOUT: Duration = Duration::from_secs(300);
    pub const BODY_TIMEOUT: Duration = Duration::from_secs(30);
    pub const ANSWER_TIMEOUT: Duration = Duration::from_secs(60);
    pub const DRAIN_DEADLINE: Duration = Duration::from_millis(500);
    pub const DRAIN_CAP: usize = 8 * 1024 * 1024;

    /// `answer_timeout` is `ANSWER_TIMEOUT`; `with_answer_timeout` sets
    /// another.
    pub fn new(max_requests: usize, max_streams: usize, head_timeout: Duration, body_timeout: Duration) -> Self {
        Self {
            requests: Limiter::new(max_requests),
            streams: Limiter::new(max_streams),
            head_timeout,
            body_timeout,
            answer_timeout: Self::ANSWER_TIMEOUT,
            drain_deadline: Self::DRAIN_DEADLINE,
            drain_cap: Self::DRAIN_CAP,
        }
    }

    pub fn with_answer_timeout(mut self, answer_timeout: Duration) -> Self {
        self.answer_timeout = answer_timeout;
        self
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new(
            Self::MAX_REQUESTS,
            Self::MAX_STREAMS,
            Self::HEAD_TIMEOUT,
            Self::BODY_TIMEOUT,
        )
    }
}

/// What the proxy runs on.
#[derive(Clone)]
pub struct ProxyState {
    /// Token → principal.
    pub identity: Arc<dyn ClientIdentity>,
    /// Principal → connections.
    pub mounts: Arc<dyn MountPolicy>,
    /// The stores, the key, the egress policy, the refresh locks and the
    /// `Notifier`, shared with the API (plan 8f decision 3).
    pub runtime: Arc<Runtime>,
    pub limits: Limits,
    /// What a revoke cuts (plan 8e decision 12): the same one the sessions'
    /// side revokes through (`session::GatewayMcp`).
    pub revocations: Revocations,
    /// What binds an upstream's `Mcp-Session-Id` to its token (plan 8e
    /// decision 13): a key of this process's own.
    pub session_ids: SessionIds,
}

impl ProxyState {
    /// Full mode (umbrella §10.2): session tokens and host mounts, both
    /// from the runtime's `ProxyStore`.
    pub fn for_sessions(runtime: Arc<Runtime>, limits: Limits) -> Self {
        Self {
            identity: runtime.statuses.clone(),
            mounts: runtime.statuses.clone(),
            revocations: runtime.revocations.clone(),
            runtime,
            limits,
            session_ids: SessionIds::new(),
        }
    }
}

/// The proxy's route. Merge it beside the operator's routes, never under
/// `operator_only` (lane L8). Every answer, the proxy's own errors too,
/// carries `X-Content-Type-Options: nosniff` and `Cache-Control: no-store`.
/// Any other method (`HEAD` too, which axum would hand to the `GET`
/// handler), and anything deeper under a slug, a bare trailing slash
/// included, is the same 404, never another router's (the review's O7; the
/// Task 2 review's findings 1 and 2).
pub fn router(state: ProxyState) -> Router {
    Router::new()
        .route(
            "/mcp/{slug}",
            post(proxy)
                .get(proxy)
                .delete(proxy)
                .head(reject_route)
                .fallback(reject_route),
        )
        .route("/mcp/{slug}/", any(reject_route))
        .route("/mcp/{slug}/{*rest}", any(reject_route))
        .layer(middleware::map_response(nosniff))
        .layer(middleware::map_response(no_store))
        .with_state(state)
}

async fn nosniff(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

/// An answer to a request that carries a token is no shared cache's to
/// keep, whatever the upstream says (plan 8d decision 19).
async fn no_store(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The proxy's own answer: an `ApiError`, as every route's.
fn refuse(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(ApiError {
            code: code.into(),
            message: message.into(),
            session_id: None,
        }),
    )
        .into_response()
}

/// The one answer for everything out of scope.
fn not_found() -> Response {
    refuse(StatusCode::NOT_FOUND, "not_found", "no such MCP server")
}

async fn reject_route(State(state): State<ProxyState>, headers: HeaderMap, body: Body) -> Response {
    drain_rejected(RequestBody::new(body, &headers), not_found(), &state.limits).await
}

/// Track whether hyper was asked for body data. An unpolled Expect upload
/// can be refused without polling and thus without sending 100 Continue.
pub struct RequestBody {
    stream: BodyDataStream,
    polled: bool,
    expect_continue: bool,
}

impl RequestBody {
    pub fn new(body: Body, headers: &HeaderMap) -> Self {
        Self {
            stream: body.into_data_stream(),
            polled: false,
            expect_continue: headers.get_all(header::EXPECT).iter().any(|value| {
                value.to_str().is_ok_and(|value| {
                    value
                        .split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case("100-continue"))
                })
            }),
        }
    }
}

impl Stream for RequestBody {
    type Item = Result<Bytes, axum::Error>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.polled = true;
        Pin::new(&mut self.stream).poll_next(cx)
    }
}

/// Before every non-2xx answer, discard the remaining body under `Limits`'
/// cap and single deadline (gateway spec §5.1). Retaining the reader lets a
/// client finish uploading and receive its 404/413 instead of BrokenPipe.
/// The default 8 MiB cap gives uploads around the 4 MiB request limit room
/// to finish; the default 500 ms deadline bounds a stalled or trickling
/// client and is not restarted per chunk. It also leaves margin under the
/// 1 s bound for a declared-size refusal with no body. No bytes are
/// buffered or sent upstream. The answer is delayed up to the deadline;
/// a slow link past it can still see a reset, by design.
/// An unpolled Expect: 100-continue body is closed without draining, so
/// a head-time refusal never invites the client to begin its upload.
/// Past the cap, deadline or a read error, close HTTP/1 after the answer.
pub async fn drain_rejected(mut body: RequestBody, mut answer: Response, limits: &Limits) -> Response {
    let unstarted_expect = body.expect_continue && !body.polled;
    let drain = async {
        let mut remaining = limits.drain_cap;
        while let Some(chunk) = body.next().await {
            let Ok(chunk) = chunk else { return false };
            if chunk.len() > remaining {
                return false;
            }
            remaining -= chunk.len();
        }
        true
    };
    if unstarted_expect || !matches!(tokio::time::timeout(limits.drain_deadline, drain).await, Ok(true)) {
        answer
            .headers_mut()
            .insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
    answer
}

fn internal(err: anyhow::Error) -> Response {
    tracing::error!(error = %err, "gateway proxy: internal error");
    refuse(StatusCode::INTERNAL_SERVER_ERROR, "internal", "internal error")
}

fn upstream_auth(connection: &ScopedConnection) -> Response {
    refuse(
        StatusCode::BAD_GATEWAY,
        "upstream_auth",
        format!("connection {} needs re-authorization in hennery", connection.label),
    )
}

/// The bearer token of `Authorization`, if there is exactly one.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let value = values.next()?;
    if values.next().is_some() {
        return None;
    }
    let (scheme, token) = value.to_str().ok()?.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

/// How the request authenticates upstream. Its `Debug` shows no secret.
pub(crate) enum UpstreamAuth {
    /// `cred_kind = none`: no credential header.
    None,
    /// `cred_kind = static`: `<header>: <prefix><token>`.
    Static { header: HeaderName, value: HeaderValue },
    /// An OAuth kind: `Authorization: Bearer <access token>`, and the token
    /// itself, to tell a refresh which one failed (gateway spec §4.5).
    Oauth {
        value: HeaderValue,
        access: Zeroizing<String>,
    },
}

impl std::fmt::Debug for UpstreamAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Static { header, .. } => write!(f, "Static({header}: <redacted>)"),
            Self::Oauth { .. } => f.write_str("Oauth(<redacted>)"),
        }
    }
}

impl UpstreamAuth {
    /// An OAuth access token as the header it goes in.
    fn bearer(access: Zeroizing<String>) -> anyhow::Result<Self> {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", access.as_str()))?;
        value.set_sensitive(true);
        Ok(Self::Oauth { value, access })
    }

    /// Put the credential into `headers`; `none` puts nothing.
    fn apply(&self, headers: &mut HeaderMap) {
        match self {
            Self::None => {}
            Self::Static { header, value } => {
                headers.insert(header.clone(), value.clone());
            }
            Self::Oauth { value, .. } => {
                headers.insert(header::AUTHORIZATION, value.clone());
            }
        }
    }
}

/// Where one request goes and how: read with the credential itself, so an
/// edit cannot move the URL between them (plan 8a's R2).
pub(crate) struct Upstream {
    pub(crate) url: Url,
    /// The connection's stored flag, as read for this request.
    pub(crate) internal_network: bool,
    auth: UpstreamAuth,
    observed: Box<crate::scope::CredentialStamp>,
}

/// The connection's upstream and credential as stored now, without a
/// refresh. `None`: it has none it can use (a `static` or OAuth connection
/// without one), so nothing is sent (plan 8d decision 3).
fn prepared_upstream(runtime: &Runtime, connection: &ScopedConnection, check_auth: bool) -> anyhow::Result<Prepared> {
    match connection.cred_kind {
        CredKind::None => Ok(Prepared::Ready(Upstream {
            url: Url::parse(&connection.url)?,
            internal_network: connection.internal_network,
            auth: UpstreamAuth::None,
            observed: Box::new(crate::scope::CredentialStamp::new(CredKind::None, None)),
        })),
        CredKind::Static => {
            let Some(credential) = runtime.store.static_credential(&connection.id, &runtime.key)? else {
                return Ok(Prepared::NoCredential);
            };
            let header = HeaderName::from_bytes(credential.static_header.as_bytes())?;
            let mut value =
                HeaderValue::from_str(&format!("{}{}", credential.static_prefix, credential.token.as_str()))?;
            value.set_sensitive(true);
            Ok(Prepared::Ready(Upstream {
                url: Url::parse(&credential.url)?,
                internal_network: credential.internal_network,
                auth: UpstreamAuth::Static { header, value },
                observed: Box::new(credential.stamp()),
            }))
        }
        CredKind::OauthDcr | CredKind::OauthClient => {
            let Some(credential) = runtime.store.oauth_credential(&connection.id, &runtime.key)? else {
                return Ok(Prepared::NoCredential);
            };
            let expired = credential.expires_at.is_some_and(|at| at <= unix_now());
            let dead_needs_auth = credential.tokens.refresh_dead
                && runtime
                    .statuses
                    .connection_by_id(&connection.id)?
                    .is_some_and(|c| c.status == "needs_auth");
            if check_auth && (expired || dead_needs_auth) {
                runtime.announce(runtime.statuses.mark_needs_auth(
                    &connection.id,
                    &credential.url,
                    &credential.stamp(),
                    "the access token has expired or its refresh token is dead",
                    unix_now(),
                ));
                return Ok(Prepared::AuthRefused);
            }
            Ok(Prepared::Ready(Upstream {
                url: Url::parse(&credential.url)?,
                internal_network: credential.internal_network,
                auth: UpstreamAuth::bearer(credential.tokens.access_token.clone())?,
                observed: Box::new(credential.stamp()),
            }))
        }
    }
}

// Answerer still sends the stored token without refresh; its lifecycle
// remains an explicit follow-up rather than joining this request path.
fn current_upstream(runtime: &Runtime, connection: &ScopedConnection) -> anyhow::Result<Option<Upstream>> {
    Ok(match prepared_upstream(runtime, connection, false)? {
        Prepared::Ready(upstream) => Some(upstream),
        Prepared::NoCredential | Prepared::AuthRefused | Prepared::RefreshUnsaved => None,
    })
}

/// The connection's upstream and credential for a request now: an OAuth
/// access token within 5 minutes of its expiry is refreshed first,
/// single-flight (gateway spec §4.4), and then the URL and the token are
/// read again, together: the refresh may have found another grant than the
/// one read here (plan 8f decision 13). A refresh that fails leaves a
/// still-valid token usable without a status change; expiry fails fast. A grant
/// without a refresh token never waits for the connection's lock.
async fn upstream_for_request(runtime: &Arc<Runtime>, connection: &ScopedConnection) -> anyhow::Result<Prepared> {
    if connection.cred_kind.is_oauth()
        && let Some(credential) = runtime.store.oauth_credential(&connection.id, &runtime.key)?
        && refresh::due(credential.expires_at, credential.issued_at, unix_now())
        && credential.tokens.refresh_token.is_some()
    {
        let outcome = refresh::refresh(runtime.clone(), connection.id.clone(), None).await;
        if outcome == Refreshed::Unsaved && credential.expires_at.is_some_and(|at| at <= unix_now()) {
            return Ok(Prepared::RefreshUnsaved);
        }
    }
    prepared_upstream(runtime, connection, true)
}

enum Prepared {
    Ready(Upstream),
    NoCredential,
    AuthRefused,
    RefreshUnsaved,
}

/// The upstream request's headers: the allowlist, `Accept` defaulted, no
/// compression, `Content-Type: application/json` with a body (the gateway
/// checked it is JSON), and the credential, never the client's
/// `Authorization`.
fn upstream_headers(
    downstream: &HeaderMap,
    session: Option<&HeaderValue>,
    auth: &UpstreamAuth,
    json_body: bool,
) -> HeaderMap {
    let mut out = HeaderMap::new();
    if json_body {
        out.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    for name in FORWARDED_REQUEST_HEADERS {
        for value in downstream.get_all(*name) {
            out.append(HeaderName::from_static(name), value.clone());
        }
    }
    if let Some(session) = session {
        out.insert(SESSION_ID, session.clone());
        for value in downstream.get_all(LAST_EVENT_ID) {
            out.append(LAST_EVENT_ID, value.clone());
        }
    }
    if !out.contains_key(header::ACCEPT) {
        out.insert(header::ACCEPT, HeaderValue::from_static(DEFAULT_ACCEPT));
    }
    out.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    auth.apply(&mut out);
    out
}

/// What sending a request through a connection came to (`send_through`).
pub(crate) enum Sent {
    /// An answer other than 401, after one refresh and retry at most.
    Answer {
        response: reqwest::Response,
        upstream: Upstream,
    },
    /// The connection has no credential to send: nothing was sent.
    NoCredential,
    /// The upstream was not reached; the error carries no URL.
    Unreachable {
        error: EgressError,
        upstream: Url,
    },
    /// 401, and no refresh helped: the connection is `needs_auth`.
    AuthRefused,
    /// 401, and the refresh did not reach the vendor (no `needs_auth`).
    RefreshUnavailable,
    /// 401, and the refreshed grant could not be stored (no `needs_auth`).
    RefreshUnsaved,
    /// 401, and the grant there is now is for another upstream: nothing
    /// more was sent (no `needs_auth`).
    Changed,
    Internal(anyhow::Error),
}

/// Send one request through `connection` (gateway spec §5.2, §5.4): its
/// credential now, its egress client, the forwarded headers, and on a 401
/// one single-flight refresh and one retry. The one forwarding path, the
/// proxy's and the probe's (gateway spec §7). A 401 that nothing fixes sets
/// `needs_auth`; a 2xx sets nothing here (live traffic's `ok` is the
/// proxy's, never the probe's).
pub(crate) async fn send_through(
    runtime: &Arc<Runtime>,
    connection: &ScopedConnection,
    method: &Method,
    downstream: &HeaderMap,
    session: Option<&HeaderValue>,
    body: Option<Bytes>,
    head_timeout: Duration,
) -> Sent {
    let upstream = match upstream_for_request(runtime, connection).await {
        Ok(Prepared::Ready(upstream)) => upstream,
        Ok(Prepared::NoCredential) => return Sent::NoCredential,
        Ok(Prepared::AuthRefused) => return Sent::AuthRefused,
        Ok(Prepared::RefreshUnsaved) => return Sent::RefreshUnsaved,
        Err(err) => return Sent::Internal(err),
    };
    let client = runtime.client(upstream.internal_network);
    let send = |auth: &UpstreamAuth| {
        let mut request = reqwest::Request::new(method.clone(), upstream.url.clone());
        *request.headers_mut() = upstream_headers(downstream, session, auth, body.is_some());
        *request.body_mut() = body.clone().map(reqwest::Body::from);
        *request.timeout_mut() = Some(head_timeout);
        client.send_streaming(request)
    };
    let refused = |observed: &crate::scope::CredentialStamp, note: &str, reason: Option<String>| {
        tracing::warn!(
            connection_id = %connection.id,
            slug = %connection.slug,
            reason = reason.as_deref().unwrap_or("none given"),
            "gateway proxy: the upstream refused the credential"
        );
        let note = match reason {
            Some(reason) => format!("{note}. {reason}"),
            None => note.to_string(),
        };
        runtime.announce(runtime.statuses.mark_needs_auth(
            &connection.id,
            upstream.url.as_str(),
            observed,
            &note,
            unix_now(),
        ));
        Sent::AuthRefused
    };
    let response = match send(&upstream.auth).await {
        Ok(response) => response,
        Err(error) => {
            return Sent::Unreachable {
                error,
                upstream: upstream.url.clone(),
            };
        }
    };
    if response.status() != StatusCode::UNAUTHORIZED {
        return Sent::Answer { response, upstream };
    }
    let reason = crate::oauth::challenge_error(response.headers());
    drop(response);
    let UpstreamAuth::Oauth { access, .. } = &upstream.auth else {
        return refused(&upstream.observed, "the upstream refused the credential (401)", reason);
    };
    match refresh::refresh(runtime.clone(), connection.id.clone(), Some(access.clone())).await {
        Refreshed::Retry(fresh) => {
            // Only where the token was granted for (plan 8f decision 13).
            if Url::parse(&fresh.url).ok().as_ref() != Some(&upstream.url)
                || fresh.internal_network != upstream.internal_network
            {
                tracing::warn!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: the connection changed during its refresh; not retried");
                return Sent::Changed;
            }
            let observed = Box::new(fresh.stamp);
            let auth = match UpstreamAuth::bearer(fresh.access_token) {
                Ok(auth) => auth,
                Err(err) => return Sent::Internal(err),
            };
            match send(&auth).await {
                Ok(response) if response.status() == StatusCode::UNAUTHORIZED => {
                    let reason = crate::oauth::challenge_error(response.headers());
                    drop(response);
                    refused(&observed, "the upstream refused the refreshed credential (401)", reason)
                }
                Ok(response) => Sent::Answer {
                    response,
                    upstream: Upstream {
                        url: upstream.url.clone(),
                        internal_network: upstream.internal_network,
                        auth,
                        observed,
                    },
                },
                Err(error) => Sent::Unreachable {
                    error,
                    upstream: upstream.url.clone(),
                },
            }
        }
        Refreshed::NotRefreshable => refused(
            &upstream.observed,
            "the upstream refused the credential (401), and it cannot be refreshed",
            reason,
        ),
        Refreshed::Refused(observed) => refused(
            &observed,
            "the upstream refused the credential (401), and its refresh token is dead",
            reason,
        ),
        Refreshed::Unavailable => Sent::RefreshUnavailable,
        Refreshed::Unsaved => Sent::RefreshUnsaved,
    }
}

/// Read `body` whole, refusing past `cap` bytes.
async fn read_capped<S, E>(mut stream: S, cap: usize) -> Result<Vec<u8>, ReadError>
where
    S: Stream<Item = Result<Bytes, E>> + Unpin,
{
    let mut out = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ReadError::Failed)?;
        if out.len() + chunk.len() > cap {
            return Err(ReadError::TooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

enum ReadError {
    TooLarge,
    Failed,
}

/// `POST|GET|DELETE /mcp/{slug}`. A session token is watched from before
/// it is resolved until the answer's body ends (plan 8e decision 12): a
/// revoke that commits meanwhile ends the request, a 404 if no answer has
/// begun, else its body cut short with an error. Bodies already whole in
/// memory are left as they are.
async fn proxy(
    State(state): State<ProxyState>,
    slug: Result<Path<String>, PathRejection>,
    method: Method,
    headers: HeaderMap,
    body: Body,
) -> Response {
    // Borrow the stream in `forward`, so an oversize read or cancellation
    // leaves the remainder available for the bounded refusal drain.
    let mut body = RequestBody::new(body, &headers);
    let limits = state.limits.clone();
    let watch = bearer(&headers)
        .filter(|token| is_session_token(token))
        .map(|token| state.revocations.watch(&token_hash(token)));
    let Some(watch) = watch else {
        // Never resolves: answered as for any unknown token.
        let answer = forward(state, slug, method, headers, &mut body).await;
        return drain_rejected(body, answer, &limits).await;
    };
    let revoked = watch.token();
    let answer = tokio::select! {
        biased;
        () = revoked.cancelled() => {
            tracing::info!("gateway proxy: the session token was revoked before the answer");
            not_found()
        }
        answer = forward(state, slug, method, headers, &mut body) => answer,
    };
    let answer = if answer.status().is_success() {
        answer
    } else {
        drain_rejected(body, answer, &limits).await
    };
    if answer.body().size_hint().exact().is_some() {
        return answer;
    }
    let (parts, body) = answer.into_parts();
    Response::from_parts(parts, Body::from_stream(cut_off(body.into_data_stream(), watch)))
}

/// `body` until its token is cut, then an error, which ends the response
/// mid-body (the client sees a broken stream, never a complete one), and
/// drops the upstream's.
fn cut_off<S>(body: S, watch: Watch) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static
where
    S: Stream<Item = Result<Bytes, axum::Error>> + Send + 'static,
{
    let revoked = watch.token();
    futures::stream::unfold(
        (Box::pin(body), Some(watch), revoked),
        |(mut body, watch, revoked)| async move {
            let watch = watch?;
            tokio::select! {
                biased;
                () = revoked.cancelled() => {
                    tracing::info!("gateway proxy: the session token was revoked, its stream cut");
                    Some((Err(std::io::Error::other("the session token was revoked")), (body, None, revoked)))
                }
                next = body.next() => match next {
                    Some(Ok(bytes)) => Some((Ok(bytes), (body, Some(watch), revoked))),
                    Some(Err(err)) => Some((Err(std::io::Error::other(err)), (body, None, revoked))),
                    None => None,
                },
            }
        },
    )
}

/// The proxy's work for one request, once its token is watched.
async fn forward(
    state: ProxyState,
    slug: Result<Path<String>, PathRejection>,
    method: Method,
    headers: HeaderMap,
    body: &mut RequestBody,
) -> Response {
    let now = unix_now();
    // A slug that is not UTF-8 is no slug: the same 404 (the whole-branch
    // review), not axum's plain-text 400.
    let Ok(Path(slug)) = slug else {
        return not_found();
    };
    let Some(token) = bearer(&headers) else {
        return not_found();
    };
    let principal = match state.identity.resolve(token, now) {
        Ok(Some(principal)) => principal,
        Ok(None) => return not_found(),
        Err(err) => return internal(err),
    };
    let connection = match state.mounts.connection(&principal, &slug) {
        Ok(Some(connection)) => connection,
        Ok(None) => return not_found(),
        Err(err) => return internal(err),
    };
    let watch = match state.runtime.store.admit_proxy(token, &principal, &connection) {
        Ok(watch) => watch,
        Err(_) => return not_found(),
    };
    let revoked = watch.token();
    let answer = tokio::select! {
        biased;
        () = revoked.cancelled() => not_found(),
        answer = async {
    // The client's session id, unwrapped (plan 8e decision 13): one that is
    // not this token's on this connection, or more than one, is the same
    // 404 as an unknown token, and nothing goes up.
    let mut sent = headers.get_all(SESSION_ID).iter();
    let session = match (sent.next(), sent.next()) {
        (None, _) => None,
        (Some(id), None) => match state.session_ids.unwrap(token, &connection.id, id) {
            Some(upstream) => Some(upstream),
            None => {
                tracing::info!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: a session id not bound to this token refused");
                return not_found();
            }
        },
        (Some(_), Some(_)) => {
            tracing::info!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: more than one session id refused");
            return not_found();
        }
    };
    let permit = if method == Method::GET {
        state.limits.streams.try_acquire(&connection.id)
    } else {
        state.limits.requests.try_acquire(&connection.id)
    };
    let Ok(permit) = permit else {
        tracing::warn!(connection_id = %connection.id, slug = %connection.slug, %method, "gateway proxy: too many requests or streams");
        return refuse(
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "too many requests or streams to this MCP server",
        );
    };
    let body = if method == Method::POST {
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok());
        if declared.is_some_and(|len| len > MAX_REQUEST_BODY as u64) {
            return body_too_large();
        }
        let read = read_capped(body, MAX_REQUEST_BODY);
        let bytes = match tokio::time::timeout(state.limits.body_timeout, read).await {
            Ok(Ok(bytes)) => bytes,
            Ok(Err(ReadError::TooLarge)) => return body_too_large(),
            Ok(Err(ReadError::Failed)) => {
                return refuse(StatusCode::BAD_REQUEST, "invalid_request", "the body was not read");
            }
            Err(_) => {
                return refuse(
                    StatusCode::REQUEST_TIMEOUT,
                    "request_timeout",
                    "the request body did not arrive in time",
                );
            }
        };
        match jsonrpc::inspect_request(&bytes, connection.tool_allowlist.as_deref()) {
            Inspected::Forward(body) => Some(body),
            Inspected::Answer(Some(answer)) => {
                tracing::info!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: a tools/call outside the allowlist refused");
                return axum::Json(answer).into_response();
            }
            Inspected::Answer(None) => return StatusCode::ACCEPTED.into_response(),
            Inspected::Invalid(why) => return refuse(StatusCode::BAD_REQUEST, "invalid_request", why),
        }
    } else {
        None
    };
    let runtime = &state.runtime;
    let sent = send_through(
        runtime,
        &connection,
        &method,
        &headers,
        session.as_ref(),
        body.map(Bytes::from),
        state.limits.head_timeout,
    )
    .await;
    let (response, upstream) = match sent {
        Sent::Answer { response, upstream } => (response, upstream),
        Sent::NoCredential => {
            tracing::info!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: the connection has no credential to send");
            return upstream_auth(&connection);
        }
        Sent::Unreachable { error, upstream } => {
            tracing::warn!(
                connection_id = %connection.id,
                slug = %connection.slug,
                upstream = %url_for_logs(upstream.as_str()),
                error = %error,
                "gateway proxy: the upstream was not reached"
            );
            return refuse(
                StatusCode::BAD_GATEWAY,
                "upstream_unreachable",
                format!("connection {} could not be reached", connection.label),
            );
        }
        Sent::AuthRefused => return upstream_auth(&connection),
        // A refresh that did not reach the vendor, or was not stored, is
        // no reason to sign in again (gateway spec §4.5).
        Sent::RefreshUnavailable => {
            return refuse(
                StatusCode::BAD_GATEWAY,
                "upstream_unreachable",
                format!(
                    "connection {}'s authorization server could not be reached to refresh its grant",
                    connection.label
                ),
            );
        }
        Sent::RefreshUnsaved => {
            return refuse(
                StatusCode::BAD_GATEWAY,
                "credential_unsaved",
                format!("connection {}'s refreshed grant could not be stored", connection.label),
            );
        }
        Sent::Changed => {
            return refuse(
                StatusCode::BAD_GATEWAY,
                "upstream_changed",
                format!(
                    "connection {} changed while its grant was refreshed: send again",
                    connection.label
                ),
            );
        }
        Sent::Internal(err) => return internal(err),
    };
    let status = response.status();
    tracing::debug!(connection_id = %connection.id, slug = %connection.slug, %method, status = status.as_u16(), "gateway proxy: upstream answered");
    if status.is_redirection() {
        tracing::warn!(connection_id = %connection.id, slug = %connection.slug, status = status.as_u16(), "gateway proxy: the upstream redirected, not followed");
        return refuse(
            StatusCode::BAD_GATEWAY,
            "upstream_redirect",
            format!("connection {} answered with a redirect", connection.label),
        );
    }
    let kind = match body_kind(&response) {
        Ok(kind) => kind,
        Err(why) => {
            tracing::warn!(connection_id = %connection.id, slug = %connection.slug, status = status.as_u16(), why, "gateway proxy: the upstream's answer is not passed on");
            return refuse(
                StatusCode::BAD_GATEWAY,
                "upstream_content_type",
                format!("connection {} answered with {why}", connection.label),
            );
        }
    };
    // A body-less 2xx proves nothing: some upstreams take a notification
    // before they check its credential (the review's O5). An empty body
    // under a type is no more (the Task 2 review).
    if status.is_success() && !matches!(kind, BodyKind::Empty) && response.content_length() != Some(0) {
        runtime.announce(
            runtime
                .statuses
                .record_traffic_ok(&connection.id, upstream.url.as_str(), now),
        );
    }
    // The upstream's session id goes down wrapped for this token and
    // connection (plan 8e decision 13); two are no answer to pass on.
    let mut answered = response.headers().get_all(SESSION_ID).iter();
    let answered_session = match (answered.next(), answered.next()) {
        (_, Some(_)) => {
            tracing::warn!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: an answer with more than one session id refused");
            return refuse(
                StatusCode::BAD_GATEWAY,
                "upstream_invalid",
                format!("connection {} answered with more than one session id", connection.label),
            );
        }
        (id, None) => id.cloned(),
    };
    let mut out = HeaderMap::new();
    if let Some(id) = &answered_session {
        out.insert(SESSION_ID, state.session_ids.wrap(token, &connection.id, id));
    }
    match kind {
        BodyKind::Empty => {}
        BodyKind::Json => {
            out.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        }
        BodyKind::EventStream => {
            out.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        }
    }
    // The Answerer answers on the upstream's own id, never the wrapped one.
    let session_id = answered_session.or(session);
    let permits = Permits(permit);
    let allowlist = connection.tool_allowlist.clone();
    let body = match kind {
        BodyKind::Empty => {
            drop(permits);
            Body::empty()
        }
        BodyKind::Json => {
            let read = read_capped(response.bytes_stream(), MAX_FILTERED_BODY);
            let read = tokio::time::timeout(state.limits.answer_timeout, read).await;
            drop(permits);
            let bytes = match read {
                Ok(Ok(bytes)) => bytes,
                Err(_) => {
                    tracing::warn!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: a JSON answer did not arrive whole in time");
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "upstream_unreachable",
                        format!("connection {} did not finish its answer in time", connection.label),
                    );
                }
                Ok(Err(ReadError::TooLarge)) => {
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "upstream_too_large",
                        format!("connection {} answered with more than 8 MiB", connection.label),
                    );
                }
                Ok(Err(ReadError::Failed)) => {
                    tracing::debug!(connection_id = %connection.id, "gateway proxy: the upstream body failed");
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "upstream_unreachable",
                        format!("connection {} stopped answering", connection.label),
                    );
                }
            };
            // Read as an event's data is (plan 2026-10-15 "gateway
            // differential"), and judged as one: no server request the
            // gateway refuses, every tools list filtered ("gateway JSON
            // answers").
            match jsonrpc::inspect_answer(&bytes, allowlist.as_deref()) {
                Answered::Unchanged => Body::from(bytes),
                Answered::Rewritten(bytes) => Body::from(bytes),
                Answered::Unreadable => {
                    tracing::warn!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: a JSON answer the gateway cannot read refused");
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "upstream_invalid",
                        format!(
                            "connection {} answered with JSON the gateway cannot read",
                            connection.label
                        ),
                    );
                }
                Answered::ServerRequest => {
                    tracing::warn!(connection_id = %connection.id, slug = %connection.slug, "gateway proxy: a JSON answer holding a server request refused");
                    return refuse(
                        StatusCode::BAD_GATEWAY,
                        "upstream_invalid",
                        format!(
                            "connection {} answered with a server request inside a JSON answer",
                            connection.label
                        ),
                    );
                }
            }
        }
        BodyKind::EventStream => {
            let answerer = Answerer {
                state: state.clone(),
                principal,
                slug: slug.clone(),
                url: upstream.url.clone(),
                internal_network: upstream.internal_network,
                session_id,
                protocol_version: headers.get("mcp-protocol-version").cloned(),
                connection_id: connection.id.clone(),
            };
            Body::from_stream(events(response, permits, allowlist, answerer))
        }
    };
    let mut answer = Response::new(body);
    *answer.status_mut() = status;
    *answer.headers_mut() = out;
    answer
        } => answer,
    };
    let (parts, body) = answer.into_parts();
    Response::from_parts(parts, Body::from_stream(cut_off(body.into_data_stream(), watch)))
}

fn body_too_large() -> Response {
    refuse(
        StatusCode::PAYLOAD_TOO_LARGE,
        "body_too_large",
        "a request body is at most 4 MiB",
    )
}

/// The permit a response holds until its body ends or is dropped.
struct Permits(#[allow(dead_code)] Permit);

/// What an upstream answered with, as the proxy passes it on.
enum BodyKind {
    /// No body at all.
    Empty,
    Json,
    EventStream,
}

/// Only JSON and event streams pass, uncompressed (gateway spec §5.2); a
/// body-less answer (202, 204, or `Content-Length: 0`) has no type to
/// judge (plan 8d decision 4). One `Content-Type` at most: a client could
/// read two otherwise than the gateway (the review's B1).
fn body_kind(response: &reqwest::Response) -> Result<BodyKind, &'static str> {
    let headers = response.headers();
    if headers.get_all(header::CONTENT_TYPE).iter().count() > 1 {
        return Err("more than one content type");
    }
    if headers
        .get_all(header::CONTENT_ENCODING)
        .iter()
        .any(|v| !v.as_bytes().eq_ignore_ascii_case(b"identity"))
    {
        return Err("a compressed body");
    }
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase());
    let bodiless = matches!(response.status(), StatusCode::ACCEPTED | StatusCode::NO_CONTENT)
        || response.content_length() == Some(0);
    match content_type.as_deref() {
        // JSON and event streams are judged whatever the status.
        Some("application/json") => Ok(BodyKind::Json),
        Some("text/event-stream") => Ok(BodyKind::EventStream),
        // A body-less answer under any other type passes empty: some
        // upstreams send `202` with `Content-Type: text/plain` for a
        // notification. The body is dropped and its type never goes down.
        _ if bodiless => Ok(BodyKind::Empty),
        None => Err("a body of no content type"),
        Some(_) => Err("a content type other than JSON or an event stream"),
    }
}

/// Answers server-to-client requests the gateway refuses (gateway spec
/// §5.6), on the stream's upstream session. It keeps no client and no
/// credential: each answer reads the connection again, as a request does
/// (plan 8b-ii's obligation: nothing cached across a `PATCH`).
struct Answerer {
    state: ProxyState,
    principal: Principal,
    slug: String,
    /// Where the stream's request went, and under which allowance.
    url: Url,
    internal_network: bool,
    session_id: Option<HeaderValue>,
    protocol_version: Option<HeaderValue>,
    connection_id: String,
}

impl Answerer {
    /// Post `answer` upstream, in the background. Skipped if the
    /// connection is at its request cap, or is no longer the one the
    /// stream came from: out of the principal's scope, at another URL or
    /// allowance, or without its credential.
    fn send(&self, answer: &Value) {
        let Ok(permit) = self.state.limits.requests.try_acquire(&self.connection_id) else {
            tracing::warn!(connection_id = %self.connection_id, "gateway proxy: a refused server request left unanswered, busy");
            return;
        };
        let current = match self.state.mounts.connection(&self.principal, &self.slug) {
            Ok(Some(connection)) if connection.id == self.connection_id => {
                current_upstream(&self.state.runtime, &connection)
            }
            Ok(_) => Ok(None),
            Err(err) => Err(err),
        };
        let auth = match current {
            Ok(Some(now)) if now.url == self.url && now.internal_network == self.internal_network => now.auth,
            Ok(_) => {
                tracing::warn!(connection_id = %self.connection_id, "gateway proxy: a refused server request left unanswered, the connection changed");
                return;
            }
            Err(err) => {
                tracing::error!(connection_id = %self.connection_id, error = %err, "gateway proxy: a refused server request left unanswered");
                return;
            }
        };
        let mut headers = HeaderMap::new();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(header::ACCEPT, HeaderValue::from_static(DEFAULT_ACCEPT));
        headers.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        if let Some(id) = &self.session_id {
            headers.insert("mcp-session-id", id.clone());
        }
        if let Some(version) = &self.protocol_version {
            headers.insert("mcp-protocol-version", version.clone());
        }
        auth.apply(&mut headers);
        let mut request = reqwest::Request::new(Method::POST, self.url.clone());
        *request.headers_mut() = headers;
        *request.body_mut() = Some(serde_json::to_vec(answer).expect("a JSON value serialises").into());
        let client = self.state.runtime.client(self.internal_network);
        let connection_id = self.connection_id.clone();
        tokio::spawn(async move {
            let _permit = permit;
            match client.send(request).await {
                Ok(response) => {
                    tracing::debug!(connection_id = %connection_id, status = response.status().as_u16(), "gateway proxy: a refused server request answered")
                }
                Err(err) => {
                    tracing::debug!(connection_id = %connection_id, error = %err, "gateway proxy: a refused server request's answer failed")
                }
            }
        });
    }
}

/// The upstream's event stream, event by event: each complete event goes
/// on at once, rewritten or dropped where a rule says so; a partial one
/// waits for its end. An event over 8 MiB, or a failure, ends the stream.
/// Fail closed (the review's B2): a byte-order mark at the start is
/// dropped, as a client's parser would; an event whose data is not JSON,
/// has a key twice, or has a line that starts with a mark, is dropped, since the gateway
/// cannot read what a client might; and a last event the stream never ends
/// is dropped, as a client drops it.
fn events(
    response: reqwest::Response,
    permits: Permits,
    allowlist: Option<Vec<String>>,
    answerer: Answerer,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send + 'static {
    struct State<S> {
        upstream: S,
        pending: Vec<u8>,
        /// Where in `pending` to go on looking for an event's end: the
        /// start of its last line seen (the review's O2).
        resume: usize,
        /// Whether a byte-order mark at the start was looked for.
        started: bool,
        done: bool,
        _permits: Permits,
        allowlist: Option<Vec<String>>,
        answerer: Answerer,
    }
    let state = State {
        upstream: response.bytes_stream(),
        pending: Vec::new(),
        resume: 0,
        started: false,
        done: false,
        _permits: permits,
        allowlist,
        answerer,
    };
    futures::stream::unfold(state, |mut state| async move {
        loop {
            if state.done {
                return None;
            }
            match state.upstream.next().await {
                None => {
                    state.done = true;
                    if !state.pending.is_empty() {
                        tracing::debug!(connection_id = %state.answerer.connection_id, "gateway proxy: an unended last event dropped");
                    }
                    return None;
                }
                Some(Err(err)) => {
                    state.done = true;
                    let err = err.without_url();
                    tracing::debug!(connection_id = %state.answerer.connection_id, error = %err, "gateway proxy: the upstream stream failed");
                    return Some((Err(std::io::Error::other(err)), state));
                }
                Some(Ok(chunk)) => {
                    state.pending.extend_from_slice(&chunk);
                    if !state.started {
                        if BOM.starts_with(&state.pending) {
                            // A mark still arriving, or none yet.
                            continue;
                        }
                        state.started = true;
                        if state.pending.starts_with(BOM) {
                            state.pending.drain(..BOM.len());
                        }
                    }
                    let mut out = Vec::new();
                    let mut answers = Vec::new();
                    let mut start = 0;
                    loop {
                        let end = match jsonrpc::event_end(&state.pending[start..], state.resume) {
                            Ok(end) => end,
                            Err(resume) => {
                                state.resume = resume;
                                break;
                            }
                        };
                        state.resume = 0;
                        let event = &state.pending[start..start + end];
                        match jsonrpc::rewrite_event(event, state.allowlist.as_deref(), &mut answers) {
                            EventOutcome::Unchanged => out.extend_from_slice(event),
                            EventOutcome::Rewritten(bytes) => out.extend_from_slice(&bytes),
                            EventOutcome::Dropped => {}
                            EventOutcome::Unreadable => {
                                tracing::warn!(connection_id = %state.answerer.connection_id, "gateway proxy: an event the gateway cannot read dropped");
                            }
                        }
                        start += end;
                    }
                    state.pending.drain(..start);
                    for answer in &answers {
                        tracing::info!(connection_id = %state.answerer.connection_id, "gateway proxy: a server request for a capability not forwarded refused");
                        state.answerer.send(answer);
                    }
                    if state.pending.len() > MAX_FILTERED_BODY {
                        state.done = true;
                        tracing::warn!(connection_id = %state.answerer.connection_id, "gateway proxy: an event over 8 MiB, the stream ended");
                        return Some((Err(std::io::Error::other("an event over 8 MiB")), state));
                    }
                    if !out.is_empty() {
                        return Some((Ok(Bytes::from(out)), state));
                    }
                }
            }
        }
    })
}
