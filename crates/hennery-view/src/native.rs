//! Bounded ACP child and inter-session message patches.
use crate::cap::{
    CODE_MAX_BYTES, CONTENT_MAX_BLOCKS, ID_MAX_BYTES, LABEL_MAX_BYTES, TEXT_MAX_BYTES, TOOL_MAX_BYTES, cut,
};
use crate::item::{NativeSubagent, NativeSubagentState, SessionMessage, ToolCall, ToolContent};
use crate::tool;
use serde_json::{Value, json};

pub(crate) fn valid(update: &Value, child: bool, chunk: bool) -> bool {
    let fields = if child {
        &["title", "description"][..]
    } else {
        &[
            "senderSessionId",
            "recipientSessionId",
            "senderMessageId",
            "recipientMessageId",
        ][..]
    };
    if fields
        .iter()
        .any(|key| update.get(key).is_some_and(|v| !v.is_null() && !v.is_string()))
    {
        return false;
    }
    if child {
        return update.get("state").is_none_or(|v| {
            v.is_null()
                || (v.get("state").is_some_and(Value::is_string)
                    && v.get("stopReason").is_none_or(|v| v.is_null() || v.is_string())
                    && v.get("background").is_none_or(|v| v.is_null() || v.is_array()))
        });
    }
    if chunk {
        update.get("content").is_some_and(|v| !v.is_null())
    } else {
        update.get("content").is_none_or(|v| v.is_null() || v.is_array())
    }
}

fn patch(target: &mut Option<String>, update: &Value, key: &str, cap: usize, truncated: &mut bool) {
    if let Some(value) = update.get(key) {
        *target = value.as_str().map(|text| {
            let (text, clipped) = cut(text, cap);
            *truncated |= clipped;
            text
        });
    }
}

pub(crate) fn subagent(child: &mut NativeSubagent, update: &Value) -> bool {
    let before = child.clone();
    patch(&mut child.title, update, "title", LABEL_MAX_BYTES, &mut child.truncated);
    patch(
        &mut child.description,
        update,
        "description",
        TEXT_MAX_BYTES,
        &mut child.truncated,
    );
    if let Some(state) = update.get("state") {
        child.state = state.get("state").and_then(Value::as_str).map(|name| {
            let (name, clipped) = cut(name, CODE_MAX_BYTES);
            child.truncated |= clipped;
            let mut stop_reason = None;
            patch(
                &mut stop_reason,
                state,
                "stopReason",
                CODE_MAX_BYTES,
                &mut child.truncated,
            );
            NativeSubagentState {
                state: name,
                stop_reason,
                background_active: state
                    .get("background")
                    .and_then(Value::as_array)
                    .map(|a| u32::try_from(a.len()).unwrap_or(u32::MAX)),
            }
        });
    }
    *child != before
}

pub(crate) fn message(message: &mut SessionMessage, update: &Value, chunk: bool) -> bool {
    let before = message.clone();
    for (field, key) in [
        (&mut message.sender_session_id, "senderSessionId"),
        (&mut message.recipient_session_id, "recipientSessionId"),
        (&mut message.sender_message_id, "senderMessageId"),
        (&mut message.recipient_message_id, "recipientMessageId"),
    ] {
        patch(field, update, key, ID_MAX_BYTES, &mut message.truncated);
    }
    if let Some(content) = update.get("content") {
        if !chunk {
            message.content = content.as_array().map(|_| Vec::new());
        }
        if chunk || content.is_array() {
            let blocks = message.content.get_or_insert_with(Vec::new);
            let mut append = |value: &Value| {
                // Transport fragments of adjacent text form one logical block.
                // Keep the text byte cap independent of streaming granularity.
                if chunk
                    && value["type"] == "text"
                    && let Some(text) = value["text"].as_str()
                    && let Some(ToolContent::Text { text: previous }) = blocks.last_mut()
                {
                    let (_, clipped) = crate::cap::append(previous, text, TEXT_MAX_BYTES);
                    message.truncated |= clipped;
                    return;
                }
                if blocks.len() >= CONTENT_MAX_BLOCKS {
                    message.truncated = true;
                    return;
                }
                // ACP ContentBlock differs from ToolCallContent: wrap it explicitly.
                let (block, clipped) = tool::content_block(&json!({"type":"content","content":value}));
                message.truncated |= clipped;
                blocks.push(block);
            };
            if chunk {
                append(content);
            } else if let Some(values) = content.as_array() {
                for value in values {
                    append(value);
                }
            }
            let mut bounded = ToolCall {
                content: std::mem::take(blocks),
                ..Default::default()
            };
            while tool::weight(&bounded) > TOOL_MAX_BYTES && bounded.content.pop().is_some() {
                message.truncated = true;
            }
            *blocks = bounded.content;
        }
    }
    *message != before
}

pub(crate) fn message_weight(message: &SessionMessage) -> usize {
    let strings = [
        &message.sender_session_id,
        &message.recipient_session_id,
        &message.sender_message_id,
        &message.recipient_message_id,
    ];
    message.message_id.len()
        + strings.iter().map(|v| v.as_ref().map_or(0, String::len)).sum::<usize>()
        + message.content.as_deref().map_or(0, tool::content_weight)
}
