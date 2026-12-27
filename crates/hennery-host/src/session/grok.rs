//! Grok Build's ACP v1 extensions. Only project task metadata into the outbox.
//! Completion frames also carry terminal output and host paths; a subagent's
//! end carries its result's text, a wake's queue change an internal reminder.
//! Neither leaves this module (Grok usage design 2026-12-27).
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};
use tokio::time::Instant;

/// A subagent or a pending wake without any signal for this long is given
/// up: its row turns `unknown` and it blocks parking no more. Grok reports
/// a subagent's progress every few seconds, so this is generous.
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

const SUBAGENT: &str = "subagent:";
const WAKE: &str = "wake:";

/// The subagents Grok runs in the background and the wakes it owes after
/// them, each with its last signal. Grok's `background_tasks` lists
/// commands only, so this is the host's only knowledge of them.
#[derive(Debug, Default)]
pub(crate) struct GrokWork {
    watched: BTreeMap<String, Watched>,
    /// `subagent_id` → `child_session_id`, for a progress report that names
    /// only the former.
    children: BTreeMap<String, String>,
}
#[derive(Debug)]
struct Watched {
    last_signal: Instant,
    title: String,
}

fn text(value: &Value, cap: usize) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(cap).collect())
}
fn clean(s: &str) -> bool {
    !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control)
}
/// Grok's `subagent_finished.status` as a row status; an unknown word is no
/// evidence of success.
fn finished_status(status: Option<&str>) -> &'static str {
    match status {
        Some("completed" | "succeeded" | "success") => "succeeded",
        Some("failed" | "error" | "errored") => "failed",
        Some("cancelled" | "canceled" | "aborted") => "cancelled",
        _ => "unknown",
    }
}
fn stop_reason(status: &str) -> Option<&'static str> {
    match status {
        "succeeded" => Some("end_turn"),
        "failed" => Some("error"),
        "cancelled" => Some("cancelled"),
        _ => None,
    }
}
fn rows(session: &str, replay: bool, rows: Vec<Value>) -> Value {
    json!({"sessionId":session,"update":{"sessionUpdate":"grok_background_tasks","full":false,"replay":replay,"tasks":rows}})
}
fn row(id: &str, kind: &str, title: &str, status: &str) -> Value {
    let mut row = json!({"id":id,"kind":kind,"status":status});
    if !title.is_empty() {
        row["title"] = json!(title);
    }
    row
}
fn subagent_update(session: &str, child: &str, title: Option<&str>, description: Option<&str>, state: Value) -> Value {
    let mut update = json!({"sessionUpdate":"subagent_update","sessionId":child,"state":state});
    if let Some(title) = title {
        update["title"] = json!(title);
    }
    if let Some(description) = description {
        update["description"] = json!(description);
    }
    json!({"sessionId":session,"update":update})
}

