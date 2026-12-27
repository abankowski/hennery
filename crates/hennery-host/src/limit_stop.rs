//! A usage limit that ends an ACP v2 turn with a plain `end_turn`.
//!
//! Claude's adapter then says why only beside the turn: a `usage_update` whose
//! rate limit is `rejected`, and a `notice` of severity `error`. Only those
//! structured fields are read, never the notice's text.
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The updates that are the agent's work: after one of them the agent went on,
/// so an earlier rejection did not end the turn. A `tool_call_update` is work
/// while its call is `pending` or `in_progress` (v2 has no `tool_call` for a new
/// one), not when it closes a call. Every other kind is not work: the adapter
/// sends a `cursor_update` between the notice and the idle. Nor is a chunk of no
/// text, which the view does not show either.
fn is_work(update: &Value) -> bool {
    match update["sessionUpdate"].as_str() {
        Some("agent_message_chunk" | "agent_thought_chunk") => update["content"]["text"] != "",
        Some("agent_message" | "agent_thought" | "tool_call") => true,
        Some("tool_call_update") => matches!(update["status"].as_str(), Some("pending" | "in_progress")),
        _ => false,
    }
}

/// What the root session's updates say of a usage limit.
#[derive(Default)]
pub(crate) struct LimitStop {
    /// The plan windows the adapter last reported as rejected, by type.
    rejected: BTreeMap<String, Value>,
    /// The windows of the last confirmed stop, with their resets.
    confirmed: BTreeMap<String, i64>,
    /// An error notice came in this turn.
    notice: bool,
}

/// A limit that ended a turn: the turn's error, and the windows it names.
#[derive(Clone)]
pub(crate) struct Stop {
    pub error: String,
    windows: BTreeMap<String, i64>,
}

impl LimitStop {
    /// A turn begins at `now` (Unix seconds). The adapter reports a window only
    /// when it changes, so one that ended an earlier turn stays rejected until
    /// work or its reset. Any other rejection ends with its turn, as does one
    /// with no reset reported.
    pub fn begin(&mut self, now: i64) {
        self.notice = false;
        let confirmed = &self.confirmed;
        self.rejected
            .retain(|kind, window| resets_at(window).is_some_and(|at| at > now && confirmed.get(kind) == Some(&at)));
    }

    /// `stop` is why the last turn is recorded as failed. It is not when the
    /// turn was cancelled or reported an error of its own.
    pub fn confirm(&mut self, stop: Stop) {
        self.confirmed = stop.windows;
    }

