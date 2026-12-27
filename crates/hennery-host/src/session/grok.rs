//! Grok Build's ACP v1 extensions. Only project task metadata into the outbox.
//! Completion frames also carry terminal output and host paths; a subagent's
//! end carries its result's text, a wake's queue change an internal reminder.
//! Neither leaves this module (Grok usage design 2026-12-27).
use hennery_proto::usage::RunUsage;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::time::Instant;

/// A subagent or a pending wake without any signal for this long is given
/// up: its row turns `unknown` and it blocks parking no more. Grok reports
/// a subagent's progress every few seconds, so this is generous.
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(15 * 60);

const SUBAGENT: &str = "subagent:";
const WAKE: &str = "wake:";
/// Prompt ids remembered as a prompt's own turn or as a paid wake turn.
const REMEMBERED: usize = 32;

/// The subagents Grok runs in the background and the wakes it owes after
/// them, each with its last signal. Grok's `background_tasks` lists
/// commands only, so this is the host's only knowledge of them.
///
/// A root `turn_completed` is either the prompt's own turn, whose count the
/// JSON-RPC response carries, or a turn Grok ran by itself after a subagent
/// woke it (a wake turn), whose count reaches the collector only through
/// this module. The two are told apart by the `prompt_id`, when the prompt's
/// is known (`_meta.promptId` of the response, `queue/changed` during the
/// prompt, or a `turn_completed` that arrived while the prompt was open),
/// else by the prompt's response: its count equals its own
/// `turn_completed`, which can arrive after it. A wake turn is paid once
/// per `prompt_id`, whatever the number of subagents that owed it.
#[derive(Debug, Default)]
pub(crate) struct GrokWork {
    watched: BTreeMap<String, Watched>,
    /// `subagent_id` → `child_session_id`, for a progress report that names
    /// only the former.
    children: BTreeMap<String, String>,
    /// The actor's prompt request is outstanding.
    prompt_open: bool,
    /// The prompt's own `turn_completed` arrived while it was open.
    completed_in_prompt: bool,
    /// The prompt answered without its `turn_completed`: one is expected.
    expect_completed: bool,
    /// The count of that response, to know its `turn_completed` by.
    response: Option<RunUsage>,
    /// Prompt ids of the prompts' own turns.
    prompt_turns: VecDeque<String>,
    /// Prompt ids of the wake turns already paid.
    paid: VecDeque<String>,
}

