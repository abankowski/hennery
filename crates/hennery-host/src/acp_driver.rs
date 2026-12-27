//! Version boundary for the session actor. Actor-facing catalogue types stay
//! stable while v2 wire notifications remain verbatim for persisted projections.
use crate::limit_stop::{LimitStop, Stop};
use agent_client_protocol::{
    Agent, ConnectionTo, Error, JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, PreparedRequest, UntypedMessage,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    future::Future,
    marker::PhantomData,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicU16, Ordering},
    },
};
use tokio::sync::oneshot;

struct Completion {
    reply: oneshot::Sender<agent_client_protocol::Result<Value>>,
    started: bool,
    carried: CarriedUsage,
}

#[derive(Default)]
struct CarriedUsage {
    seen: bool,
    incomplete: bool,
    usage: Option<Box<hennery_proto::usage::TurnUsage>>,
}
impl CarriedUsage {
    fn add(&mut self, update: &Value) {
        self.seen = true;
        let response = json!({"stopReason":"end_turn","usage":update.get("usage"),"_meta":update.get("_meta")});
        let usage = serde_json::from_value(response)
            .ok()
            .and_then(|r| crate::usage::from_response(&r, crate::profile::Profile::Claude));
        let Some(next) = usage else {
            self.incomplete = true;
            return;
        };
        if let Some(total) = &mut self.usage {
            if !total.tokens.add(&next.tokens) {
                self.incomplete = true;
            }
            if total.models.is_empty() || next.models.is_empty() {
                total.models.clear();
            } else {
                for model in next.models {
                    if let Some(old) = total.models.iter_mut().find(|old| old.model == model.model) {
                        if !old.tokens.add(&model.tokens) {
                            self.incomplete = true;
                        }
                    } else {
                        total.models.push(model);
                    }
                }
                if total.models.len() > 32 {
                    total.models.clear();
                }
            }
        } else {
            self.usage = Some(next);
        }
    }
    fn finish(mut self, update: &Value) -> Value {
        let mut result = json!({"stopReason":update["stopReason"].as_str().unwrap_or("end_turn"),"usage":update.get("usage"),"_meta":update.get("_meta")});
        if !self.seen {
            // A `usage` that is there but does not parse would reach the
            // actor as none (the schema's `DefaultOnError`), and the quota
            // would then stand in for it: it stays unknown instead.
            if result
                .get("usage")
                .is_some_and(|usage| !usage.is_null() && crate::usage::standard(usage).is_none())
            {
                without_counts(&mut result);
            }
            return result;
        }
        self.add(update);
        if self.incomplete {
            result["usage"] = Value::Null;
            without_counts(&mut result);
            return result;
        }
        if let Some(usage) = self.usage {
            result["usage"] = token_wire(&usage.tokens, false);
            let mut meta = update
                .get("_meta")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or(json!({}));
            if !meta["quota"].is_object() {
                meta["quota"] = json!({});
            }
            meta["quota"]["token_count"] = token_wire(&usage.tokens, true);
            meta["quota"]["model_usage"] = json!(
                usage
                    .models
                    .iter()
                    .map(|m| json!({"model":m.model,"token_count":token_wire(&m.tokens,true)}))
                    .collect::<Vec<_>>()
            );
            result["_meta"] = meta;
        }
        result
    }
}
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}
/// Drop the quota's counts, and nothing else of `_meta`: with no `usage`
/// beside them, the last segment's counts would be read as the turn's.
fn without_counts(result: &mut Value) {
    if let Some(quota) = result.pointer_mut("/_meta/quota").and_then(Value::as_object_mut) {
        quota.remove("token_count");
        quota.remove("model_usage");
    }
}
fn token_wire(tokens: &hennery_proto::usage::TokenUsage, quota: bool) -> Value {
    let mut value = json!({"inputTokens":tokens.input_tokens,"outputTokens":tokens.output_tokens,"totalTokens":tokens.total_tokens});
    if let Some(n) = tokens.cache_read_tokens {
        value[if quota { "cachedInputTokens" } else { "cachedReadTokens" }] = json!(n);
    }
    if let Some(n) = tokens.cache_write_tokens {
        value["cachedWriteTokens"] = json!(n);
    }
    value
}

#[derive(Default)]
struct Lifecycle {
    pending: BTreeMap<String, Completion>,
    deliveries: BTreeMap<String, usize>,
    /// An idle kept while a steered message is unanswered, with what `limit`
    /// said at that idle.
    idle: BTreeMap<String, (Value, Option<Stop>)>,
    /// The root session's usage limit, and what it said when the turn ended:
    /// updates after that end belong to no turn.
    limit: LimitStop,
    ended_by_limit: Option<Stop>,
}

/// A locally verified reason to restart the adapter with v1, before creating
/// or resuming any session. The actor owns process teardown and replacement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetryV1 {
    VersionUnsupported,
    SteeringUnavailable,
}

impl RetryV1 {
    pub fn reason(self) -> &'static str {
        match self {
            Self::VersionUnsupported => "adapter explicitly supports ACP v1 but not v2",
            Self::SteeringUnavailable => {
                "this managed adapter does not advertise its existing steering feature over ACP v2; choose ACP v1 or v2/v1 to preserve steering"
            }
        }
    }
    pub fn error_code(self) -> &'static str {
        match self {
            Self::VersionUnsupported => "acp_v2_unsupported",
            Self::SteeringUnavailable => "acp_v2_feature_gap",
        }
    }
}

#[derive(Clone)]
pub(crate) struct Driver {
    conn: ConnectionTo<Agent>,
    version: Arc<AtomicU16>,
    prefer_v2: bool,
    allow_v1: bool,
    require_steering: bool,
    native_steering: Arc<std::sync::atomic::AtomicBool>,
    retry_v1: Arc<Mutex<Option<RetryV1>>>,
    fallback: Arc<Mutex<Option<String>>>,
    lifecycle: Arc<Mutex<Lifecycle>>,
    root_session: Arc<Mutex<Option<String>>>,
    /// The adapter advertised `quota` in `initialize` (ACP unstable
    /// `quota/status`), and `auth.status` (`auth/status`).
    quota_advertised: Arc<std::sync::atomic::AtomicBool>,
    auth_status_advertised: Arc<std::sync::atomic::AtomicBool>,
    /// The adapter is Grok Build (`_meta.grokShell` in `initialize`): its
    /// plan usage is read from `_x.ai/billing` (redesign 2026-12 §9.1).
    billing_advertised: Arc<std::sync::atomic::AtomicBool>,
}