impl GrokWork {
    pub fn is_empty(&self) -> bool {
        self.watched.is_empty()
    }
    /// When the oldest signal reaches the ceiling.
    pub fn next_deadline(&self) -> Option<Instant> {
        self.watched.values().map(|w| w.last_signal + STALE_AFTER).min()
    }
    fn child_of<'a>(&'a self, u: &'a Value) -> Option<String> {
        if let Some(child) = u["child_session_id"].as_str().filter(|id| clean(id)) {
            return Some(child.into());
        }
        let subagent = u["subagent_id"].as_str()?;
        self.children.get(subagent).cloned()
    }
    fn spawn(&mut self, session: &str, child: &str, u: &Value, now: Instant) -> Vec<Value> {
        let description = text(&u["description"], 512);
        let kind = text(&u["subagent_type"], 128);
        if let Some(subagent) = u["subagent_id"].as_str().filter(|id| clean(id)) {
            if self.children.len() >= 256 {
                self.children.clear();
            }
            self.children.insert(subagent.into(), child.into());
        }
        let title = description.clone().unwrap_or_default();
        self.watched.insert(
            format!("{SUBAGENT}{child}"),
            Watched {
                last_signal: now,
                title: title.clone(),
            },
        );
        vec![
            rows(session, false, vec![row(child, "subagent", &title, "running")]),
            subagent_update(
                session,
                child,
                kind.as_deref().or(Some("Subagent")),
                description.as_deref(),
                json!({"state":"running"}),
            ),
        ]
    }
    /// A Grok notification as the frames the collector reads: background
    /// rows (`kind` subagent or wake, a run's `usage`) and the subagent's
    /// entry in the conversation. Replayed forms (`_x.ai/session/update`)
    /// give rows that resolve known work and start none. Nothing of the
    /// result's text, the context size or the queue goes out.
    pub fn notification(&mut self, method: &str, params: &Value, now: Instant) -> Vec<Value> {
        let replay = method == "_x.ai/session/update";
        if method != "_x.ai/session_notification" && !replay {
            return Vec::new();
        }
        let Some(session) = params["sessionId"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        let u = &params["update"];
        match u["sessionUpdate"].as_str() {
            Some("subagent_spawned") => {
                let Some(child) = u["child_session_id"].as_str().filter(|id| clean(id)) else {
                    return Vec::new();
                };
                if replay {
                    return vec![rows(session, true, vec![row(child, "subagent", "", "running")])];
                }
                self.spawn(session, child, u, now)
            }
            Some("subagent_progress") => {
                if replay {
                    return Vec::new();
                }
                let Some(child) = self.child_of(u) else {
                    return Vec::new();
                };
                match self.watched.get_mut(&format!("{SUBAGENT}{child}")) {
                    Some(watched) => {
                        watched.last_signal = now;
                        Vec::new()
                    }
                    // Given up at the ceiling, or never announced: it runs.
                    None => self.spawn(session, &child, u, now),
                }
            }
            Some("subagent_finished") => {
                let Some(child) = self.child_of(u) else {
                    return Vec::new();
                };
                let status = finished_status(u["status"].as_str());
                if replay {
                    return vec![rows(session, true, vec![row(&child, "subagent", "", status)])];
                }
                let title = self
                    .watched
                    .remove(&format!("{SUBAGENT}{child}"))
                    .map(|w| w.title)
                    .unwrap_or_default();
                let mut tasks = vec![row(&child, "subagent", &title, status)];
                if u["will_wake"] == true {
                    let title = if title.is_empty() {
                        "Continuing after a subagent".to_string()
                    } else {
                        format!("Continuing after: {title}")
                    };
                    self.watched.insert(
                        format!("{WAKE}{child}"),
                        Watched {
                            last_signal: now,
                            title: title.clone(),
                        },
                    );
                    tasks.push(row(&child, "wake", &title, "running"));
                }
                let mut state = json!({"state":"idle"});
                if let Some(reason) = stop_reason(status) {
                    state["stopReason"] = json!(reason);
                }
                vec![
                    rows(session, false, tasks),
                    subagent_update(session, &child, None, None, state),
                ]
            }
            Some("turn_completed") if !replay => {
                let usage = crate::usage::grok_run(&u["usage"]).and_then(|run| serde_json::to_value(run).ok());
                let subagent = format!("{SUBAGENT}{session}");
                if let Some(watched) = self.watched.get_mut(&subagent) {
                    // A child's turn: its usage, on its own session.
                    watched.last_signal = now;
                    let Some(usage) = usage else {
                        return Vec::new();
                    };
                    let mut task = row(session, "subagent", &watched.title, "running");
                    task["usage"] = usage;
                    return vec![rows(session, false, vec![task])];
                }
                // The root's turn: the wakes it owed are paid. A prompt's own
                // turn owes none and projects nothing: its response counts.
                let wakes: Vec<String> = self.watched.keys().filter(|k| k.starts_with(WAKE)).cloned().collect();
                if wakes.is_empty() {
                    return Vec::new();
                }
                let tasks = wakes
                    .into_iter()
                    .map(|key| {
                        let watched = self.watched.remove(&key).expect("listed");
                        let child = &key[WAKE.len()..];
                        let mut task = row(child, "wake", &watched.title, "succeeded");
                        if let Some(usage) = &usage {
                            task["usage"] = usage.clone();
                        }
                        task
                    })
                    .collect();
                vec![rows(session, false, tasks)]
            }
            _ => Vec::new(),
        }
    }
    /// The work without a signal for `STALE_AFTER`: given up as `unknown`.
    /// Its row stops it from blocking parking and the collector closes the
    /// entry; a later signal makes it run again (`notification`).
    pub fn expire(&mut self, session: &str, now: Instant) -> Vec<Value> {
        let stale: Vec<String> = self
            .watched
            .iter()
            .filter(|(_, w)| now.duration_since(w.last_signal) >= STALE_AFTER)
            .map(|(k, _)| k.clone())
            .collect();
        if stale.is_empty() {
            return Vec::new();
        }
        let mut tasks = Vec::new();
        let mut entries = Vec::new();
        for key in stale {
            let watched = self.watched.remove(&key).expect("listed");
            if let Some(child) = key.strip_prefix(SUBAGENT) {
                tasks.push(row(child, "subagent", &watched.title, "unknown"));
                entries.push(subagent_update(session, child, None, None, json!({"state":"idle"})));
            } else if let Some(child) = key.strip_prefix(WAKE) {
                tasks.push(row(child, "wake", &watched.title, "unknown"));
            }
        }
        let mut out = vec![rows(session, false, tasks)];
        out.extend(entries);
        out
    }
}