fn remember(ids: &mut VecDeque<String>, id: &str) {
    if ids.iter().any(|known| known == id) {
        return;
    }
    if ids.len() >= REMEMBERED {
        ids.pop_front();
    }
    ids.push_back(id.into());
}
fn known(ids: &VecDeque<String>, id: Option<&str>) -> bool {
    id.is_some_and(|id| ids.iter().any(|known| known == id))
}
/// A prompt id as Grok writes it: short, printable, or not read.
fn prompt_id(value: &Value) -> Option<&str> {
    value.as_str().filter(|id| clean(id) && id.len() <= 128)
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
    /// The actor sent its prompt: until the answer, a root `turn_completed`
    /// is the prompt's own.
    pub fn prompt_sent(&mut self) {
        self.prompt_open = true;
        self.completed_in_prompt = false;
        self.expect_completed = false;
        self.response = None;
    }
    /// The prompt's answer (`None` for an error). Its `_meta.promptId`, when
    /// Grok writes one, names the prompt's turn; its `_meta.usage` is the
    /// count a `turn_completed` that comes after it must match.
    pub fn prompt_answered(&mut self, response: Option<&Value>) {
        self.prompt_open = false;
        self.response = None;
        self.expect_completed = false;
        if let Some(response) = response {
            if let Some(id) = response.pointer("/_meta/promptId").and_then(prompt_id) {
                remember(&mut self.prompt_turns, id);
            }
            if !self.completed_in_prompt {
                self.expect_completed = true;
                self.response = response.pointer("/_meta/usage").and_then(crate::usage::grok_run);
            }
        }
        self.completed_in_prompt = false;
    }
    /// Whether a root `turn_completed` is the prompt's own turn. Known by
    /// its id when it can be; else the one still expected after the answer,
    /// when its count is the answer's (or either count is unreadable, the
    /// same shape failing the same way).
    fn prompts_own(&mut self, id: Option<&str>, run: Option<&RunUsage>) -> bool {
        if known(&self.prompt_turns, id) {
            return true;
        }
        if self.prompt_open {
            self.completed_in_prompt = true;
        } else if !self.expect_completed || !(self.response.is_none() || run.is_none() || self.response.as_ref() == run)
        {
            return false;
        }
        self.expect_completed = false;
        self.response = None;
        if let Some(id) = id {
            remember(&mut self.prompt_turns, id);
        }
        true
    }
    /// A wake turn Grok runs by itself (`queue/changed` names a running
    /// prompt that is not ours): owed until its `turn_completed`.
    fn owe_turn(&mut self, session: &str, id: &str, now: Instant) -> Vec<Value> {
        let key = format!("{WAKE}{id}");
        if self.watched.contains_key(&key) {
            return Vec::new();
        }
        let title = "Continuing after a subagent".to_string();
        self.watched.insert(
            key,
            Watched {
                last_signal: now,
                title: title.clone(),
            },
        );
        vec![rows(session, false, vec![row(id, "wake", &title, "running")])]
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
        let Some(session) = params["sessionId"].as_str().filter(|id| !id.is_empty()) else {
            return Vec::new();
        };
        if method == "_x.ai/queue/changed" {
            // Of the queue, the running prompt's id alone: during our
            // prompt it is ours; otherwise Grok runs a turn of its own.
            let running =
                prompt_id(&params["runningPromptId"]).or_else(|| prompt_id(&params["update"]["runningPromptId"]));
            let Some(running) = running else {
                return Vec::new();
            };
            if self.prompt_open {
                remember(&mut self.prompt_turns, running);
                return Vec::new();
            }
            if known(&self.prompt_turns, Some(running))
                || known(&self.paid, Some(running))
                || self.watched.keys().any(|k| k.starts_with(WAKE))
            {
                // Known, paid, or already owed to a subagent that woke the
                // root: its `turn_completed` settles everything owed.
                return Vec::new();
            }
            return self.owe_turn(session, running, now);
        }
        if method != "_x.ai/session_notification" && !replay {
            return Vec::new();
        }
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
                // The root's turn. The prompt's own projects nothing: its
                // response counts. Any other is a wake turn, paid once per
                // prompt id: one row carries its count (`turn`), and every
                // wake owed is settled by it, with or without a count.
                let id = prompt_id(&u["prompt_id"]);
                let run = crate::usage::grok_run(&u["usage"]);
                if self.prompts_own(id, run.as_ref()) || known(&self.paid, id) {
                    return Vec::new();
                }
                if let Some(id) = id {
                    remember(&mut self.paid, id);
                }
                let usage = run.and_then(|run| serde_json::to_value(run).ok());
                let wakes: Vec<String> = self.watched.keys().filter(|k| k.starts_with(WAKE)).cloned().collect();
                let mut tasks: Vec<Value> = wakes
                    .into_iter()
                    .map(|key| {
                        let watched = self.watched.remove(&key).expect("listed");
                        row(&key[WAKE.len()..], "wake", &watched.title, "succeeded")
                    })
                    .collect();
                if tasks.is_empty() {
                    // Grok ran a turn no subagent announced (or one per
                    // subagent, the first having settled them all): its
                    // count still enters, as a row that was never owed.
                    tasks.push(row(
                        id.unwrap_or("wake"),
                        "wake",
                        "Continuing after a subagent",
                        "succeeded",
                    ));
                }
                tasks[0]["turn"] = json!(true);
                if let Some(usage) = usage {
                    tasks[0]["usage"] = usage;
                }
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
    fn count(total: u64) -> Value {
        json!({"inputTokens":total - 226,"outputTokens":226,"totalTokens":total,"cachedReadTokens":13312,"cacheCreationTokens":0,
            "modelCalls":2,"costUsdTicks":283720000_u64,"modelUsage":{"grok-4.7-build":{"inputTokens":total - 226,"outputTokens":226,"totalTokens":total,"cachedReadTokens":13312,"cacheCreationTokens":0}}})
    }
    fn completed_with(session: &str, prompt: &str, usage: Value) -> Value {
        json!({"sessionId":session,"update":{"sessionUpdate":"turn_completed","prompt_id":prompt,"usage":usage}})
    }
    fn completed(session: &str) -> Value {
        completed_with(session, "p-2", count(23718))
    }
    fn response(usage: Value) -> Value {
        json!({"stopReason":"end_turn","_meta":{"usage":usage}})
    }
    fn queue(running: Option<&str>) -> Value {
        json!({"sessionId":"root","runningPromptId":running,"runningText":"secret reminder"})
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
        // The queue change that carries the reminder names the wake turn
        // that is already owed: nothing more, and nothing of the text.
        let queue = project(&mut activity.grok, "_x.ai/queue/changed", &queue(Some("p-2")), t0);
        assert!(queue.is_empty());
        let out = live(&mut activity, completed("root"), t0 + Duration::from_secs(34));
        assert_eq!(out.len(), 1);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("wake"), Some("succeeded"))
        );
        assert_eq!(row["turn"], true);
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 23718);
        assert!(!activity.blocks_parking());
        // The same turn reported again is paid once.
        assert!(live(&mut activity, completed("root"), t0 + Duration::from_secs(35)).is_empty());
        // A prompt's own turn owes no wake: its response counts.
        activity.grok.prompt_sent();
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-3", count(30000)),
                t0 + Duration::from_secs(60)
            )
            .is_empty()
        );
        activity.grok.prompt_answered(Some(&response(count(30000))));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-3", count(30000)),
                t0 + Duration::from_secs(61)
            )
            .is_empty()
        );
        // A child's turn without a usage that fits projects nothing.
        live(&mut activity, spawned("child-2", "x"), t0);
        let bad = json!({"sessionId":"child-2","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":5}}});
        assert!(live(&mut activity, bad, t0).is_empty());
    }

    /// Two subagents that both wake the root and one turn after them: the
    /// turn's count enters once, both wakes are settled by it, and the
    /// session is held until then.
    #[test]
    fn two_subagents_waking_one_turn_are_paid_once() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        activity.grok.prompt_sent();
        live(&mut activity, spawned("child-1", "Find the callers of foo"), t0);
        live(&mut activity, spawned("child-2", "Find the callers of bar"), t0);
        activity.grok.prompt_answered(Some(&response(count(70000))));
        live(
            &mut activity,
            completed_with("root", "p-1", count(70000)),
            t0 + Duration::from_secs(13),
        );
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(40),
        );
        live(
            &mut activity,
            finished("child-2", "completed", true),
            t0 + Duration::from_secs(41),
        );
        assert!(activity.blocks_parking());
        let out = live(
            &mut activity,
            completed_with("root", "p-2", count(25000)),
            t0 + Duration::from_secs(45),
        );
        assert_eq!(out.len(), 1);
        let rows = tasks(&out[0]);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["kind"] == "wake" && r["status"] == "succeeded"));
        let ids: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
        assert_eq!(ids, ["child-1", "child-2"]);
        let paying: Vec<&Value> = rows.iter().filter(|r| r.get("usage").is_some()).collect();
        assert_eq!(paying.len(), 1, "one count per turn");
        assert_eq!(paying[0]["turn"], true);
        assert_eq!(paying[0]["usage"]["tokens"]["total_tokens"], 25000);
        assert_eq!(rows.iter().filter(|r| r["turn"] == true).count(), 1);
        assert!(!activity.blocks_parking());
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-2", count(25000)),
                t0 + Duration::from_secs(46)
            )
            .is_empty()
        );
    }

    /// Grok running one turn per subagent instead: the first settles both
    /// wakes, the queue's running prompt holds the session for the second,
    /// and the second's count enters as its own row. A turn nothing
    /// announced enters too, as a row that was never owed.
    #[test]
    fn a_wake_turn_per_subagent_counts_each_once() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        live(&mut activity, spawned("child-1", "a"), t0);
        live(&mut activity, spawned("child-2", "b"), t0);
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(40),
        );
        live(
            &mut activity,
            finished("child-2", "completed", true),
            t0 + Duration::from_secs(41),
        );
        let out = live(
            &mut activity,
            completed_with("root", "p-2", count(25000)),
            t0 + Duration::from_secs(45),
        );
        assert_eq!(tasks(&out[0]).len(), 2);
        assert!(!activity.blocks_parking());
        // Grok starts the second wake turn: known by the queue alone.
        let out = project(
            &mut activity.grok,
            "_x.ai/queue/changed",
            &queue(Some("p-3")),
            t0 + Duration::from_secs(46),
        );
        assert_eq!(out.len(), 1);
        activity.observe(&out[0]);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("p-3"), Some("wake"), Some("running"))
        );
        assert_eq!(row["title"], "Continuing after a subagent");
        assert!(!out[0].to_string().contains("secret"));
        assert!(activity.blocks_parking(), "a turn of Grok's own is running");
        assert!(
            project(
                &mut activity.grok,
                "_x.ai/queue/changed",
                &queue(Some("p-3")),
                t0 + Duration::from_secs(47)
            )
            .is_empty()
        );
        assert!(
            project(
                &mut activity.grok,
                "_x.ai/queue/changed",
                &queue(None),
                t0 + Duration::from_secs(47)
            )
            .is_empty()
        );
        let out = live(
            &mut activity,
            completed_with("root", "p-3", count(26000)),
            t0 + Duration::from_secs(50),
        );
        let rows = tasks(&out[0]);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            (
                rows[0]["id"].as_str(),
                rows[0]["status"].as_str(),
                rows[0]["turn"].as_bool()
            ),
            (Some("p-3"), Some("succeeded"), Some(true))
        );
        assert_eq!(rows[0]["usage"]["tokens"]["total_tokens"], 26000);
        assert!(!activity.blocks_parking());
        // A root turn with no prompt open, no answer expected and nothing
        // owed: Grok's own, counted once.
        let out = live(
            &mut activity,
            completed_with("root", "p-4", count(27000)),
            t0 + Duration::from_secs(60),
        );
        let rows = tasks(&out[0]);
        assert_eq!(
            (
                rows[0]["id"].as_str(),
                rows[0]["kind"].as_str(),
                rows[0]["status"].as_str()
            ),
            (Some("p-4"), Some("wake"), Some("succeeded"))
        );
        assert_eq!(rows[0]["usage"]["tokens"]["total_tokens"], 27000);
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-4", count(27000)),
                t0 + Duration::from_secs(61)
            )
            .is_empty()
        );
        // One whose count does not fit still settles what is owed, and
        // says the count is missing (`turn` without `usage`).
        project(
            &mut activity.grok,
            "_x.ai/queue/changed",
            &queue(Some("p-5")),
            t0 + Duration::from_secs(70),
        );
        let bad = completed_with("root", "p-5", json!({"inputTokens":1,"outputTokens":1,"totalTokens":5}));
        let rows_out = live(&mut activity, bad, t0 + Duration::from_secs(71));
        let row = &tasks(&rows_out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["status"].as_str(), row["turn"].as_bool()),
            (Some("p-5"), Some("succeeded"), Some(true))
        );
        assert!(row.get("usage").is_none());
    }

    /// The prompt's own `turn_completed` and the JSON-RPC answer come close
    /// together, in either order, while a subagent that ended inside the
    /// turn has a wake owed: that `turn_completed` is never the wake's.
    #[test]
    fn the_prompts_own_turn_completed_is_not_a_wake_in_either_order() {
        let t0 = Instant::now();
        // `turn_completed` first, then the answer.
        let mut activity = Activity::default();
        activity.grok.prompt_sent();
        live(&mut activity, spawned("child-1", "a"), t0);
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(10),
        );
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-1", count(70000)),
                t0 + Duration::from_secs(13)
            )
            .is_empty()
        );
        activity.grok.prompt_answered(Some(&response(count(70000))));
        assert!(activity.blocks_parking(), "the wake is still owed");
        let out = live(
            &mut activity,
            completed_with("root", "p-2", count(25000)),
            t0 + Duration::from_secs(20),
        );
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("succeeded"))
        );
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 25000);
        assert!(!activity.blocks_parking());

        // The answer first, then `turn_completed` with the same count.
        let mut activity = Activity::default();
        activity.grok.prompt_sent();
        live(&mut activity, spawned("child-1", "a"), t0);
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(10),
        );
        activity.grok.prompt_answered(Some(&response(count(70000))));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-1", count(70000)),
                t0 + Duration::from_secs(13)
            )
            .is_empty()
        );
        assert!(activity.blocks_parking());
        let out = live(
            &mut activity,
            completed_with("root", "p-2", count(25000)),
            t0 + Duration::from_secs(20),
        );
        assert_eq!(tasks(&out[0])[0]["usage"]["tokens"]["total_tokens"], 25000);
        assert!(!activity.blocks_parking());

        // The answer first and a different count, but the prompt's id was
        // learnt from the queue during the prompt: known by id.
        let mut activity = Activity::default();
        activity.grok.prompt_sent();
        assert!(project(&mut activity.grok, "_x.ai/queue/changed", &queue(Some("p-1")), t0).is_empty());
        live(&mut activity, spawned("child-1", "a"), t0);
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(10),
        );
        activity.grok.prompt_answered(Some(&response(count(70000))));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-1", count(70001)),
                t0 + Duration::from_secs(13)
            )
            .is_empty()
        );
        assert!(activity.blocks_parking());
        // ... or from the answer's `_meta.promptId`, should Grok write one.
        let mut activity = Activity::default();
        activity.grok.prompt_sent();
        live(&mut activity, spawned("child-1", "a"), t0);
        live(
            &mut activity,
            finished("child-1", "completed", true),
            t0 + Duration::from_secs(10),
        );
        activity.grok.prompt_answered(Some(
            &json!({"stopReason":"end_turn","_meta":{"promptId":"p-1","usage":count(70000)}}),
        ));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-1", count(70001)),
                t0 + Duration::from_secs(13)
            )
            .is_empty()
        );
        let out = live(
            &mut activity,
            completed_with("root", "p-2", count(25000)),
            t0 + Duration::from_secs(20),
        );
        assert_eq!(tasks(&out[0])[0]["usage"]["tokens"]["total_tokens"], 25000);

        // An answer that failed expects no `turn_completed`: the next root
        // turn is Grok's own.
        let mut activity = Activity::default();
        activity.grok.prompt_sent();
        activity.grok.prompt_answered(None);
        let out = live(
            &mut activity,
            completed_with("root", "p-7", count(25000)),
            t0 + Duration::from_secs(20),
        );
        assert_eq!(tasks(&out[0])[0]["id"], "p-7");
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