impl Driver {
    pub fn new(conn: ConnectionTo<Agent>, prefer_v2: bool, allow_v1: bool) -> Self {
        Self {
            conn,
            version: Arc::new(AtomicU16::new(1)),
            prefer_v2,
            allow_v1,
            require_steering: false,
            native_steering: Arc::default(),
            retry_v1: Arc::default(),
            fallback: Arc::new(Mutex::new(None)),
            lifecycle: Arc::default(),
            root_session: Arc::default(),
            quota_advertised: Arc::default(),
            auth_status_advertised: Arc::default(),
            billing_advertised: Arc::default(),
        }
    }

    /// Whether the adapter answers Grok's `_x.ai/billing` (stage 4b).
    pub fn billing_advertised(&self) -> bool {
        self.billing_advertised.load(Ordering::SeqCst)
    }

    /// Whether the adapter advertised `quota/status` and `auth/status`
    /// (redesign 2026-12 §11.8); false before `initialize` is answered.
    pub fn quota_advertised(&self) -> (bool, bool) {
        (
            self.quota_advertised.load(Ordering::SeqCst),
            self.auth_status_advertised.load(Ordering::SeqCst),
        )
    }

    /// Managed profiles retain their existing steering feature across protocol
    /// selection. An accepted v2 handshake alone is not proof of feature parity.
    pub fn with_steering_required(mut self, required: bool) -> Self {
        self.require_steering = required;
        self
    }

    pub fn native_steering(&self) -> bool {
        self.native_steering.load(Ordering::SeqCst)
    }

    pub fn begin_native_delivery(&self, session: &str) -> Option<NativeDelivery> {
        let mut lifecycle = self.lifecycle.lock().expect("lifecycle lock");
        if !lifecycle.pending.contains_key(session) {
            return None;
        }
        *lifecycle.deliveries.entry(session.into()).or_default() += 1;
        Some(NativeDelivery {
            driver: self.clone(),
            session: session.into(),
            finished: false,
        })
    }

    pub fn retry_v1(&self) -> Option<RetryV1> {
        *self.retry_v1.lock().expect("retry cause lock")
    }

    pub fn closed(&self) {
        let pending = std::mem::take(&mut self.lifecycle.lock().expect("lifecycle lock").pending);
        for completion in pending.into_values() {
            let _ = completion.reply.send(Err(
                Error::internal_error().data("ACP transport closed before foreground completion")
            ));
        }
    }

    pub fn root_session(&self) -> Option<String> {
        self.root_session.lock().expect("root session lock").clone()
    }

    /// The usage limit that ended the turn just completed, as its error.
    pub fn limit_stop(&self) -> Option<String> {
        let lifecycle = self.lifecycle.lock().expect("lifecycle lock");
        lifecycle.ended_by_limit.as_ref().map(|stop| stop.error.clone())
    }

    /// The turn just completed was recorded as ended by its limit.
    pub fn confirm_limit(&self) {
        let mut lifecycle = self.lifecycle.lock().expect("lifecycle lock");
        if let Some(stop) = lifecycle.ended_by_limit.clone() {
            lifecycle.limit.confirm(stop);
        }
    }

    pub fn version(&self) -> u16 {
        self.version.load(Ordering::SeqCst)
    }
    pub fn fallback(&self) -> Option<String> {
        self.fallback.lock().expect("fallback lock").clone()
    }

    /// Called after the notification was queued to the actor: its final update
    /// must be emitted before the actor reports completion of a submitted turn.
    pub fn observe(&self, payload: &Value) {
        if self.version() != 2 {
            return;
        }
        let Some(session) = payload["sessionId"].as_str() else {
            return;
        };
        let update = &payload["update"];
        let root = self.root_session().as_deref() == Some(session);
        if update["sessionUpdate"] != "state_update" {
            if root {
                self.lifecycle.lock().expect("lifecycle lock").limit.observe(update);
            }
            return;
        }
        let mut lifecycle = self.lifecycle.lock().expect("lifecycle lock");
        if matches!(update["state"].as_str(), Some("running" | "requires_action")) {
            let previous = lifecycle.idle.remove(session);
            if let Some(completion) = lifecycle.pending.get_mut(session) {
                if let Some((previous, _)) = previous {
                    completion.carried.add(&previous["update"]);
                }
                completion.started = true;
            }
            return;
        }
        if update["state"] != "idle" {
            return;
        }
        let limit = lifecycle.limit.stop().filter(|_| root);
        if lifecycle.deliveries.get(session).copied().unwrap_or(0) > 0 {
            if !lifecycle.idle.contains_key(session) || update.get("stopReason").is_some() {
                lifecycle.idle.insert(session.into(), (payload.clone(), limit));
            }
            return;
        }
        self.complete(lifecycle, session, update, limit);
    }

    /// The idle that ends the session's submitted turn, and the limit that did.
    /// Under the caller's lock, so no delivery begins in between.
    fn complete(&self, mut lifecycle: MutexGuard<'_, Lifecycle>, session: &str, update: &Value, limit: Option<Stop>) {
        let reason = update.get("stopReason").and_then(Value::as_str);
        if !lifecycle.pending.get(session).is_some_and(|p| p.started) {
            return;
        }
        let completion = lifecycle.pending.remove(session);
        if self.root_session().as_deref() == Some(session) {
            lifecycle.ended_by_limit = limit;
        }
        drop(lifecycle);
        if let Some(completion) = completion {
            let reason = reason.unwrap_or("end_turn");
            let result = if reason == "error" {
                let error = update["error"].clone();
                Err(serde_json::from_value(error.clone()).unwrap_or_else(|_| Error::internal_error().data(error)))
            } else {
                Ok(completion.carried.finish(update))
            };
            let _ = completion.reply.send(result);
        }
    }

    pub fn prepare_request(&self, request: UntypedMessage) -> PreparedRequest<Value> {
        self.conn.prepare_request(request)
    }

    pub fn send_notification<N: JsonRpcNotification>(&self, notification: N) -> agent_client_protocol::Result<()> {
        self.conn.send_notification(notification.to_untyped_message()?)
    }

    pub fn send_request<R: JsonRpcRequest>(&self, request: R) -> Request<R::Response> {
        Request {
            driver: self.clone(),
            request: request.to_untyped_message(),
            _response: PhantomData,
        }
    }
}

