//! Extract only the standard usage and the verified bundled adapters' quota contract.
use crate::{adapter::AgentCommand, profile::Profile};
use agent_client_protocol::v1::schema::PromptResponse;
use hennery_proto::usage::{CacheRetention, ModelUsage, Precision, RunUsage, TokenUsage, TurnCost, TurnUsage};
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

fn count(value: &Value, key: &str) -> Option<u64> {
    value.get(key)?.as_u64().filter(|n| *n <= TokenUsage::MAX)
}
pub(crate) fn standard(value: &Value) -> Option<TokenUsage> {
    let tokens = TokenUsage {
        input_tokens: count(value, "inputTokens")?,
        output_tokens: count(value, "outputTokens")?,
        total_tokens: count(value, "totalTokens")?,
        cache_read_tokens: count(value, "cachedReadTokens"),
        cache_write_tokens: count(value, "cachedWriteTokens"),
    };
    tokens.valid().then_some(tokens)
}
fn quota(value: &Value) -> Option<TokenUsage> {
    let tokens = TokenUsage {
        input_tokens: count(value, "inputTokens")?,
        output_tokens: count(value, "outputTokens")?,
        total_tokens: count(value, "totalTokens")?,
        cache_read_tokens: count(value, "cachedInputTokens"),
        cache_write_tokens: count(value, "cachedWriteTokens").or_else(|| count(value, "cacheWriteInputTokens")),
    };
    tokens.valid().then_some(tokens)
}
/// The turn's count: the standard `usage`, or, when there is none (absent
/// or null), for a verified profile whose adapter reports each model call
/// as `token_usage` instead (codex-acp 2.18.0 and claude-agent-acp 0.120.1
/// over ACP v2), its `_meta.quota.token_count`, which both build from the
/// same numbers the field held. Known by the response's shape, never by the
/// adapter's version. A `usage` that is there but invalid is unknown, as
/// before, whatever the quota says. Neither is unknown, not zero: a quota
/// with a null count is what Codex reports before its first model call.
/// The schema's `PromptResponse` reads a malformed `usage` as none
/// (`DefaultOnError`); the v2 driver drops the quota's counts in that case
/// (`CarriedUsage::finish`) before the response reaches here.
///
/// `grok`: the adapter advertised `_meta.grokShell` in `initialize` (the
/// fact the billing read uses, never the agent's name). Then a response
/// without `usage` counts its `_meta.usage`, the whole turn as Grok sums it
/// (Grok usage design 2026-12-27); the flat `_meta.inputTokens` are the
/// last call alone and are never read.
pub fn from_response(response: &PromptResponse, profile: Profile, grok: bool) -> Option<Box<TurnUsage>> {
    let raw = serde_json::to_value(response).ok()?;
    let verified = matches!(profile, Profile::Claude | Profile::Codex);
    let tokens = match raw.get("usage").filter(|usage| !usage.is_null()) {
        Some(usage) => standard(usage)?,
        None if verified => raw.pointer("/_meta/quota/token_count").and_then(quota)?,
        None if grok => return grok_turn(raw.pointer("/_meta/usage")?).map(Box::new),
        None => return None,
    };
    let models = if verified {
        raw.pointer("/_meta/quota/model_usage")
            .and_then(Value::as_array)
            .filter(|rows| rows.len() <= 32)
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let model = row.get("model")?.as_str()?;
                if model.is_empty() || model.len() > 128 || model.chars().any(char::is_control) {
                    return None;
                }
                Some(ModelUsage {
                    model: model.into(),
                    tokens: quota(row.get("token_count")?)?,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    Some(Box::new(TurnUsage {
        source: match profile {
            Profile::Claude => "claude",
            Profile::Codex => "codex",
            _ => "acp",
        }
        .into(),
        tokens,
        models,
        subagents: None,
        precision: Default::default(),
        cost: None,
    }))
}

/// Grok's count, in `_meta.usage` and in `turn_completed.usage`: the cache
/// is inside `inputTokens`, `totalTokens` is input + output, the reasoning
/// is inside the output. A shape that does not fit is unknown, never zero.
pub(crate) fn grok_tokens(value: &Value) -> Option<TokenUsage> {
    let input = count(value, "inputTokens")?;
    let output = count(value, "outputTokens")?;
    let total = count(value, "totalTokens")?;
    if total == 0 || input.checked_add(output)? != total {
        return None;
    }
    let cache_read = count(value, "cachedReadTokens");
    let cache_write = count(value, "cacheCreationTokens");
    let cached = cache_read.unwrap_or(0).checked_add(cache_write.unwrap_or(0))?;
    let tokens = TokenUsage {
        input_tokens: input.checked_sub(cached)?,
        output_tokens: output,
        total_tokens: total,
        cache_read_tokens: cache_read,
        cache_write_tokens: cache_write,
    };
    tokens.valid().then_some(tokens)
}
/// Grok's `modelUsage`: one row per model, the same shape. More than 32
/// models, or a row that does not fit, leave the rows out, not the count.
fn grok_models(usage: &Value) -> Vec<ModelUsage> {
    let Some(rows) = usage.get("modelUsage").and_then(Value::as_object) else {
        return Vec::new();
    };
    if rows.len() > 32 {
        return Vec::new();
    }
    let mut models = Vec::with_capacity(rows.len());
    for (model, row) in rows {
        if model.is_empty() || model.len() > 128 || model.chars().any(char::is_control) {
            return Vec::new();
        }
        let Some(tokens) = grok_tokens(row) else {
            return Vec::new();
        };
        models.push(ModelUsage {
            model: model.clone(),
            tokens,
        });
    }
    models
}
/// Grok's price for the work, `costUsdTicks` (1 USD = 10^10 ticks). Absent
/// or malformed is unknown, never zero; `costIsPartial` is Grok's own word.
fn grok_cost(usage: &Value) -> Option<TurnCost> {
    let ticks = usage.get("costUsdTicks")?.as_u64()?;
    let cost = TurnCost {
        amount: ticks as f64 / 1e10,
        currency: "USD".into(),
        partial: usage["costIsPartial"] == true,
    };
    cost.valid().then_some(cost)
}
fn grok_precision(usage: &Value) -> Precision {
    if usage["usageIsIncomplete"] == true {
        Precision::Incomplete
    } else {
        Precision::Exact
    }
}
/// A Grok turn from its `_meta.usage`.
pub(crate) fn grok_turn(usage: &Value) -> Option<TurnUsage> {
    let turn = TurnUsage {
        source: "grok".into(),
        tokens: grok_tokens(usage)?,
        models: grok_models(usage),
        subagents: None,
        precision: grok_precision(usage),
        cost: grok_cost(usage),
    };
    turn.valid().then_some(turn)
}
/// A Grok run from a `turn_completed.usage` (a subagent's turn, a wake):
/// the same count with its `modelCalls`, at least one call for a run that
/// has tokens.
pub(crate) fn grok_run(usage: &Value) -> Option<RunUsage> {
    let run = RunUsage {
        tokens: grok_tokens(usage)?,
        models: grok_models(usage),
        calls: count(usage, "modelCalls").unwrap_or(1).max(1),
        cost: grok_cost(usage),
        precision: grok_precision(usage),
    };
    run.valid().then_some(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    /// Grok's live answer (1.0.116): no `usage`, the turn in `_meta.usage`
    /// with the cache inside the input, one model row, a price in ticks.
    /// Read only when the adapter advertised itself, never by name.
    #[test]
    fn a_grok_turn_counts_its_meta_usage_only_when_advertised() {
        let usage = json!({"inputTokens":71730,"outputTokens":406,"totalTokens":72136,"cachedReadTokens":60928,"cacheCreationTokens":0,
            "reasoningTokens":307,"modelCalls":4,"apiDurationMs":7877,"costUsdTicks":545040000_u64,
            "modelUsage":{"grok-4.7-build":{"inputTokens":71730,"outputTokens":406,"totalTokens":72136,"cachedReadTokens":60928,"cacheCreationTokens":0,"reasoningTokens":307,"modelCalls":4}},
            "numTurns":2});
        let raw = json!({"stopReason":"end_turn","_meta":{"usage":usage,"inputTokens":24000,"outputTokens":100,"totalTokens":24100}});
        let response: PromptResponse = serde_json::from_value(raw.clone()).unwrap();
        let turn = from_response(&response, Profile::Generic, true).unwrap();
        assert_eq!(turn.source, "grok");
        assert_eq!(
            turn.tokens,
            TokenUsage {
                input_tokens: 10_802,
                output_tokens: 406,
                total_tokens: 72_136,
                cache_read_tokens: Some(60_928),
                cache_write_tokens: Some(0),
            }
        );
        assert_eq!(turn.models.len(), 1);
        assert_eq!(turn.models[0].model, "grok-4.7-build");
        assert_eq!(turn.models[0].tokens, turn.tokens);
        assert_eq!(turn.precision, Precision::Exact);
        let cost = turn.cost.clone().unwrap();
        assert!((cost.amount - 0.054_504).abs() < 1e-12 && cost.currency == "USD" && !cost.partial);
        assert!(turn.subagents.is_none());
        // The same adapter not advertised, or any other, counts nothing from `_meta.usage`.
        assert!(from_response(&response, Profile::Generic, false).is_none());
        assert!(from_response(&response, Profile::Codex, false).is_none());
        // A `usage` that is there wins, whatever was advertised.
        let mut with_usage = raw;
        with_usage["usage"] = json!({"inputTokens":1,"outputTokens":1,"totalTokens":2});
        let with_usage = from_response(&serde_json::from_value(with_usage).unwrap(), Profile::Generic, true).unwrap();
        assert_eq!((with_usage.source.as_str(), with_usage.tokens.total_tokens), ("acp", 2));
    }

    /// Unknown is never zero, and Grok's own marks are kept as marks.
    #[test]
    fn a_grok_shape_that_does_not_fit_is_unknown() {
        let good = json!({"inputTokens":48294,"outputTokens":608,"totalTokens":48902,"cachedReadTokens":25344,"cacheCreationTokens":0,"modelCalls":2,"usageIsIncomplete":true});
        let turn = grok_turn(&good).unwrap();
        assert_eq!(turn.precision, Precision::Incomplete);
        assert!(turn.cost.is_none(), "no ticks is no price, not zero");
        assert!(turn.models.is_empty());
        let run = grok_run(&json!({"inputTokens":23492,"outputTokens":226,"totalTokens":23718,"cachedReadTokens":13312,"cacheCreationTokens":0,"modelCalls":2,"costUsdTicks":283720000_u64,"costIsPartial":true})).unwrap();
        assert_eq!((run.calls, run.tokens.input_tokens), (2, 10_180));
        assert!(run.cost.as_ref().unwrap().partial);
        assert_eq!(
            grok_run(&json!({"inputTokens":10,"outputTokens":5,"totalTokens":15}))
                .unwrap()
                .calls,
            1
        );
        for bad in [
            json!({"inputTokens":10,"outputTokens":5,"totalTokens":16}),
            json!({"inputTokens":10,"outputTokens":5,"totalTokens":15,"cachedReadTokens":11}),
            json!({"inputTokens":0,"outputTokens":0,"totalTokens":0}),
            json!({"outputTokens":5,"totalTokens":5}),
        ] {
            assert!(grok_turn(&bad).is_none(), "{bad}");
            assert!(grok_run(&bad).is_none(), "{bad}");
        }
        let negative = json!({"inputTokens":10,"outputTokens":5,"totalTokens":15,"costUsdTicks":-5});
        assert!(grok_turn(&negative).unwrap().cost.is_none());
        let mut many = serde_json::Map::new();
        for i in 0..33 {
            many.insert(
                format!("m{i}"),
                json!({"inputTokens":1,"outputTokens":1,"totalTokens":2}),
            );
        }
        let turn = grok_turn(&json!({"inputTokens":10,"outputTokens":5,"totalTokens":15,"modelUsage":many})).unwrap();
        assert!(turn.models.is_empty() && turn.tokens.total_tokens == 15);
        let control = json!({"inputTokens":10,"outputTokens":5,"totalTokens":15,"modelUsage":{"a\u{7}":{"inputTokens":10,"outputTokens":5,"totalTokens":15}}});
        assert!(grok_turn(&control).unwrap().models.is_empty());
    }

    #[test]
    fn preserves_unknown_counts_and_rejects_invalid_or_foreign_model_metadata() {
        let raw = json!({"stopReason":"cancelled", "usage":{"inputTokens":10,"outputTokens":5,"totalTokens":35,"cachedReadTokens":20},
            "_meta":{"quota":{"model_usage":[{"model":"test","token_count":{"inputTokens":10,"cachedInputTokens":20,"cachedWriteTokens":0,"outputTokens":5,"totalTokens":35}}]}}});
        let response = serde_json::from_value(raw.clone()).unwrap();
        let usage = from_response(&response, Profile::Claude, false).unwrap();
        assert_eq!(usage.tokens.cache_write_tokens, None);
        assert_eq!(usage.models.len(), 1);
        assert!(
            from_response(&response, Profile::Generic, false)
                .unwrap()
                .models
                .is_empty()
        );
        let mut invalid = raw;
        invalid["usage"]["totalTokens"] = json!(1);
        assert!(from_response(&serde_json::from_value(invalid).unwrap(), Profile::Claude, false).is_none());
    }
    /// codex-acp 2.18.0 and claude-agent-acp 0.120.1 answer an ACP v2 client
    /// with no `usage`: the turn's count is `_meta.quota.token_count`, built
    /// from the same numbers the field held, so a turn counts as it did.
    #[test]
    fn a_verified_turn_without_usage_counts_its_quota_token_count() {
        let count = json!({"totalTokens":43093,"inputTokens":316,"cachedInputTokens":42752,"cacheWriteInputTokens":0,"outputTokens":25,"reasoningOutputTokens":0});
        let codex = json!({"stopReason":"end_turn","_meta":{"quota":{"token_count":count,"model_usage":[{"model":"gpt-5.2-codex","token_count":count}]}}});
        let usage = from_response(&serde_json::from_value(codex.clone()).unwrap(), Profile::Codex, false).unwrap();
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
        let newer = from_response(&serde_json::from_value(newer).unwrap(), Profile::Claude, false).unwrap();
        let older = from_response(&serde_json::from_value(older).unwrap(), Profile::Claude, false).unwrap();
        assert_eq!(newer, older);
        assert_eq!(newer.tokens.input_tokens, 200);
        assert_eq!(newer.tokens.cache_write_tokens, Some(200));

        // A `usage` that is there wins over the quota, as before; one that is
        // there but invalid is unknown, as before, whatever the quota says.
        let both = json!({"stopReason":"end_turn","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":2},"_meta":{"quota":{"token_count":count}}});
        let both = from_response(&serde_json::from_value(both).unwrap(), Profile::Claude, false).unwrap();
        assert_eq!(both.tokens.total_tokens, 2);
        let invalid =
            json!({"stopReason":"end_turn","usage":{"inputTokens":5,"outputTokens":5,"totalTokens":1},"_meta":meta});
        assert!(from_response(&serde_json::from_value(invalid).unwrap(), Profile::Claude, false).is_none());
        // A null `usage` is none: the quota counts.
        let null = json!({"stopReason":"end_turn","usage":null,"_meta":meta});
        assert_eq!(
            from_response(&serde_json::from_value(null).unwrap(), Profile::Claude, false).unwrap(),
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
                from_response(
                    &serde_json::from_value(response.clone()).unwrap(),
                    Profile::Codex,
                    false
                )
                .is_none(),
                "{response}"
            );
        }
        // A custom runtime, Grok included, gets standard counters only.
        assert!(from_response(&serde_json::from_value(codex).unwrap(), Profile::Generic, false).is_none());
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