fn task(row: &Value, status: &str) -> Option<Value> {
    let id = row["task_id"].as_str().filter(|id| !id.is_empty() && id.len() <= 512)?;
    let title = ["description", "display_command", "command"]
        .iter()
        .filter_map(|key| row[*key].as_str())
        .find(|s| !s.is_empty())
        .unwrap_or("Background task");
    let status = match status {
        "running" => "running",
        "cancelled" => "cancelled",
        "failed" => "failed",
        "completed" if !row["signal"].is_null() || row["exit_code"].as_i64().is_some_and(|code| code != 0) => "failed",
        "completed" => "succeeded",
        _ => return None,
    };
    Some(json!({"id":id,"title":title.chars().take(512).collect::<String>(),"status":status}))
}

/// Grok's command tasks (`task_backgrounded`, `task_completed`,
/// `background_tasks`) as one `grok_background_tasks` update. Subagents and
/// wakes are `GrokWork`'s; `project` joins the two.
pub(super) fn notification(method: &str, params: &Value) -> Option<Value> {
    let session = params["sessionId"].as_str().filter(|id| !id.is_empty())?;
    let u = &params["update"];
    let replay = method == "_x.ai/session/update";
    let (full, tasks) = match (method, u["sessionUpdate"].as_str()?) {
        ("_x.ai/task_backgrounded", "task_backgrounded") => (false, vec![task(u, "running")?]),
        ("_x.ai/task_completed", "task_completed") => {
            let row = &u["task_snapshot"];
            (false, vec![task(row, "completed")?])
        }
        ("_x.ai/session_notification" | "_x.ai/session/update", "background_tasks") => {
            let tasks = u["tasks"]
                .as_array()?
                .iter()
                .map(|row| task(row, row["status"].as_str()?))
                .collect::<Option<Vec<_>>>()?;
            // Old snapshots can supply missing outcomes, never current membership.
            (!replay && !u["truncated"].as_bool().unwrap_or(false), tasks)
        }
        _ => return None,
    };
    Some(
        json!({"sessionId":session,"update":{"sessionUpdate":"grok_background_tasks",
        "full":full,"replay":replay,"tasks":tasks}}),
    )
}