/// A delivery owns its lifecycle fence even if registering the callback fails.
pub(crate) struct NativeDelivery {
    driver: Driver,
    session: String,
    finished: bool,
}
impl NativeDelivery {
    pub fn finish(mut self, accepted: bool) {
        self.release(accepted);
    }
    fn release(&mut self, accepted: bool) {
        if self.finished {
            return;
        }
        self.finished = true;
        let mut lifecycle = self.driver.lifecycle.lock().expect("lifecycle lock");
        let count = lifecycle.deliveries.get_mut(&self.session).expect("owned delivery");
        *count -= 1;
        let remaining = *count;
        let idle = if accepted || remaining == 0 {
            lifecycle.idle.remove(&self.session)
        } else {
            None
        };
        if accepted && let Some((idle, _)) = idle.as_ref() {
            // Its SDK echo precedes the next running snapshot. Do not finish
            // on the boundary of the old turn that preceded that echo.
            if let Some(completion) = lifecycle.pending.get_mut(&self.session) {
                completion.started = false;
                completion.carried.add(&idle["update"]);
            }
        }
        if remaining > 0 {
            return;
        }
        lifecycle.deliveries.remove(&self.session);
        if !accepted && let Some((idle, limit)) = idle {
            self.driver.complete(lifecycle, &self.session, &idle["update"], limit);
        }
    }
}
impl Drop for NativeDelivery {
    fn drop(&mut self) {
        self.release(false);
    }
}

/// The Claude adapter releases whose native ACP v2 steering was verified by
/// hand (`docs/runtime-acceptance.md`). They do not advertise `_meta.steering`,
/// so the host recognises them by exact package name and version. The pins CI
/// and the pin-bump bot read the same file through `packaging/steering_pin.py`.
#[derive(serde::Deserialize)]
struct NativeSteering {
    package: String,
    versions: Vec<String>,
}

static NATIVE_STEERING: LazyLock<NativeSteering> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../native-steering.json")).expect("native-steering.json lists verified releases")
});

fn native_claude(response: &Value) -> bool {
    // Expand the list only after testing the native delivery contract on that release.
    let verified = &*NATIVE_STEERING;
    response.pointer("/info/name").and_then(Value::as_str) == Some(verified.package.as_str())
        && response
            .pointer("/info/version")
            .and_then(Value::as_str)
            .is_some_and(|version| verified.versions.iter().any(|known| known == version))
        && response.pointer("/_meta/steering/supported").and_then(Value::as_bool) != Some(true)
}

pub(crate) struct Request<T> {
    driver: Driver,
    request: agent_client_protocol::Result<UntypedMessage>,
    _response: PhantomData<T>,
}

impl<T: JsonRpcResponse> Request<T> {
    pub fn block_task(self) -> std::pin::Pin<Box<dyn Future<Output = agent_client_protocol::Result<T>> + Send>> {
        let driver = self.driver;
        let request = match self.request {
            Ok(request) => request,
            Err(error) => return Box::pin(std::future::ready(Err(error))),
        };
        let original_method = request.method.clone();
        if original_method == "initialize" {
            return Box::pin(async move {
                let init = driver.initialize(request.params).await?;
                T::from_json(&original_method, init)
            });
        }
        let version = driver.version();
        let request = match wire_request(request, version) {
            Ok(request) => request,
            Err(error) => return Box::pin(std::future::ready(Err(error))),
        };
        let session = request
            .params
            .get("sessionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if original_method == "session/load" {
            *driver.root_session.lock().expect("root session lock") = session.clone();
        }
        let done = if version == 2 && original_method == "session/prompt" {
            let Some(session) = session.clone() else {
                return Box::pin(std::future::ready(Err(Error::invalid_params())));
            };
            let (tx, rx) = oneshot::channel();
            let mut lifecycle = driver.lifecycle.lock().expect("lifecycle lock");
            if lifecycle.pending.contains_key(&session) {
                return Box::pin(std::future::ready(Err(Error::invalid_request())));
            }
            if driver.root_session().as_deref() == Some(session.as_str()) {
                lifecycle.limit.begin(unix_now());
                lifecycle.ended_by_limit = None;
            }
            lifecycle.pending.insert(
                session,
                Completion {
                    reply: tx,
                    started: false,
                    carried: CarriedUsage::default(),
                },
            );
            Some(rx)
        } else {
            None
        };
        // Publish before returning, just like the SDK. In particular, Cancel
        // read immediately after TurnStarted must follow the prompt on wire.
        let response = driver.conn.send_request(request).block_task();
        Box::pin(async move {
            let response = match response.await {
                Ok(response) => response,
                Err(err) => {
                    if done.is_some() {
                        driver
                            .lifecycle
                            .lock()
                            .expect("lifecycle lock")
                            .pending
                            .remove(session.as_deref().unwrap());
                    }
                    return Err(err);
                }
            };
            if let Some(done) = done {
                if response.get("messageId").and_then(Value::as_str).is_none() {
                    driver
                        .lifecycle
                        .lock()
                        .expect("lifecycle lock")
                        .pending
                        .remove(session.as_deref().unwrap());
                    return Err(Error::invalid_params());
                }
                let ended = done.await.map_err(|_| Error::internal_error())??;
                return T::from_json(&original_method, ended);
            }
            if original_method == "session/new" {
                *driver.root_session.lock().expect("root session lock") =
                    response.get("sessionId").and_then(Value::as_str).map(str::to_owned);
            }
            T::from_json(&original_method, actor_response(response, version))
        })
    }

    pub fn on_receiving_result<F>(
        self,
        task: impl FnOnce(agent_client_protocol::Result<T>) -> F + Send + 'static,
    ) -> agent_client_protocol::Result<()>
    where
        F: Future<Output = agent_client_protocol::Result<()>> + Send + 'static,
    {
        let original = self.request?;
        let method = original.method.clone();
        let version = self.driver.version();
        let request = wire_request(original, version)?;
        self.driver
            .conn
            .prepare_request(request)
            .on_receiving_result(move |result| {
                task(result.and_then(|value| T::from_json(&method, actor_response(value, version))))
            })
    }
}

