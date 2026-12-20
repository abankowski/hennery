//! Agent-requested push, independent of delegation and automatic turn notices.
use crate::{AppState, store::Store};
use anyhow::{Context, Result, ensure};
use hennery_gateway::identity::SessionIdentity;
use hennery_kernel::push::{Notice, Urgency};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};

const TAG_PREFIX: &str = "agent-notification:";
const MAX_MESSAGE_CHARS: usize = 512;

pub fn tools(enabled: bool) -> Value {
    if !enabled {
        return json!({"tools": []});
    }
    json!({"tools": [{
        "name": "session_notify",
        "description": "Request a push notification to the operator about this session when an update merits their attention, including completion of background work. Requires per-hat permission. The operator's mute and privacy settings apply; message text is shown only when notification details are enabled. Submission does not guarantee delivery or display. Do not retry blindly after an uncertain response.",
        "inputSchema": {
            "type": "object", "properties": {"message": {"type": "string", "minLength": 1, "maxLength": MAX_MESSAGE_CHARS}},
            "required": ["message"], "additionalProperties": false
        }
    }]})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NotifyArgs {
    message: String,
}

pub fn execute(state: &AppState, identity: &SessionIdentity, name: &str, args: Value) -> Result<Value> {
    ensure!(name == "session_notify" && args.is_object(), "invalid_arguments");
    let args: NotifyArgs = serde_json::from_value(args)?;
    let message = args.message.trim();
    ensure!(
        !message.is_empty()
            && args.message.chars().count() <= MAX_MESSAGE_CHARS
            && !message.chars().any(|c| c.is_control() && !c.is_whitespace()),
        "invalid_arguments"
    );
    let message =
        crate::store::one_line(message, MAX_MESSAGE_CHARS, MAX_MESSAGE_CHARS * 4).context("invalid_arguments")?;
    let caller = state
        .store
        .file_tool_context(identity, true)?
        .ok_or_else(|| anyhow::anyhow!("session_starting"))?;
    ensure!(
        state.hosts.push_policy(caller.hat_id())?.agent_notifications,
        "notifications_disabled"
    );
    ensure!(state.hub.is_ready(caller.host_id()), "host_offline");
    let session = state
        .store
        .find_session(caller.session_id())?
        .ok_or_else(|| anyhow::anyhow!("not_found"))?;
    let title = session
        .title
        .and_then(|title| {
            crate::store::one_line(
                &title,
                hennery_proto::rest::TITLE_MAX_CHARS,
                hennery_proto::rest::TITLE_MAX_JSON_BYTES,
            )
        })
        .unwrap_or_else(|| "Session".into());
    state.push.notify(Notice {
        hat_id: caller.hat_id().into(),
        urgency: Urgency::Normal,
        title,
        generic_title: "Session has an update".into(),
        body: "has an update".into(),
        detail: Some(message),
        url: format!("/sessions/{}", crate::notify::encoded_id(caller.session_id())),
        tag: format!("{TAG_PREFIX}{}", caller.session_id()),
    });
    Ok(json!({"status": "submitted", "delivery_guaranteed": false}))
}

impl Store {
    /// Recheck live permission and session scope before every transport attempt.
    pub fn agent_notification_current(&self, notice: &Notice) -> Result<bool> {
        let Some(id) = notice.tag.strip_prefix(TAG_PREFIX) else {
            return Ok(true);
        };
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s
             JOIN hosts h ON h.owner_id = s.owner_id AND h.id = s.host_id
             JOIN hat_push_policies p ON p.owner_id = s.owner_id AND p.hat_id = s.hat_id
             JOIN hats hat ON hat.owner_id = s.owner_id AND hat.id = s.hat_id
             WHERE s.owner_id = ?1 AND s.id = ?2 AND s.hat_id = ?3
               AND p.agent_notifications = 1 AND h.revoked_at IS NULL
               AND s.close_requested = 0 AND s.lifecycle = 'active'
               AND NOT EXISTS(SELECT 1 FROM purged_hats x WHERE x.owner_id = s.owner_id AND x.hat_id = s.hat_id))",
            params![self.owner_id(), id, notice.hat_id],
            |r| r.get(0),
        )?)
    }
}