    pub fn observe(&mut self, update: &Value) {
        if is_work(update) {
            self.rejected.clear();
            self.confirmed.clear();
            self.notice = false;
            return;
        }
        match update["sessionUpdate"].as_str() {
            Some("notice") if update["severity"] == "error" => self.notice = true,
            Some("usage_update") => {
                let window = &update["_meta"]["_claude/rateLimit"];
                // An event without a type reports extra usage, a window of its own.
                let kind = window["rateLimitType"].as_str().unwrap_or("overage");
                match window["status"].as_str() {
                    Some("rejected") if !on_extra_usage(kind, window) => {
                        self.rejected.insert(kind.into(), window.clone());
                    }
                    Some(_) => {
                        self.rejected.remove(kind);
                        self.confirmed.remove(kind);
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }

    /// Why a turn ends now, if a limit ended it. The error's data is what
    /// an adapter's own limit error carries, which the collector reads the reset
    /// from: the latest one, as every rejected window must have reset.
    pub fn stop(&self) -> Option<Stop> {
        let window = self.rejected.values().max_by_key(|window| resets_at(window))?;
        if !self.notice {
            return None;
        }
        let mut data = json!({"errorKind":"rate_limit","rateLimit":window});
        if let Some(at) = resets_at(window) {
            data["resetsAt"] = json!(at);
        }
        let reset = |(kind, window): (&String, &Value)| Some((kind.clone(), resets_at(window)?));
        Some(Stop {
            error: format!("Usage limit reached: {data}"),
            windows: self.rejected.iter().filter_map(reset).collect(),
        })
    }
}

/// The plan window is full, and the account's extra usage carries the work on.
/// Extra usage that is only available, or itself rejected, does not.
fn on_extra_usage(kind: &str, window: &Value) -> bool {
    kind != "overage"
        && window["overageStatus"] != "rejected"
        && (window["isUsingOverage"] == true || window["overageInUse"] == true)
}

fn resets_at(window: &Value) -> Option<i64> {
    window["resetsAt"].as_i64()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESET: i64 = 1_798_387_200;

    impl LimitStop {
        fn error(&self) -> Option<String> {
            self.stop().map(|stop| stop.error)
        }
        fn confirm_now(&mut self) {
            let stop = self.stop().unwrap();
            self.confirm(stop);
        }
    }

    fn window(status: &str, kind: &str, resets_at: Option<i64>) -> Value {
        json!({"sessionUpdate":"usage_update","used":1,"size":2,"_meta":{"_claude/rateLimit":{
            "status":status,"rateLimitType":kind,"resetsAt":resets_at}}})
    }
    fn rejected() -> Value {
        window("rejected", "seven_day", Some(RESET))
    }
    fn notice(severity: &str) -> Value {
        json!({"sessionUpdate":"notice","severity":severity,"title":"any words"})
    }
    fn after(updates: &[Value]) -> Option<String> {
        let mut stop = LimitStop::default();
        stop.begin(0);
        for update in updates {
            stop.observe(update);
        }
        stop.error()
    }
    fn data(error: &str) -> Value {
        serde_json::from_str(error.strip_prefix("Usage limit reached: ").unwrap()).unwrap()
    }

    #[test]
    fn a_rejected_window_and_an_error_notice_stop_the_turn_in_either_order() {
        for updates in [[rejected(), notice("error")], [notice("error"), rejected()]] {
            let error = data(&after(&updates).unwrap());
            assert_eq!(error["errorKind"], "rate_limit");
            assert_eq!(error["resetsAt"], RESET);
            assert_eq!(error["rateLimit"]["status"], "rejected");
            assert_eq!(error["rateLimit"]["rateLimitType"], "seven_day");
        }
    }

    #[test]
    fn either_signal_alone_is_not_a_stop() {
        assert_eq!(after(&[rejected()]), None);
        assert_eq!(after(&[notice("error")]), None);
        assert_eq!(after(&[rejected(), notice("warning")]), None);
        for status in ["allowed", "allowed_warning"] {
            assert_eq!(
                after(&[window(status, "seven_day", Some(RESET)), notice("error")]),
                None
            );
        }
    }

    #[test]
    fn only_a_later_report_of_the_same_window_withdraws_the_stop() {
        for status in ["allowed", "allowed_warning"] {
            let updates = |kind| [rejected(), notice("error"), window(status, kind, Some(RESET))];
            assert_eq!(after(&updates("seven_day")), None);
            assert!(after(&updates("five_hour")).is_some(), "another window");
            // Without a type the report is of extra usage alone.
            let mut untyped = updates("");
            let info = untyped[2].pointer_mut("/_meta/_claude~1rateLimit").unwrap();
            info.as_object_mut().unwrap().remove("rateLimitType");
            assert!(after(&untyped).is_some());
        }
        // A usage update without a rate limit says nothing about it.
        let plain = json!({"sessionUpdate":"usage_update","used":1,"size":2});
        assert!(after(&[rejected(), notice("error"), plain]).is_some());
    }

    #[test]
    fn a_full_window_is_no_stop_while_extra_usage_carries_the_work() {
        let with = |kind: &str, fields: Value| {
            let mut update = window("rejected", kind, Some(RESET));
            let info = update.pointer_mut("/_meta/_claude~1rateLimit").unwrap();
            for (key, value) in fields.as_object().unwrap() {
                info[key] = value.clone();
            }
            update
        };
        for fields in [
            json!({"isUsingOverage":true}),
            json!({"overageInUse":true,"overageStatus":"allowed_warning"}),
        ] {
            let carried = with("seven_day", fields);
            assert_eq!(after(&[carried.clone(), notice("error")]), None);
            assert_eq!(after(&[rejected(), carried, notice("error")]), None);
        }
        for refused in [
            with("seven_day", json!({"overageStatus":"allowed","isUsingOverage":false})),
            with("seven_day", json!({"isUsingOverage":true,"overageStatus":"rejected"})),
            with("overage", json!({"isUsingOverage":true})),
        ] {
            assert!(after(&[refused.clone(), notice("error")]).is_some(), "{refused}");
        }
    }

    #[test]
    fn work_after_the_signals_withdraws_the_stop() {
        for work in [
            json!({"sessionUpdate":"agent_message","messageId":"m","content":[]}),
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"on"}}),
            json!({"sessionUpdate":"agent_thought","messageId":"m","content":[]}),
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"on"}}),
            json!({"sessionUpdate":"tool_call","toolCallId":"t"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"pending"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"in_progress"}),
        ] {
            assert_eq!(after(&[rejected(), notice("error"), work.clone()]), None, "{work}");
            assert_eq!(after(&[rejected(), work.clone(), notice("error")]), None, "{work}");
        }
    }

    #[test]
    fn what_closes_or_describes_the_turn_is_not_work() {
        for other in [
            json!({"sessionUpdate":"cursor_update","cursorId":"c"}),
            json!({"sessionUpdate":"user_message","messageId":"u","content":[]}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"failed"}),
            json!({"sessionUpdate":"tool_call_update","toolCallId":"t","_meta":{}}),
            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
            json!({"sessionUpdate":"token_usage","usage":{}}),
            json!({"sessionUpdate":"state_update","state":"idle"}),
            json!({"sessionUpdate":"session_info_update","title":"t"}),
            json!({"sessionUpdate":"a_later_kind"}),
        ] {
            assert!(
                after(&[rejected(), notice("error"), other.clone()]).is_some(),
                "{other}"
            );
        }
    }

    #[test]
    fn the_latest_reset_of_the_rejected_windows_counts() {
        let updates = [
            window("rejected", "seven_day", Some(RESET)),
            window("rejected", "five_hour", Some(RESET - 60)),
            notice("error"),
        ];
        let error = data(&after(&updates).unwrap());
        assert_eq!(error["resetsAt"], RESET);
        assert_eq!(error["rateLimit"]["rateLimitType"], "seven_day");
    }

    #[test]
    fn no_reported_reset_leaves_the_time_out() {
        let error = after(&[window("rejected", "seven_day", None), notice("error")]).unwrap();
        assert!(data(&error).get("resetsAt").is_none(), "{error}");
    }

    #[test]
    fn a_rejection_lasts_into_the_next_turn_until_its_reset_but_a_notice_does_not() {
        let mut stop = LimitStop::default();
        stop.begin(0);
        stop.observe(&rejected());
        stop.observe(&notice("error"));
        stop.confirm_now();
        stop.begin(RESET - 1);
        assert_eq!(stop.error(), None, "the notice was the last turn's");
        stop.observe(&notice("error"));
        assert!(
            stop.error().is_some(),
            "the adapter reports a window only when it changes"
        );
        stop.begin(RESET);
        stop.observe(&notice("error"));
        assert_eq!(stop.error(), None, "the window has reset");
    }

    /// A cancelled turn, or one that failed by itself, has the signals and is
    /// not confirmed; one without the notice was not stopped.
    #[test]
    fn only_the_windows_of_a_confirmed_stop_last_into_the_next_turn() {
        let next = |stop: &mut LimitStop| {
            stop.begin(1);
            stop.observe(&notice("error"));
            stop.error()
        };
        for updates in [vec![rejected()], vec![rejected(), notice("error")]] {
            let mut stop = LimitStop::default();
            stop.begin(0);
            updates.iter().for_each(|update| stop.observe(update));
            assert_eq!(next(&mut stop), None, "{updates:?}");
        }
        let stopped = || {
            let mut stop = LimitStop::default();
            stop.begin(0);
            stop.observe(&rejected());
            stop.observe(&notice("error"));
            stop.confirm_now();
            stop
        };
        let mut stop = stopped();
        assert!(next(&mut stop).is_some());
        assert!(next(&mut stop).is_some(), "an unconfirmed turn does not withdraw it");
        // Another window rejected later was no part of that stop.
        let mut stop = stopped();
        stop.begin(1);
        stop.observe(&window("rejected", "five_hour", Some(RESET + 60)));
        assert_eq!(
            data(&next(&mut stop).unwrap())["rateLimit"]["rateLimitType"],
            "seven_day"
        );
        // Withdrawn, or with another reset, a rejection is a new one.
        for (update, reset) in [
            (window("allowed", "seven_day", Some(RESET)), RESET),
            (json!({"sessionUpdate":"tool_call","toolCallId":"t"}), RESET),
            (json!({"sessionUpdate":"a_later_kind"}), RESET + 60),
        ] {
            let mut stop = stopped();
            stop.begin(1);
            stop.observe(&update);
            stop.observe(&window("rejected", "seven_day", Some(reset)));
            assert_eq!(next(&mut stop), None, "{update}");
        }
    }

    #[test]
    fn an_empty_chunk_is_not_work() {
        for kind in ["agent_message_chunk", "agent_thought_chunk"] {
            let empty = json!({"sessionUpdate":kind,"messageId":"m","content":{"type":"text","text":""}});
            assert!(after(&[rejected(), notice("error"), empty]).is_some(), "{kind}");
            let image = json!({"sessionUpdate":kind,"messageId":"m","content":{"type":"image","data":"x"}});
            assert_eq!(after(&[rejected(), notice("error"), image]), None, "{kind}");
        }
    }

    /// An API error's notice in the turn after a limit is not that limit again.
    #[test]
    fn an_unrelated_error_in_the_next_turn_is_not_an_earlier_limit() {
        for (resets_at, now) in [(None, 1), (Some(RESET), RESET), (Some(RESET), RESET + 60)] {
            let mut stop = LimitStop::default();
            stop.begin(0);
            stop.observe(&window("rejected", "seven_day", resets_at));
            stop.observe(&notice("error"));
            assert!(stop.error().is_some());
            stop.confirm_now();
            stop.begin(now);
            stop.observe(&notice("error"));
            assert_eq!(stop.error(), None, "{resets_at:?} {now}");
        }
        let mut stop = LimitStop::default();
        stop.begin(0);
        stop.observe(&rejected());
        stop.observe(&notice("error"));
        stop.confirm_now();
        stop.begin(1);
        stop.observe(&json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"on"}}));
        stop.observe(&notice("error"));
        assert_eq!(stop.error(), None, "the agent worked again before the error");
    }
}
