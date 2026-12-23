//! Shared by transcript actions and the collector's automatic continuation.
//! Only inspect the rejected meter, never unrelated quota windows.
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn iso(text: &str) -> Option<i64> {
    let date = OffsetDateTime::parse(text, &Rfc3339).ok()?;
    i64::try_from(date.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

fn absolute(value: &Value) -> Option<i64> {
    if let Some(text) = value.as_str()
        && let Some(ms) = iso(text)
    {
        return Some(ms);
    }
    let n = value.as_i64().or_else(|| value.as_str()?.parse().ok())?;
    match n {
        1..=999_999_999_999 => Some(n * 1000),
        1_000_000_000_000..=253_402_300_799_999 => Some(n),
        _ => None,
    }
}

fn after(ts: &str, seconds: f64) -> Option<i64> {
    if !seconds.is_finite() || seconds <= 0.0 {
        return None;
    }
    iso(ts)?.checked_add((seconds * 1000.).ceil() as i64)
}

fn structured(data: &Value, ts: &str, limited: bool) -> Option<i64> {
    let obj = data.as_object()?;
    if data["status"] == "allowed" {
        return None;
    }
    let limited = limited
        || ["errorKind", "error_kind", "code", "type", "status"].iter().any(|key| {
            let v = &data[*key];
            v == 429
                || v.as_str().is_some_and(|s| {
                    matches!(
                        s.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
                        "429"
                            | "ratelimit"
                            | "ratelimited"
                            | "ratelimitexceeded"
                            | "usagelimitreached"
                            | "quotaexceeded"
                    )
                })
        });
    if limited {
        if let Some(ms) = ["resetsAt", "resets_at", "resetAt", "reset_at"]
            .iter()
            .find_map(|k| absolute(obj.get(*k)?))
        {
            return Some(ms);
        }
        if let Some(ms) = [
            "retryAfterSeconds",
            "retry_after_seconds",
            "resets_in_seconds",
            "retry_after",
        ]
        .iter()
        .find_map(|k| after(ts, obj.get(*k)?.as_f64()?))
        {
            return Some(ms);
        }
    }
    ["data", "error", "rateLimit", "rate_limit"].iter().find_map(|key| {
        let nested = obj.get(*key)?;
        let meter = matches!(*key, "rateLimit" | "rate_limit") && nested["status"] == "rejected";
        structured(nested, ts, limited || meter)
    })
}

/// ACP formats optional error data as JSON following the message. Relative
/// delays are anchored to the stored event time, including on replay.
pub fn reset_at_ms(error: &str, ts: &str) -> Option<i64> {
    let (message, json) = error.split_at(error.find('{').unwrap_or(error.len()));
    let lower = message.to_ascii_lowercase();
    let limited = ["rate limit", "usage limit", "quota exceeded", "too many requests"]
        .iter()
        .any(|s| lower.contains(s))
        || lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| s == "429");
    if let Ok(data) = serde_json::from_str(json)
        && let Some(ms) = structured(&data, ts, limited)
    {
        return Some(ms);
    }
    if !limited {
        return None;
    }
    for prefix in ["resets at ", "reset at ", "resets ", "try again at ", "retry at "] {
        if let Some((i, _)) = lower.match_indices(prefix).next()
            && let Some(word) = message[i + prefix.len()..].split_whitespace().next()
            && let Some(ms) = iso(word.trim_end_matches(['.', ',']))
        {
            return Some(ms);
        }
    }
    for prefix in ["try again in ", "retry in ", "retry after ", "resets in "] {
        if let Some((_, rest)) = lower.split_once(prefix) {
            let end = rest.find(|c: char| !c.is_ascii_digit() && c != '.')?;
            let unit = rest[end..]
                .trim_start()
                .split(|c: char| !c.is_ascii_alphabetic())
                .next()?;
            if matches!(unit, "s" | "second" | "seconds") {
                return after(ts, rest[..end].parse().ok()?);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejected_meter_or_explicit_retry_time() {
        let ts = "2026-12-23T19:00:00Z";
        for error in [
            r#"You've hit your 5-hour limit · resets 8pm (UTC): {"errorKind":"rate_limit","resetsAt":"2026-12-23T20:00:00.000Z","rateLimit":{"status":"rejected","resetsAt":1798056000,"unifiedWindows":{"seven_day":{"status":"allowed","resetsAt":1798387200}}}}"#,
            r#"{"error":{"type":"usage_limit_reached","resets_at":1798056000}}"#,
            r#"{"rateLimit":{"status":"rejected","resetsAt":1798056000000}}"#,
            r#"{"code":429,"data":{"retry_after_seconds":3600}}"#,
            "Usage limit reached. Try again at 2026-12-23T21:00:00+01:00.",
            "429 Too many requests. Retry after 3600 seconds.",
        ] {
            assert_eq!(reset_at_ms(error, ts), Some(1798056000000), "{error}");
        }
        for error in [
            r#"{"status":"allowed","resetsAt":1798056000}"#,
            r#"{"resetsAt":1798056000}"#,
            "Usage limit reached. Try again at 8pm.",
            "invalid {",
        ] {
            assert_eq!(reset_at_ms(error, ts), None);
        }
    }
}
