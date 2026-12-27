//! Extract only the standard usage and the verified bundled adapters' quota contract.
use crate::{adapter::AgentCommand, profile::Profile};
use agent_client_protocol::v1::schema::PromptResponse;
use hennery_proto::usage::{CacheRetention, TokenUsage, TurnUsage};
use serde_json::Value;

pub fn retention(command: &mut AgentCommand, profile: Profile, requested: CacheRetention) -> Result<(), &'static str> {
    if requested.is_inherit() {
        return Ok(());
    }
    if profile != Profile::Claude {
        return Err("cache retention is unavailable for this runtime");
    }
    // Only the main conversation. Do not mutate global settings or the subagent policy.
    command.env.push((
        "CLAUDE_CODE_PROMPT_CACHE_TTL".into(),
        requested.env_value().unwrap().into(),
    ));
    Ok(())
}

pub(crate) fn standard(value: &Value) -> Option<TokenUsage> {
    hennery_proto::usage::standard_count(value)
}
/// The turn's count from a prompt's response: the standard `usage`, or,
/// for a verified profile, its `_meta.quota.token_count`
/// (`hennery_proto::usage::turn_from_response`; #531). The schema's
/// `PromptResponse` reads a malformed `usage` as none (`DefaultOnError`);
/// the v2 driver drops the quota's counts in that case
/// (`CarriedUsage::finish`) before the response reaches here.
pub fn from_response(response: &PromptResponse, profile: Profile) -> Option<Box<TurnUsage>> {
    let raw = serde_json::to_value(response).ok()?;
    let (source, verified) = source_of(profile);
    hennery_proto::usage::turn_from_response(&raw, source, verified).map(Box::new)
}
/// The adapter profile as a turn's `source`, and whether it is verified
/// (its quota is read).
pub(crate) fn source_of(profile: Profile) -> (&'static str, bool) {
    match profile {
        Profile::Claude => ("claude", true),
        Profile::Codex => ("codex", true),
        _ => ("acp", false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn preserves_unknown_counts_and_rejects_invalid_or_foreign_model_metadata() {
        let raw = json!({"stopReason":"cancelled", "usage":{"inputTokens":10,"outputTokens":5,"totalTokens":35,"cachedReadTokens":20},
            "_meta":{"quota":{"model_usage":[{"model":"test","token_count":{"inputTokens":10,"cachedInputTokens":20,"cachedWriteTokens":0,"outputTokens":5,"totalTokens":35}}]}}});
        let response = serde_json::from_value(raw.clone()).unwrap();
        let usage = from_response(&response, Profile::Claude).unwrap();
        assert_eq!(usage.tokens.cache_write_tokens, None);
        assert_eq!(usage.models.len(), 1);
        assert!(from_response(&response, Profile::Generic).unwrap().models.is_empty());
        let mut invalid = raw;
        invalid["usage"]["totalTokens"] = json!(1);
        assert!(from_response(&serde_json::from_value(invalid).unwrap(), Profile::Claude).is_none());
    }
    /// codex-acp 2.18.0 and claude-agent-acp 0.120.1 answer an ACP v2 client
    /// with no `usage`: the turn's count is `_meta.quota.token_count`, built
    /// from the same numbers the field held, so a turn counts as it did.
    #[test]
    fn a_verified_turn_without_usage_counts_its_quota_token_count() {
        let count = json!({"totalTokens":43093,"inputTokens":316,"cachedInputTokens":42752,"cacheWriteInputTokens":0,"outputTokens":25,"reasoningOutputTokens":0});
        let codex = json!({"stopReason":"end_turn","_meta":{"quota":{"token_count":count,"model_usage":[{"model":"gpt-5.2-codex","token_count":count}]}}});
        let usage = from_response(&serde_json::from_value(codex.clone()).unwrap(), Profile::Codex).unwrap();
        assert_eq!(
            usage.tokens,
            TokenUsage {
                input_tokens: 316,
                output_tokens: 25,
                total_tokens: 43093,
                cache_read_tokens: Some(42752),
                cache_write_tokens: Some(0),
            }
        );
        assert_eq!(usage.source, "codex");
        assert_eq!(usage.models.len(), 1);
        assert_eq!(usage.models[0].tokens, usage.tokens);

        // Claude 0.120.1 (quota only) and 0.119.2 (`usage` beside it) count the same.
        let count = json!({"totalTokens":1500,"inputTokens":200,"cachedInputTokens":1000,"cachedWriteTokens":200,"outputTokens":100,"reasoningOutputTokens":0});
        let meta = json!({"quota":{"token_count":count,"model_usage":[{"model":"claude-opus-4-5-20251101","token_count":count}]}});
        let newer = json!({"stopReason":"end_turn","_meta":meta});
        let older = json!({"stopReason":"end_turn","_meta":meta,
            "usage":{"inputTokens":200,"outputTokens":100,"totalTokens":1500,"cachedReadTokens":1000,"cachedWriteTokens":200}});
        let newer = from_response(&serde_json::from_value(newer).unwrap(), Profile::Claude).unwrap();
        let older = from_response(&serde_json::from_value(older).unwrap(), Profile::Claude).unwrap();
        assert_eq!(newer, older);
        assert_eq!(newer.tokens.input_tokens, 200);
        assert_eq!(newer.tokens.cache_write_tokens, Some(200));

        // A `usage` that is there wins over the quota, as before; one that is
        // there but invalid is unknown, as before, whatever the quota says.
        let both = json!({"stopReason":"end_turn","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":2},"_meta":{"quota":{"token_count":count}}});
        let both = from_response(&serde_json::from_value(both).unwrap(), Profile::Claude).unwrap();
        assert_eq!(both.tokens.total_tokens, 2);
        let invalid =
            json!({"stopReason":"end_turn","usage":{"inputTokens":5,"outputTokens":5,"totalTokens":1},"_meta":meta});
        assert!(from_response(&serde_json::from_value(invalid).unwrap(), Profile::Claude).is_none());
        // A null `usage` is none: the quota counts.
        let null = json!({"stopReason":"end_turn","usage":null,"_meta":meta});
        assert_eq!(
            from_response(&serde_json::from_value(null).unwrap(), Profile::Claude).unwrap(),
            newer
        );

        // No source is unknown, never zero: a null `token_count` (Codex before
        // its first model call), a quota without one, no `_meta` at all.
        for response in [
            json!({"stopReason":"end_turn","_meta":{"quota":{"token_count":null,"model_usage":[]}}}),
            json!({"stopReason":"end_turn","_meta":{"quota":{"model_usage":[]}}}),
            json!({"stopReason":"end_turn"}),
            json!({"stopReason":"cancelled","_meta":{"quota":{"token_count":{"totalTokens":1,"inputTokens":5,"outputTokens":5}}}}),
        ] {
            assert!(
                from_response(&serde_json::from_value(response.clone()).unwrap(), Profile::Codex).is_none(),
                "{response}"
            );
        }
        // A custom runtime, Grok included, gets standard counters only.
        assert!(from_response(&serde_json::from_value(codex).unwrap(), Profile::Generic).is_none());
    }
    #[test]
    fn retention_only_overrides_the_main_conversation_of_bundled_claude() {
        let mut cmd = AgentCommand::parse("test").unwrap();
        assert!(retention(&mut cmd, Profile::Codex, CacheRetention::OneHour).is_err());
        assert!(cmd.env.is_empty());
        retention(&mut cmd, Profile::Claude, CacheRetention::OneHour).unwrap();
        assert_eq!(cmd.env, [("CLAUDE_CODE_PROMPT_CACHE_TTL".into(), "1h".into())]);
    }
}