/// Everything the host projects from a Grok notification: its command
/// tasks and, through `work`, its subagents, wakes and their usage.
pub(super) fn project(work: &mut GrokWork, method: &str, params: &Value, now: Instant) -> Vec<Value> {
    let mut out: Vec<Value> = notification(method, params).into_iter().collect();
    out.extend(work.notification(method, params, now));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp_activity::Activity;

    fn spawned(child: &str, description: &str) -> Value {
        json!({"sessionId":"root","update":{"sessionUpdate":"subagent_spawned","subagent_id":"sa-1","attempt_id":"at-1",
            "child_session_id":child,"description":description,"subagent_type":"explorer","model":"grok-4.7-build"}})
    }
    fn finished(child: &str, status: &str, will_wake: bool) -> Value {
        json!({"sessionId":"root","update":{"sessionUpdate":"subagent_finished","subagent_id":"sa-1","attempt_id":"at-1",
            "child_session_id":child,"status":status,"tool_calls":3,"turns":1,"duration_ms":33000,"tokens_used":23421,
            "output":"secret result text","will_wake":will_wake}})
    }
    fn completed(session: &str) -> Value {
        json!({"sessionId":session,"update":{"sessionUpdate":"turn_completed","prompt_id":"p-2","usage":{
            "inputTokens":23492,"outputTokens":226,"totalTokens":23718,"cachedReadTokens":13312,"cacheCreationTokens":0,
            "modelCalls":2,"costUsdTicks":283720000_u64,"modelUsage":{"grok-4.7-build":{"inputTokens":23492,"outputTokens":226,"totalTokens":23718,"cachedReadTokens":13312,"cacheCreationTokens":0}}}}})
    }
    fn live(activity: &mut Activity, params: Value, now: Instant) -> Vec<Value> {
        let out = project(&mut activity.grok, "_x.ai/session_notification", &params, now);
        for payload in &out {
            if payload["sessionId"] == "root" {
                activity.observe(payload);
            }
        }
        out
    }
    fn tasks(payload: &Value) -> &Vec<Value> {
        assert_eq!(payload["update"]["sessionUpdate"], "grok_background_tasks");
        payload["update"]["tasks"].as_array().unwrap()
    }

    /// A background subagent holds the session from its spawn to its end,
    /// as a row of kind subagent and an entry in the conversation; its
    /// result's text and its context size never leave the host.
    #[test]
    fn a_subagent_blocks_parking_from_spawn_to_finish_and_leaves_no_output() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        let out = live(&mut activity, spawned("child-1", "Find the callers of foo"), t0);
        assert_eq!(out.len(), 2);
        let row = &tasks(&out[0])[0];
        assert_eq!(row["id"], "child-1");
        assert_eq!(row["kind"], "subagent");
        assert_eq!(row["title"], "Find the callers of foo");
        assert_eq!(row["status"], "running");
        assert_eq!(out[0]["update"]["replay"], false);
        let entry = &out[1]["update"];
        assert_eq!(entry["sessionUpdate"], "subagent_update");
        assert_eq!(entry["sessionId"], "child-1");
        assert_eq!(entry["title"], "explorer");
        assert_eq!(entry["description"], "Find the callers of foo");
        assert_eq!(entry["state"]["state"], "running");
        assert!(activity.blocks_parking());
        assert!(!activity.foreground_busy());
        // A full command snapshot says nothing about subagents.
        let snapshot = notification(
            "_x.ai/session_notification",
            &json!({"sessionId":"root","update":{"sessionUpdate":"background_tasks","tasks":[]}}),
        )
        .unwrap();
        assert_eq!(snapshot["update"]["full"], true);
        activity.observe(&snapshot);
        assert!(activity.blocks_parking());
        // Progress is a signal, not a frame.
        let progress = json!({"sessionId":"root","update":{"sessionUpdate":"subagent_progress","subagent_id":"sa-1","child_session_id":"child-1","message":"secret"}});
        assert!(live(&mut activity, progress, t0 + Duration::from_secs(8)).is_empty());
        let out = live(
            &mut activity,
            finished("child-1", "completed", false),
            t0 + Duration::from_secs(40),
        );
        assert_eq!(out.len(), 2);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("subagent"), Some("succeeded"))
        );
        assert_eq!(row["title"], "Find the callers of foo");
        assert_eq!(
            out[1]["update"]["state"],
            json!({"state":"idle","stopReason":"end_turn"})
        );
        for payload in &out {
            let text = payload.to_string();
            assert!(
                !text.contains("secret") && !text.contains("23421") && !text.contains("tokens_used"),
                "{text}"
            );
        }
        assert!(!activity.blocks_parking());
        assert!(activity.grok.next_deadline().is_none());
        // Other statuses: failed and cancelled are evidence, a new word is not.
        for (status, expected, reason) in [
            ("failed", "failed", Some("error")),
            ("cancelled", "cancelled", Some("cancelled")),
            ("timeout", "unknown", None),
        ] {
            let mut work = GrokWork::default();
            work.notification("_x.ai/session_notification", &spawned("c", "x"), t0);
            let out = work.notification("_x.ai/session_notification", &finished("c", status, false), t0);
            assert_eq!(tasks(&out[0])[0]["status"], expected, "{status}");
            assert_eq!(out[1]["update"]["state"]["stopReason"].as_str(), reason, "{status}");
        }
    }

    /// A child's `turn_completed` is its usage on its own session; a wake
    /// holds the session until the root's `turn_completed`, which pays it
    /// with its usage. A root turn with no wake owed projects nothing.
    #[test]
    fn a_wake_holds_parking_until_the_roots_turn_completed_and_carries_its_usage() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        live(&mut activity, spawned("child-1", "Find the callers of foo"), t0);
        let out = live(&mut activity, completed("child-1"), t0 + Duration::from_secs(30));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["sessionId"], "child-1");
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("subagent"), Some("running"))
        );
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 23718);
        assert_eq!(row["usage"]["tokens"]["input_tokens"], 10180);
        assert_eq!(row["usage"]["calls"], 2);
        assert_eq!(row["usage"]["cost"]["amount"], 0.028372);
        assert_eq!(row["usage"]["models"][0]["model"], "grok-4.7-build");
        let out = live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(31),
        );
        let rows = tasks(&out[0]);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["status"], "succeeded");
        assert_eq!(
            (
                rows[1]["id"].as_str(),
                rows[1]["kind"].as_str(),
                rows[1]["status"].as_str()
            ),
            (Some("child-1"), Some("wake"), Some("running"))
        );
        assert_eq!(rows[1]["title"], "Continuing after: Find the callers of foo");
        assert!(activity.blocks_parking(), "the wake is owed");
        // The queue change that carries the reminder is never projected.
        let queue = project(
            &mut activity.grok,
            "_x.ai/queue/changed",
            &json!({"sessionId":"root","runningPromptId":"p-2","runningText":"secret reminder"}),
            t0,
        );
        assert!(queue.is_empty());
        let out = live(&mut activity, completed("root"), t0 + Duration::from_secs(34));
        assert_eq!(out.len(), 1);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("wake"), Some("succeeded"))
        );
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 23718);
        assert!(!activity.blocks_parking());
        // A prompt's own turn owes no wake: its response counts.
        assert!(live(&mut activity, completed("root"), t0 + Duration::from_secs(60)).is_empty());
        // A child's turn without a usage that fits projects nothing.
        live(&mut activity, spawned("child-2", "x"), t0);
        let bad = json!({"sessionId":"child-2","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":5}}});
        assert!(live(&mut activity, bad, t0).is_empty());
    }

    /// Fifteen minutes without a signal gives a subagent (or a wake) up as
    /// unknown; a signal after that makes it run again.
    #[test]
    fn the_ceiling_releases_a_quiet_subagent_and_progress_reopens_it() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        live(&mut activity, spawned("child-1", "Find the callers of foo"), t0);
        assert_eq!(activity.grok.next_deadline(), Some(t0 + STALE_AFTER));
        assert!(
            activity
                .grok
                .expire("root", t0 + STALE_AFTER - Duration::from_secs(1))
                .is_empty()
        );
        let out = activity.grok.expire("root", t0 + STALE_AFTER);
        assert_eq!(out.len(), 2);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("subagent"), Some("unknown"))
        );
        assert_eq!(out[1]["update"]["state"], json!({"state":"idle"}));
        assert!(!activity.blocks_parking());
        assert!(activity.grok.next_deadline().is_none());
        // Progress for the given-up subagent: it runs, as announced again.
        let progress = json!({"sessionId":"root","update":{"sessionUpdate":"subagent_progress","subagent_id":"sa-1"}});
        let out = live(&mut activity, progress, t0 + STALE_AFTER + Duration::from_secs(5));
        assert_eq!(out.len(), 2);
        assert_eq!(tasks(&out[0])[0]["status"], "running");
        assert_eq!(tasks(&out[0])[0]["id"], "child-1", "named by the subagent id alone");
        assert!(activity.blocks_parking());
        // A wake expires the same way.
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + STALE_AFTER + Duration::from_secs(6),
        );
        let out = activity
            .grok
            .expire("root", t0 + STALE_AFTER * 2 + Duration::from_secs(6));
        assert_eq!(out.len(), 1);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["kind"].as_str(), row["status"].as_str()),
            (Some("wake"), Some("unknown"))
        );
        assert!(!activity.blocks_parking());
    }

    /// The replayed form resolves known work and starts none; usage from a
    /// replay is not a run of this attachment.
    #[test]
    fn replay_projects_rows_that_start_nothing() {
        let mut work = GrokWork::default();
        let t0 = Instant::now();
        let out = work.notification("_x.ai/session/update", &spawned("child-1", "x"), t0);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0]["update"]["replay"], true);
        assert_eq!(tasks(&out[0])[0]["status"], "running");
        assert!(tasks(&out[0])[0].get("title").is_none());
        assert!(work.is_empty());
        let out = work.notification("_x.ai/session/update", &finished("child-1", "completed", true), t0);
        assert_eq!(out.len(), 1);
        assert_eq!(tasks(&out[0])[0]["status"], "succeeded");
        assert_eq!(tasks(&out[0]).len(), 1, "no wake from a replay");
        assert!(
            work.notification("_x.ai/session/update", &completed("child-1"), t0)
                .is_empty()
        );
        assert!(
            work.notification(
                "_x.ai/session/update",
                &json!({"sessionId":"root","update":{"sessionUpdate":"subagent_progress","subagent_id":"sa-1"}}),
                t0
            )
            .is_empty()
        );
        // A spawn without a child session id names nothing.
        assert!(
            work.notification(
                "_x.ai/session_notification",
                &json!({"sessionId":"root","update":{"sessionUpdate":"subagent_spawned","subagent_id":"sa-9"}}),
                t0
            )
            .is_empty()
        );
    }

    #[test]
    fn background_work_blocks_parking_until_completion_and_drops_output() {
        let mut activity = Activity::default();
        let event = |method, update| notification(method, &json!({"sessionId":"s","update":update})).unwrap();
        let start = event(
            "_x.ai/task_backgrounded",
            json!({"sessionUpdate":"task_backgrounded","task_id":"a","command":"sleep 4"}),
        );
        activity.observe(&start);
        assert!(activity.blocks_parking());
        assert!(!activity.foreground_busy());
        let snapshot = json!({"sessionUpdate":"background_tasks","tasks":[],"truncated":true});
        activity.observe(&event("_x.ai/session_notification", snapshot));
        assert!(activity.blocks_parking());
        let done = event(
            "_x.ai/task_completed",
            json!({"sessionUpdate":"task_completed","task_snapshot":{
            "task_id":"a","exit_code":1,"output":"secret","output_file":"secret","cwd":"secret"}}),
        );
        assert!(!done.to_string().contains("secret"));
        assert_eq!(done["update"]["tasks"][0]["status"], "failed");
        activity.observe(&done);
        assert!(!activity.blocks_parking());
        let old = json!({"sessionUpdate":"background_tasks","tasks":[{"task_id":"a","status":"running"}]});
        activity.observe(&event("_x.ai/session/update", old.clone()));
        assert!(!activity.blocks_parking());
        activity.observe(&event("_x.ai/session_notification", old));
        assert!(activity.blocks_parking());
        activity.observe(&event(
            "_x.ai/session_notification",
            json!({"sessionUpdate":"background_tasks","tasks":[]}),
        ));
        assert!(!activity.blocks_parking());
    }
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires GROK_BIN, Grok login and a live model turn in a temporary directory"]
async fn grok_live_background_task() {
    use super::{HomeRecorder, SessionCmd, SessionOptions};
    use crate::{
        agent_home::Registry,
        outbox::Outbox,
        runtime::agents::{Agents, GROK},
        uplink::Uplink,
    };
    use hennery_proto::frames::{HostFrame, SessionBody};
    use std::{collections::BTreeMap, time::Duration};

    let dir = tempfile::tempdir().unwrap();
    let mut agents = Agents::default();
    let path = std::env::var_os("GROK_BIN").unwrap();
    agents.add_standalone(&BTreeMap::from([(GROK.into(), path.into())]));
    let (uplink, _replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    let options = SessionOptions {
        home: Some(HomeRecorder {
            agent: GROK.into(),
            registry: Registry::open_in_memory().unwrap().into(),
        }),
        ..Default::default()
    };
    let handle = super::spawn(
        uplink.clone(),
        "start".into(),
        "s".into(),
        agents.agents.remove(GROK).unwrap(),
        dir.path().to_owned(),
        options,
    );
    let run = async {
        let mut prompted = false;
        let mut seen = 0;
        let mut started = None;
        loop {
            let frames = uplink.pending().unwrap();
            for frame in &frames[seen..] {
                let HostFrame::Session { body, .. } = frame else {
                    continue;
                };
                match body {
                    SessionBody::SessionStarted { .. } if !prompted => {
                        prompted = true;
                        let prompt = "Run exactly the command sleep 5 as a background shell task with yield_time_ms 0. Do nothing else. Reply only STARTED.";
                        assert!(handle.send(SessionCmd::Prompt {
                            plugin_context: None,
                            request_id: "prompt".into(),
                            turn_id: "turn".into(),
                            content: vec![json!({"type":"text","text":prompt})],
                        }));
                    }
                    SessionBody::AcpUpdate { payload, .. }
                        if payload["update"]["sessionUpdate"] == "grok_background_tasks" =>
                    {
                        for task in payload["update"]["tasks"].as_array().unwrap() {
                            match task["status"].as_str() {
                                Some("running") => started = Some(task["id"].clone()),
                                Some("succeeded") if started.as_ref() == Some(&task["id"]) => return,
                                _ => {}
                            }
                        }
                    }
                    SessionBody::StartFailed { .. } | SessionBody::AdapterExited { .. } => panic!("Grok unavailable"),
                    _ => {}
                }
            }
            seen = frames.len();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(90), run)
        .await
        .expect("expected Grok to report running and completed background work");
    handle.send(SessionCmd::Close {
        request_id: "close".into(),
    });
    handle.finished().await;
}

/// Stage 4b: a signed-in Grok's plan usage reaches the collector as a
/// `quota_status` report with the percent, the period and the plan's name,
/// never an amount; no prompt is sent.
#[cfg(test)]
#[tokio::test]
#[ignore = "requires GROK_BIN and a Grok login in the host user's home"]
async fn grok_live_quota() {
    use super::{HomeRecorder, SessionCmd, SessionOptions};
    use crate::{
        agent_home::Registry,
        outbox::Outbox,
        runtime::agents::{Agents, GROK},
        uplink::Uplink,
    };
    use hennery_proto::frames::{HostFrame, SessionBody};
    use std::{collections::BTreeMap, time::Duration};

    let dir = tempfile::tempdir().unwrap();
    let mut agents = Agents::default();
    let path = std::env::var_os("GROK_BIN").unwrap();
    agents.add_standalone(&BTreeMap::from([(GROK.into(), path.into())]));
    let (uplink, _replies) = Uplink::new(Outbox::open_in_memory().unwrap());
    let options = SessionOptions {
        home: Some(HomeRecorder {
            agent: GROK.into(),
            registry: Registry::open_in_memory().unwrap().into(),
        }),
        ..Default::default()
    };
    let handle = super::spawn(
        uplink.clone(),
        "start".into(),
        "s".into(),
        agents.agents.remove(GROK).unwrap(),
        dir.path().to_owned(),
        options,
    );
    let run = async {
        let mut seen = 0;
        loop {
            let frames = uplink.pending().unwrap();
            for frame in &frames[seen..] {
                let HostFrame::Session { body, .. } = frame else {
                    continue;
                };
                match body {
                    SessionBody::QuotaStatus { report } => {
                        let meter = &report.pools[0].meters[0];
                        assert!(meter.used_percent.is_some_and(|p| (0.0..=999.0).contains(&p)));
                        assert!(meter.resets_at.is_some(), "the period's end");
                        assert!(
                            meter.used.is_none() && meter.limit.is_none() && meter.remaining.is_none(),
                            "no amount"
                        );
                        let account = report.account.as_ref().expect("signed in");
                        assert!(account.label.starts_with("Grok"), "named by its plan");
                        assert!(account.plan.is_some());
                        return;
                    }
                    SessionBody::StartFailed { .. } | SessionBody::AdapterExited { .. } => panic!("Grok unavailable"),
                    _ => {}
                }
            }
            seen = frames.len();
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(60), run)
        .await
        .expect("expected a quota report from a signed-in Grok");
    handle.send(SessionCmd::Close {
        request_id: "close".into(),
    });
    handle.finished().await;
}