impl Driver {
    async fn initialize(&self, params: Value) -> agent_client_protocol::Result<Value> {
        let params = if self.prefer_v2 {
            json!({"protocolVersion":2,"info":{"name":"hennery","version":env!("CARGO_PKG_VERSION")},
                "capabilities":{"elicitation":{"form":{}}}})
        } else {
            params
        };
        let response = self
            .conn
            .send_request(UntypedMessage::new("initialize", params.clone())?)
            .block_task()
            .await;
        let response = match response {
            Ok(value) => value,
            Err(error)
                if self.prefer_v2
                    && self.allow_v1
                    && i32::from(error.code) == -32022
                    && error
                        .data
                        .as_ref()
                        .and_then(|d| d.get("supported"))
                        .and_then(Value::as_array)
                        .is_some_and(|versions| {
                            versions.iter().any(|v| v.as_u64() == Some(1))
                                && !versions.iter().any(|v| v.as_u64() == Some(2))
                        })
                    && error
                        .data
                        .as_ref()
                        .and_then(|d| d.get("requested"))
                        .and_then(Value::as_u64)
                        == Some(2) =>
            {
                *self.retry_v1.lock().expect("retry cause lock") = Some(RetryV1::VersionUnsupported);
                return Err(error);
            }
            Err(error) => return Err(error),
        };
        let selected = response
            .get("protocolVersion")
            .and_then(Value::as_u64)
            .ok_or_else(Error::invalid_params)?;
        let (quota, auth_status) = crate::quota::advertised(&response);
        self.quota_advertised.store(quota, Ordering::SeqCst);
        self.auth_status_advertised.store(auth_status, Ordering::SeqCst);
        self.billing_advertised
            .store(crate::quota::grok_advertised(&response), Ordering::SeqCst);
        if !matches!(selected, 1 | 2)
            || (!self.prefer_v2 && selected != 1)
            || (self.prefer_v2 && !self.allow_v1 && selected != 2)
        {
            return Err(Error::invalid_request().data("adapter selected an unsupported ACP version"));
        }
        self.version.store(selected as u16, Ordering::SeqCst);
        if self.prefer_v2 && selected == 1 && self.fallback().is_none() {
            *self.fallback.lock().expect("fallback lock") = Some("adapter selected ACP v1".into());
        }
        if selected == 1 {
            return Ok(response);
        }
        // Validate required v2 handshake fields before adapting the catalogue.
        let _: agent_client_protocol::v2::schema::InitializeResponse = serde_json::from_value(response.clone())?;
        self.native_steering.store(native_claude(&response), Ordering::SeqCst);
        if self.require_steering
            && !self.native_steering()
            && response.pointer("/_meta/steering/supported").and_then(Value::as_bool) != Some(true)
        {
            let reason = RetryV1::SteeringUnavailable;
            *self.retry_v1.lock().expect("retry cause lock") = Some(reason);
            return Err(Error::new(-32603, reason.reason()));
        }
        let caps = &response["capabilities"];
        Ok(
            json!({"protocolVersion":1,"agentInfo":response["info"],"_meta":response.get("_meta"),
            "agentCapabilities":{"loadSession":true,"promptCapabilities":{
                "image":caps.pointer("/session/prompt/image").is_some(),
                "embeddedContext":caps.pointer("/session/prompt/embeddedContext").is_some()}}}),
        )
    }
}

fn wire_request(mut request: UntypedMessage, version: u16) -> agent_client_protocol::Result<UntypedMessage> {
    if version != 2 {
        return Ok(request);
    }
    if matches!(request.method.as_str(), "session/new" | "session/load")
        && let Some(servers) = request.params.get_mut("mcpServers").and_then(Value::as_array_mut)
    {
        // ACP v1 leaves stdio untagged; v2 requires an explicit transport.
        for server in servers {
            if server.get("type").is_none() && server.get("command").is_some() {
                server["type"] = json!("stdio");
            }
        }
    }
    match request.method.as_str() {
        "session/load" => request.method = "session/resume".into(),
        "session/set_config_option" => {
            if request.params.get("type").is_none() {
                request.params["type"] = if request.params["value"].is_boolean() {
                    "boolean"
                } else {
                    "id"
                }
                .into();
            }
            let _: agent_client_protocol::v2::schema::SetSessionConfigOptionRequest =
                serde_json::from_value(request.params.clone())?;
        }
        _ => {}
    }
    Ok(request)
}

/// Only adapt known catalogue fields, not tool arguments or arbitrary metadata.
pub(crate) fn actor_response(mut value: Value, version: u16) -> Value {
    if version == 2
        && let Some(options) = value.get_mut("configOptions").and_then(Value::as_array_mut)
    {
        for option in options {
            if let Some(option) = option.as_object_mut() {
                if let Some(id) = option.remove("configId") {
                    option.insert("id".into(), id);
                }
                if let Some(groups) = option.get_mut("options").and_then(Value::as_array_mut) {
                    for group in groups {
                        if let Some(group) = group.as_object_mut()
                            && let Some(id) = group.remove("groupId")
                        {
                            group.insert("group".into(), id);
                        }
                    }
                }
            }
        }
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};
    use tokio_util::compat::{TokioAsyncReadCompatExt, TokioAsyncWriteCompatExt};

    async fn fixture(
        prefer: bool,
        fallback: bool,
    ) -> (
        Driver,
        DuplexStream,
        BufReader<DuplexStream>,
        tokio::task::JoinHandle<()>,
    ) {
        let (client_write, server_read) = tokio::io::duplex(4096);
        let (server_write, client_read) = tokio::io::duplex(4096);
        let transport = agent_client_protocol::ByteStreams::new(client_write.compat_write(), client_read.compat());
        let (ready, received) = oneshot::channel();
        let slot = Arc::new(std::sync::OnceLock::<Driver>::new());
        let notifications = slot.clone();
        let task = tokio::spawn(async move {
            let _ = agent_client_protocol::Builder::new(agent_client_protocol::Client)
                .on_receive_notification(
                    async move |msg: UntypedMessage, _cx| {
                        if msg.method == "session/update"
                            && let Some(driver) = notifications.get()
                        {
                            driver.observe(&msg.params);
                        }
                        Ok(())
                    },
                    agent_client_protocol::on_receive_notification!(),
                )
                .connect_with(transport, async move |conn| {
                    let driver = Driver::new(conn, prefer, fallback);
                    let _ = slot.set(driver.clone());
                    let _ = ready.send(driver);
                    std::future::pending::<()>().await;
                    Ok(())
                })
                .await;
        });
        (received.await.unwrap(), server_write, BufReader::new(server_read), task)
    }

    async fn read(reader: &mut BufReader<DuplexStream>) -> Value {
        let mut line = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    async fn write(writer: &mut DuplexStream, value: Value) {
        writer.write_all(format!("{value}\n").as_bytes()).await.unwrap();
    }
    async fn initialize(
        driver: &Driver,
        writer: &mut DuplexStream,
        reader: &mut BufReader<DuplexStream>,
        selected: u16,
    ) -> agent_client_protocol::Result<agent_client_protocol::v1::schema::InitializeResponse> {
        let driver = driver.clone();
        let initialized = tokio::spawn(async move {
            driver
                .send_request(agent_client_protocol::v1::schema::InitializeRequest::new(
                    agent_client_protocol::schema::ProtocolVersion::V1,
                ))
                .block_task()
                .await
        });
        let request = read(reader).await;
        let result = if selected == 2 {
            json!({"protocolVersion":2,"info":{"name":"test","version":"0"},"capabilities":{"session":{}}})
        } else {
            json!({"protocolVersion":selected,"agentCapabilities":{}})
        };
        write(writer, json!({"jsonrpc":"2.0","id":request["id"],"result":result})).await;
        initialized.await.unwrap()
    }

    #[tokio::test]
    async fn v2_idle_error_preserves_the_adapter_authentication_code() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let mut prompt = tokio::spawn(async move {
            driver
                .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
                .block_task()
                .await
        });
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"m"}}),
        )
        .await;
        for update in [
            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
            json!({"sessionUpdate":"state_update","state":"idle","stopReason":"error","background":[],
                "error":{"code":-32000,"message":"Authentication required"}}),
        ] {
            write(
                &mut writer,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":update}}),
            )
            .await;
        }
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), &mut prompt)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, agent_client_protocol::ErrorCode::AUTH_REQUIRED);
        assert_eq!(error.message, "Authentication required");
        task.abort();
    }

    #[tokio::test]
    async fn v2_prompt_ack_is_not_completion_and_idle_without_reason_ends_running_work() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        assert_eq!(driver.version(), 2);
        let command = driver.clone();
        let mut prompt = tokio::spawn(async move {
            command
                .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
                .block_task()
                .await
        });
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"m"}}),
        )
        .await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut prompt)
                .await
                .is_err()
        );
        write(&mut writer,json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[]}}})).await;
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut prompt)
                .await
                .is_err()
        );
        for state in ["running", "idle"] {
            write(&mut writer,json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s","update":{"sessionUpdate":"state_update","state":state,"background":[]}}})).await;
        }
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), prompt)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(
            response.stop_reason,
            agent_client_protocol::v1::schema::StopReason::EndTurn
        );
        task.abort();
    }

    #[tokio::test]
    async fn automatic_accepts_v1_selection_but_strict_v2_rejects_it() {
        for allow in [false, true] {
            let (driver, mut writer, mut reader, task) = fixture(true, allow).await;
            let result = initialize(&driver, &mut writer, &mut reader, 1).await;
            assert_eq!(result.is_ok(), allow);
            assert_eq!(driver.fallback().is_some(), allow);
            task.abort();
        }
    }

    #[tokio::test]
    async fn native_delivery_holds_idle_until_its_ack_and_next_foreground_boundary() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let response = driver
            .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
            .block_task();
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"first"}}),
        )
        .await;
        let native = driver.begin_native_delivery("s").unwrap();
        for state in ["running", "idle"] {
            driver.observe(&json!({"sessionId":"s","update":{"sessionUpdate":"state_update","state":state,"usage":{"inputTokens":2,"outputTokens":3,"totalTokens":5}}}));
        }
        let mut response = Box::pin(response);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut response)
                .await
                .is_err()
        );
        native.finish(true);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut response)
                .await
                .is_err()
        );
        for state in ["running", "idle"] {
            driver.observe(&json!({"sessionId":"s","update":{"sessionUpdate":"state_update","state":state,"usage":{"inputTokens":2,"outputTokens":3,"totalTokens":5}}}));
        }
        let response = response.await.unwrap();
        assert_eq!(serde_json::to_value(response).unwrap()["usage"]["totalTokens"], 10);
        task.abort();
    }

    #[tokio::test]
    async fn rejected_native_delivery_releases_the_old_idle_boundary() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let response = driver
            .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
            .block_task();
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"first"}}),
        )
        .await;
        let native = driver.begin_native_delivery("s").unwrap();
        for state in ["running", "idle"] {
            driver.observe(&json!({"sessionId":"s","update":{"sessionUpdate":"state_update","state":state}}));
        }
        drop(native);
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), response)
                .await
                .unwrap()
                .is_ok()
        );
        task.abort();
    }

    #[tokio::test]
    async fn verified_claude_can_negotiate_native_steering_without_extension() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        let driver = driver.with_steering_required(true);
        let command = driver.clone();
        let init = tokio::spawn(async move {
            command
                .send_request(agent_client_protocol::v1::schema::InitializeRequest::new(
                    agent_client_protocol::schema::ProtocolVersion::V1,
                ))
                .block_task()
                .await
        });
        let request = read(&mut reader).await;
        write(&mut writer, json!({"jsonrpc":"2.0","id":request["id"],"result":{"protocolVersion":2,"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.1"},"capabilities":{"session":{}}}})).await;
        assert!(init.await.unwrap().is_ok());
        assert!(driver.native_steering());
        assert!(driver.retry_v1().is_none());
        task.abort();
    }

    #[test]
    fn native_usage_aggregates_models_and_keeps_unknown_cache_counts_unknown() {
        let mut usage = CarriedUsage::default();
        usage.add(&json!({"usage":{"inputTokens":2,"outputTokens":3,"totalTokens":5},"_meta":{"quota":{"model_usage":[{"model":"m","token_count":{"inputTokens":2,"outputTokens":3,"totalTokens":5}}]}}}));
        let result = usage.finish(&json!({"usage":{"inputTokens":1,"outputTokens":1,"totalTokens":4,"cachedReadTokens":2},"_meta":{"quota":{"model_usage":[{"model":"m","token_count":{"inputTokens":1,"outputTokens":1,"totalTokens":4,"cachedInputTokens":2}}]}}}));
        assert_eq!(result["usage"]["totalTokens"], 9);
        assert!(result["usage"].get("cachedReadTokens").is_none());
        assert_eq!(
            result["_meta"]["quota"]["model_usage"][0]["token_count"]["totalTokens"],
            9
        );
        let mut missing = CarriedUsage::default();
        missing.add(&json!({}));
        assert!(
            missing.finish(&json!({"usage":{"inputTokens":1,"outputTokens":1,"totalTokens":2}}))["usage"].is_null()
        );
    }

    #[tokio::test]
    async fn multiple_native_deliveries_and_cancel_keep_one_logical_boundary() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let response = driver
            .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
            .block_task();
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"first"}}),
        )
        .await;
        let first = driver.begin_native_delivery("s").unwrap();
        let second = driver.begin_native_delivery("s").unwrap();
        for state in ["running", "idle"] {
            driver.observe(&json!({"sessionId":"s","update":{"sessionUpdate":"state_update","state":state}}));
        }
        first.finish(true);
        second.finish(false);
        let mut response = Box::pin(response);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), &mut response)
                .await
                .is_err()
        );
        driver
            .send_notification(agent_client_protocol::v1::schema::CancelNotification::new("s"))
            .unwrap();
        assert_eq!(read(&mut reader).await["method"], "session/cancel");
        for state in ["running", "idle"] {
            driver.observe(&json!({"sessionId":"s","update":{"sessionUpdate":"state_update","state":state,"stopReason":"cancelled"}}));
        }
        assert_eq!(
            response.await.unwrap().stop_reason,
            agent_client_protocol::v1::schema::StopReason::Cancelled
        );
        assert!(driver.begin_native_delivery("s").is_none());
        task.abort();
    }

    #[test]
    fn managed_claude_pin_has_a_native_v2_steering_strategy() {
        let manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
        let claude = &manifest["adapters"]["claude"];
        assert!(
            native_claude(&json!({"info": {
                "name": claude["package"], "version": claude["version"]
            }})),
            "audit native v2 steering when changing the managed Claude pin"
        );
    }

    #[test]
    fn verified_native_steering_list_names_the_managed_claude_package() {
        let manifest: Value = serde_json::from_str(include_str!("../manifest.json")).unwrap();
        assert_eq!(NATIVE_STEERING.package, manifest["adapters"]["claude"]["package"]);
        assert!(!NATIVE_STEERING.versions.is_empty());
        for version in &NATIVE_STEERING.versions {
            assert!(
                version.split('.').count() == 3 && version.split('.').all(|part| part.parse::<u32>().is_ok()),
                "{version} is not an exact release"
            );
        }
    }

    #[test]
    fn native_claude_is_an_exact_verified_identity_not_a_generic_v2_assumption() {
        assert!(native_claude(
            &json!({"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.118.1"}})
        ));
        assert!(native_claude(
            &json!({"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.0"}})
        ));
        assert!(native_claude(
            &json!({"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.1"}})
        ));
        assert!(!native_claude(
            &json!({"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.1"},"_meta":{"steering":{"supported":true}}})
        ));
        for (name, version) in [
            ("fixture", "0.115.0"),
            ("@agentclientprotocol/claude-agent-acp", "0.109.0"),
            ("@agentclientprotocol/claude-agent-acp", "0.116.0"),
            ("@agentclientprotocol/claude-agent-acp", "0.115.2"),
            ("@agentclientprotocol/claude-agent-acp", "0.118.2"),
        ] {
            assert!(!native_claude(&json!({"info":{"name":name,"version":version}})));
        }
    }

    #[tokio::test]
    async fn managed_v2_requires_steering_before_any_session_is_created() {
        let (driver, mut writer, mut reader, task) = fixture(true, true).await;
        let driver = driver.with_steering_required(true);
        assert!(initialize(&driver, &mut writer, &mut reader, 2).await.is_err());
        assert_eq!(driver.retry_v1(), Some(RetryV1::SteeringUnavailable));
        assert!(driver.root_session().is_none());
        task.abort();
    }

    /// A prompt on `s`, acknowledged, then `updates` on the wire (each
    /// `(sessionId, update)`), and the response the idle among them ends it
    /// with, as the actor reads it.
    async fn turn_of(
        driver: &Driver,
        writer: &mut DuplexStream,
        reader: &mut BufReader<DuplexStream>,
        updates: Vec<(&str, Value)>,
    ) -> Option<Box<hennery_proto::usage::TurnUsage>> {
        let command = driver.clone();
        let mut prompt = tokio::spawn(async move {
            command
                .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
                .block_task()
                .await
        });
        let request = read(reader).await;
        write(
            writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"m"}}),
        )
        .await;
        for (session, update) in updates {
            let idle = update["state"] == "idle";
            write(
                writer,
                json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}),
            )
            .await;
            if !idle {
                // Only the root's idle ends the turn: a `token_usage`, a
                // `usage_update` or a subagent's update does not.
                assert!(
                    tokio::time::timeout(std::time::Duration::from_millis(30), &mut prompt)
                        .await
                        .is_err(),
                    "{update}"
                );
            }
        }
        let response = tokio::time::timeout(std::time::Duration::from_secs(2), &mut prompt)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        crate::usage::from_response(&response, crate::profile::Profile::Claude)
    }

    /// claude-agent-acp 0.119.2 ends a v2 turn with `usage` and `_meta.quota`
    /// in its idle; 0.120.1 reports each model call as `token_usage` (with
    /// `model`), the session's running total as `cumulativeUsage` on
    /// `usage_update`, and the idle carries `_meta.quota` alone. The same
    /// turn counts the same either way, from the idle, and a running total
    /// is never added as an increment.
    #[tokio::test]
    async fn a_claude_turn_counts_the_same_with_usage_in_its_idle_or_token_usage_before_it() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let count = json!({"totalTokens":1500,"inputTokens":200,"cachedInputTokens":1000,"cachedWriteTokens":200,"outputTokens":100,"reasoningOutputTokens":0});
        let quota = json!({"quota":{"token_count":count,"model_usage":[{"model":"claude-opus-4-5-20251101","token_count":count}]}});
        let older = turn_of(
            &driver,
            &mut writer,
            &mut reader,
            vec![
                ("s", json!({"sessionUpdate":"state_update","state":"running","background":[]})),
                ("s", json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}})),
                ("s", json!({"sessionUpdate":"usage_update","used":1500,"size":200000,"cost":{"amount":0.01,"currency":"USD"}})),
                ("s", json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
                    "usage":{"inputTokens":200,"outputTokens":100,"totalTokens":1500,"cachedReadTokens":1000,"cachedWriteTokens":200},"_meta":quota})),
            ],
        )
        .await
        .expect("0.119.2 reports usage");
        let newer = turn_of(
            &driver,
            &mut writer,
            &mut reader,
            vec![
                ("s", json!({"sessionUpdate":"state_update","state":"running","background":[]})),
                ("s", json!({"sessionUpdate":"token_usage","model":"claude-opus-4-5-20251101",
                    "usage":{"totalTokens":1500,"inputTokens":1400,"outputTokens":100,"cachedReadTokens":1000,"cachedWriteTokens":200,"thoughtTokens":10}})),
                ("s", json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}})),
                ("s", json!({"sessionUpdate":"usage_update","used":1500,"size":200000,"cost":{"amount":0.01,"currency":"USD"},
                    "cumulativeUsage":{"totalTokens":900000,"inputTokens":800000,"outputTokens":100000,"cachedReadTokens":700000,"cachedWriteTokens":50000,
                        "models":[{"model":"claude-opus-4-5-20251101","usage":{"totalTokens":900000,"inputTokens":800000,"outputTokens":100000,"cachedReadTokens":700000,"cachedWriteTokens":50000}}]}})),
                ("s", json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],"_meta":quota})),
            ],
        )
        .await
        .expect("0.120.1 reports usage");
        assert_eq!(newer, older);
        assert_eq!(newer.tokens.total_tokens, 1500);
        assert_eq!(newer.tokens.input_tokens, 200);
        assert_eq!(newer.models.len(), 1);
        task.abort();
    }

    /// codex-acp 2.18.0 (ACP v2): `token_usage` after each model call, the
    /// root's and its native subagents' on their own sessions, and an idle
    /// with `_meta.quota` alone. The turn counts its quota, which is the
    /// root's reading as before the bump; the subagent's count is not added.
    #[tokio::test]
    async fn a_codex_turn_counts_its_quota_and_a_subagent_token_usage_adds_nothing() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let count = json!({"totalTokens":43093,"inputTokens":316,"cachedInputTokens":42752,"cacheWriteInputTokens":0,"outputTokens":25,"reasoningOutputTokens":0});
        let call = json!({"sessionUpdate":"token_usage","usage":{"totalTokens":43093,"inputTokens":43068,"cachedReadTokens":42752,"cachedWriteTokens":0,"outputTokens":25,"thoughtTokens":0}});
        let usage = turn_of(
            &driver,
            &mut writer,
            &mut reader,
            vec![
                ("s", json!({"sessionUpdate":"state_update","state":"running","background":[]})),
                ("s", call.clone()),
                ("sub", json!({"sessionUpdate":"token_usage","usage":{"totalTokens":5000,"inputTokens":4900,"cachedReadTokens":0,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0}})),
                ("sub", json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[]})),
                ("s", json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
                    "_meta":{"quota":{"token_count":count,"model_usage":[{"model":"gpt-5.2-codex","token_count":count}]}}})),
            ],
        )
        .await
        .expect("2.18.0 reports usage");
        assert_eq!(usage.tokens.total_tokens, 43093);
        assert_eq!(usage.tokens.input_tokens, 316);
        assert_eq!(usage.tokens.cache_read_tokens, Some(42752));
        assert_eq!(usage.models[0].model, "gpt-5.2-codex");
        // Codex before its first model call: `token_count` is null, so the
        // count is unknown, not zero.
        let unknown = turn_of(
            &driver,
            &mut writer,
            &mut reader,
            vec![
                (
                    "s",
                    json!({"sessionUpdate":"state_update","state":"running","background":[]}),
                ),
                (
                    "s",
                    json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
                    "_meta":{"quota":{"token_count":null,"model_usage":[]}}}),
                ),
            ],
        )
        .await;
        assert!(unknown.is_none());
        task.abort();
    }

    /// Two steered turns whose idles carry `_meta.quota` alone sum as those
    /// with `usage` do; a quota with a null count makes the sum unknown.
    #[test]
    fn native_usage_sums_quota_only_idles() {
        let idle = |total: u64, input: u64, output: u64| {
            json!({"stopReason":"end_turn","_meta":{"quota":{"token_count":{"totalTokens":total,"inputTokens":input,"cachedInputTokens":0,"cachedWriteTokens":0,"outputTokens":output,"reasoningOutputTokens":0},
                "model_usage":[{"model":"m","token_count":{"totalTokens":total,"inputTokens":input,"cachedInputTokens":0,"cachedWriteTokens":0,"outputTokens":output,"reasoningOutputTokens":0}}]}}})
        };
        let mut usage = CarriedUsage::default();
        usage.add(&idle(5, 2, 3));
        let result = usage.finish(&idle(4, 1, 3));
        assert_eq!(result["usage"]["totalTokens"], 9);
        assert_eq!(result["usage"]["cachedReadTokens"], 0);
        assert_eq!(result["_meta"]["quota"]["token_count"]["totalTokens"], 9);
        assert_eq!(
            result["_meta"]["quota"]["model_usage"][0]["token_count"]["inputTokens"],
            3
        );
        // An incomplete sum is unknown all the way through `from_response`:
        // the last idle's quota counts go, the rest of its `_meta` stays.
        let mut missing = CarriedUsage::default();
        missing.add(&json!({"stopReason":"end_turn","_meta":{"quota":{"token_count":null,"model_usage":[]}}}));
        let mut last = idle(4, 1, 3);
        last["_meta"]["quota"]["plan"] = json!("pro");
        last["_meta"]["other"] = json!(1);
        let result = missing.finish(&last);
        assert!(result["usage"].is_null());
        assert_eq!(result["_meta"]["quota"], json!({"plan":"pro"}));
        assert_eq!(result["_meta"]["other"], 1);
        assert!(turn_usage(result).is_none());
    }

    /// What the actor reads from a finished response.
    fn turn_usage(result: Value) -> Option<Box<hennery_proto::usage::TurnUsage>> {
        let response: agent_client_protocol::v1::schema::PromptResponse = serde_json::from_value(result).unwrap();
        crate::usage::from_response(&response, crate::profile::Profile::Claude)
    }

    /// A `usage` that is there but malformed is unknown, as before: the
    /// schema reads it as none, so the quota beside it must not count. A
    /// null `usage` is none, and the quota counts.
    #[test]
    fn a_malformed_usage_in_an_idle_counts_nothing_and_a_null_one_counts_its_quota() {
        let count = json!({"totalTokens":5,"inputTokens":2,"cachedInputTokens":0,"cachedWriteTokens":0,"outputTokens":3,"reasoningOutputTokens":0});
        let meta = json!({"quota":{"token_count":count,"model_usage":[{"model":"m","token_count":count}]},"other":1});
        let malformed = CarriedUsage::default()
            .finish(&json!({"stopReason":"end_turn","usage":{"inputTokens":"many"},"_meta":meta}));
        assert_eq!(malformed["_meta"], json!({"quota":{},"other":1}));
        assert!(turn_usage(malformed).is_none());
        let inconsistent = CarriedUsage::default().finish(
            &json!({"stopReason":"end_turn","usage":{"inputTokens":5,"outputTokens":5,"totalTokens":1},"_meta":meta}),
        );
        assert!(turn_usage(inconsistent).is_none());
        let null = CarriedUsage::default().finish(&json!({"stopReason":"end_turn","usage":null,"_meta":meta}));
        assert_eq!(null["_meta"], meta);
        assert_eq!(turn_usage(null).unwrap().tokens.total_tokens, 5);
    }

    #[tokio::test]
    async fn generic_invalid_params_is_not_a_reason_to_retry_v1() {
        let (driver, mut writer, mut reader, task) = fixture(true, true).await;
        let command = driver.clone();
        let initialized = tokio::spawn(async move {
            command
                .send_request(agent_client_protocol::v1::schema::InitializeRequest::new(
                    agent_client_protocol::schema::ProtocolVersion::V1,
                ))
                .block_task()
                .await
        });
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":-32602,"message":"bad provider configuration"}}),
        )
        .await;
        assert!(initialized.await.unwrap().is_err());
        assert!(driver.fallback().is_none());
        let mut line = String::new();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), reader.read_line(&mut line))
                .await
                .is_err()
        );
        task.abort();
    }

    #[tokio::test]
    async fn explicit_version_error_requests_process_restart_without_reinitializing_connection() {
        let (driver, mut writer, mut reader, task) = fixture(true, true).await;
        let command = driver.clone();
        let initialized = tokio::spawn(async move {
            command
                .send_request(agent_client_protocol::v1::schema::InitializeRequest::new(
                    agent_client_protocol::schema::ProtocolVersion::V1,
                ))
                .block_task()
                .await
        });
        let request = read(&mut reader).await;
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"error":{
                "code":-32022,"message":"Unsupported protocol version","data":{"requested":2,"supported":[1]}
            }}),
        )
        .await;
        assert!(initialized.await.unwrap().is_err());
        assert_eq!(driver.retry_v1(), Some(RetryV1::VersionUnsupported));
        assert!(driver.root_session().is_none());
        let mut line = String::new();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(20), reader.read_line(&mut line))
                .await
                .is_err()
        );
        task.abort();
    }

    #[tokio::test]
    async fn prompt_is_published_before_cancel_and_disconnect_fails_accepted_work() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        let response = driver
            .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
            .block_task();
        driver
            .send_notification(agent_client_protocol::v1::schema::CancelNotification::new("s"))
            .unwrap();
        let request = read(&mut reader).await;
        assert_eq!(request["method"], "session/prompt");
        assert_eq!(read(&mut reader).await["method"], "session/cancel");
        write(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"m"}}),
        )
        .await;
        driver.closed();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), response)
                .await
                .unwrap()
                .is_err()
        );
        task.abort();
    }

    #[test]
    fn session_mcp_stdio_uses_the_negotiated_protocol() {
        let servers = json!([
            {"type":"http","name":"remote","url":"https://example.test/mcp","headers":[]},
            {"name":"local","command":"/usr/bin/example-mcp","args":["serve"],"env":[{"name":"MODE","value":"test"}]}
        ]);
        for method in ["session/new", "session/load"] {
            let params = json!({"sessionId":"s","cwd":"/tmp","mcpServers":servers,"_meta":{"type":"keep"}});
            let v1 = wire_request(UntypedMessage::new(method, params.clone()).unwrap(), 1).unwrap();
            assert_eq!(v1.params, params);
            let v2 = wire_request(UntypedMessage::new(method, params.clone()).unwrap(), 2).unwrap();
            let mut expected = params;
            expected["mcpServers"][1]["type"] = json!("stdio");
            assert_eq!(v2.params, expected);
            for server in v2.params["mcpServers"].as_array().unwrap() {
                serde_json::from_value::<agent_client_protocol::v2::schema::McpServer>(server.clone()).unwrap();
            }
        }
    }

    #[test]
    fn v2_resume_and_config_are_not_v1_envelopes() {
        let request = wire_request(
            UntypedMessage::new("session/load", json!({"sessionId":"s","cwd":"/tmp","mcpServers":[]})).unwrap(),
            2,
        )
        .unwrap();
        assert_eq!(request.method, "session/resume");
        let request = wire_request(
            UntypedMessage::new(
                "session/set_config_option",
                json!({"sessionId":"s","configId":"model","value":"x"}),
            )
            .unwrap(),
            2,
        )
        .unwrap();
        assert_eq!(request.params["type"], "id");
    }
    #[test]
    fn catalogue_adaptation_is_scoped() {
        let value = actor_response(
            json!({"configOptions":[{"configId":"model","type":"select","options":[{"groupId":"g"}]}],"_meta":{"configId":"keep"}}),
            2,
        );
        assert_eq!(value["configOptions"][0]["id"], "model");
        assert_eq!(value["configOptions"][0]["options"][0]["group"], "g");
        assert_eq!(value["_meta"]["configId"], "keep");
    }

    /// The turn ended at the idle: what comes while the answer to a steered
    /// message is awaited is after it, also when that message is refused.
    #[tokio::test]
    async fn an_idle_kept_for_a_refused_delivery_keeps_the_limit_it_ended_with() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        *driver.root_session.lock().unwrap() = Some("s".into());
        let window = |status: &str| {
            json!({"sessionUpdate":"usage_update","used":1,"size":2,"_meta":{"_claude/rateLimit":{
                "status":status,"rateLimitType":"seven_day","resetsAt":253_402_300_799_i64}}})
        };
        let signals = [
            window("rejected"),
            json!({"sessionUpdate":"notice","severity":"error","title":"words"}),
        ];
        let withdrawn = [window("allowed")];
        for (before, after, limited) in [(&signals[..], &withdrawn[..], true), (&[], &signals[..], false)] {
            let response = driver
                .send_request(agent_client_protocol::v1::schema::PromptRequest::new("s", vec![]))
                .block_task();
            let request = read(&mut reader).await;
            write(
                &mut writer,
                json!({"jsonrpc":"2.0","id":request["id"],"result":{"messageId":"m"}}),
            )
            .await;
            let native = driver.begin_native_delivery("s").unwrap();
            let observe = |update: &Value| driver.observe(&json!({"sessionId":"s","update":update}));
            observe(&json!({"sessionUpdate":"state_update","state":"running"}));
            before.iter().for_each(observe);
            observe(&json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn"}));
            after.iter().for_each(observe);
            native.finish(false);
            tokio::time::timeout(std::time::Duration::from_secs(2), response)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(driver.limit_stop().is_some(), limited);
        }
        task.abort();
    }

    /// The adapter of 27 December 2026 ended a turn at a limit with a plain
    /// `end_turn`. A subagent's limit, on its own session, ends its own work
    /// and not the root's turn.
    #[tokio::test]
    async fn only_the_roots_own_signals_mark_a_turn_ended_by_a_limit() {
        let (driver, mut writer, mut reader, task) = fixture(true, false).await;
        initialize(&driver, &mut writer, &mut reader, 2).await.unwrap();
        *driver.root_session.lock().unwrap() = Some("s".into());
        let state = |state: &str| ("s", json!({"sessionUpdate":"state_update","state":state}));
        let rejected = json!({"sessionUpdate":"usage_update","used":1,"size":2,"_meta":{"_claude/rateLimit":{
            "status":"rejected","rateLimitType":"seven_day","resetsAt":253_402_300_799_i64}}});
        let notice = json!({"sessionUpdate":"notice","severity":"error","title":"words"});
        let work = json!({"sessionUpdate":"agent_message_chunk","messageId":"m","content":{"type":"text","text":"hi"}});
        for (session, last, limited) in [
            ("s", None, true),
            ("child", None, false),
            ("s", Some(("s", work.clone())), false),
            ("s", Some(("child", work.clone())), true),
        ] {
            let mut updates = vec![state("running"), (session, rejected.clone()), (session, notice.clone())];
            updates.extend(last.clone());
            updates.push(state("idle"));
            turn_of(&driver, &mut writer, &mut reader, updates).await;
            assert_eq!(driver.limit_stop().is_some(), limited, "{session} {last:?}");
            // The next turn does some work and ends well.
            let updates = vec![state("running"), ("s", work.clone()), state("idle")];
            turn_of(&driver, &mut writer, &mut reader, updates).await;
            assert_eq!(driver.limit_stop(), None);
        }
        task.abort();
    }
}
