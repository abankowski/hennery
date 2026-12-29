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
/// Grok 1.0.116 names the turn it runs after a subagent
/// `subagent-completed-<subagent_id>` (live probe, 2026-12-27).
const WAKE_TURN: &str = "subagent-completed-";
/// Prompt ids remembered as a prompt's own turn or as a paid wake turn.
const REMEMBERED: usize = 32;

/// The subagents Grok runs in the background and the wakes it owes after
/// them, each with its last signal. Grok's `background_tasks` lists
/// commands only, so this is the host's only knowledge of them.
///
/// A root `turn_completed` is either the prompt's own turn, whose count the
/// JSON-RPC response carries (`_meta.promptId` names it, and it comes
/// after the `turn_completed`), or a wake turn Grok ran by itself after a
/// subagent woke it, one per subagent, named `subagent-completed-<id>`,
/// whose count reaches the collector only through this module. A wake
/// turn is known by its name, or by the debt it pays; it is paid once per
/// `prompt_id` and settles that subagent's wake alone. A root turn known
/// neither way settles nothing and counts nothing, but says so.
///
/// A child's `turn_completed` comes under the child's session: while the
/// subagent is watched, that names it; after the ceiling gave it up, or
/// when its spawn was never seen, the session is still no root's, so its
/// count is the subagent's and never a root turn's.
#[derive(Debug, Default)]
pub(crate) struct GrokWork {
    watched: BTreeMap<String, Watched>,
    /// The root session this connection serves: every other session a
    /// frame names is a subagent's. One id, set by the actor.
    root: Option<String>,
    /// `subagent_id` → `child_session_id`: a progress report names only the
    /// former, and so does the wake turn's name.
    children: BTreeMap<String, String>,
    /// The actor's prompt request is outstanding: a root turn that is no
    /// wake turn is the prompt's own.
    prompt_open: bool,
    /// Prompt ids of the prompts' own turns.
    prompt_turns: VecDeque<String>,
    /// Prompt ids of the wake turns already paid.
    paid: VecDeque<String>,
}
#[derive(Debug)]
struct Watched {
    last_signal: Instant,
    title: String,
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
    /// The connection's root session, as the driver knows it.
    pub fn attached(&mut self, root: &str) {
        if self.root.as_deref() != Some(root) {
            self.root = Some(root.into());
        }
    }
    /// A session that is a subagent's: any but the root's when the root
    /// is known, else one a seen spawn named.
    fn is_child(&self, session: &str) -> bool {
        match &self.root {
            Some(root) => root != session,
            None => self.children.values().any(|child| child == session),
        }
    }
    /// The actor sent its prompt: until the answer, a root `turn_completed`
    /// that is no wake turn is the prompt's own.
    pub fn prompt_sent(&mut self) {
        self.prompt_open = true;
    }
    /// The prompt's answer (`None` for an error): its `_meta.promptId`
    /// names the prompt's turn, whose `turn_completed` came just before.
    pub fn prompt_answered(&mut self, response: Option<&Value>) {
        self.prompt_open = false;
        if let Some(id) = response.and_then(|r| r.pointer("/_meta/promptId")).and_then(prompt_id) {
            remember(&mut self.prompt_turns, id);
        }
    }
    fn child_of<'a>(&'a self, u: &'a Value) -> Option<String> {
        if let Some(child) = u["child_session_id"].as_str().filter(|id| clean(id)) {
            return Some(child.into());
        }
        let subagent = u["subagent_id"].as_str()?;
        self.children.get(subagent).cloned()
    }
    /// The wake a turn pays: the one owed to the subagent it is named
    /// after (by the child's session when known, else by the turn's name),
    /// or a debt that names the turn itself.
    fn wake_key(&self, id: &str) -> Option<String> {
        let subagent = id.strip_prefix(WAKE_TURN)?;
        let child = self.children.get(subagent).map(String::as_str).unwrap_or(id);
        Some(format!("{WAKE}{child}"))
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
    /// A wake turn the queue announced (`runningPromptId` named like one)
    /// that no `subagent_finished` owed: owed from now, under the child's
    /// session when the subagent is known, else under the turn's name.
    fn owe_turn(&mut self, session: &str, key: String, now: Instant) -> Vec<Value> {
        if self.watched.contains_key(&key) {
            return Vec::new();
        }
        let id = key[WAKE.len()..].to_string();
        let title = "Continuing after a subagent".to_string();
        self.watched.insert(
            key,
            Watched {
                last_signal: now,
                title: title.clone(),
            },
        );
        vec![rows(session, false, vec![row(&id, "wake", &title, "running")])]
    }
    /// A wake turn's count, paid once per prompt id: the wake it pays is
    /// settled and the row carries the count (`turn`), or says it is
    /// missing; a turn owed to nothing is a row of its own.
    fn pay(&mut self, session: &str, id: &str, key: Option<String>, run: Option<RunUsage>) -> Vec<Value> {
        if known(&self.paid, Some(id)) {
            return Vec::new();
        }
        remember(&mut self.paid, id);
        let mut task = match key.and_then(|key| self.watched.remove(&key).map(|w| (key, w))) {
            Some((key, watched)) => row(&key[WAKE.len()..], "wake", &watched.title, "succeeded"),
            None => row(id, "wake", "Continuing after a subagent", "succeeded"),
        };
        task["turn"] = json!(true);
        if let Some(usage) = run.and_then(|run| serde_json::to_value(run).ok()) {
            task["usage"] = usage;
        }
        vec![rows(session, false, vec![task])]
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
            // Of the queue, the running prompt's id alone. A wake turn by
            // its name: owed, unless it is already (to its subagent) or
            // paid. Any other running prompt during ours is ours; one
            // outside a prompt is not learnt as anything.
            let Some(running) = prompt_id(&params["runningPromptId"]) else {
                return Vec::new();
            };
            if let Some(key) = self.wake_key(running) {
                if known(&self.paid, Some(running)) {
                    return Vec::new();
                }
                return self.owe_turn(session, key, now);
            }
            if self.prompt_open {
                remember(&mut self.prompt_turns, running);
            }
            return Vec::new();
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
                let run = crate::usage::grok_run(&u["usage"]);
                let subagent = format!("{SUBAGENT}{session}");
                if let Some(watched) = self.watched.get_mut(&subagent) {
                    // A child's turn: its usage, on its own session.
                    watched.last_signal = now;
                    let Some(run) = run else {
                        return Vec::new();
                    };
                    let mut task = row(session, "subagent", &watched.title, "running");
                    task["usage"] = serde_json::to_value(run).unwrap_or_default();
                    return vec![rows(session, false, vec![task])];
                }
                if self.is_child(session) {
                    // A child's turn after the ceiling gave its subagent
                    // up, or one whose spawn was never seen: its count is
                    // the subagent's, where it would have gone in time.
                    // The root's turn it is not: it ends no prompt, pays
                    // no wake, and reopens nothing (progress does).
                    let Some(run) = run else {
                        return Vec::new();
                    };
                    let mut task = row(session, "subagent", "", "unknown");
                    task["usage"] = serde_json::to_value(run).unwrap_or_default();
                    return vec![rows(session, false, vec![task])];
                }
                // The root's turn.
                let Some(id) = prompt_id(&u["prompt_id"]) else {
                    return Vec::new();
                };
                if let Some(key) = self.wake_key(id) {
                    return self.pay(session, id, Some(key), run);
                }
                if known(&self.prompt_turns, Some(id)) || known(&self.paid, Some(id)) {
                    return Vec::new();
                }
                if self.prompt_open {
                    // The prompt's own: its response, which follows, counts.
                    remember(&mut self.prompt_turns, id);
                    return Vec::new();
                }
                // Neither a wake turn by name nor a prompt of ours: not
                // counted, so the collector marks the total partial.
                self.pay(session, id, None, None)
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

    fn spawned_as(subagent: &str, child: &str, description: &str) -> Value {
        json!({"sessionId":"root","update":{"sessionUpdate":"subagent_spawned","subagent_id":subagent,"attempt_id":"at-1",
            "child_session_id":child,"description":description,"subagent_type":"explorer","model":"grok-4.7-build"}})
    }
    fn spawned(child: &str, description: &str) -> Value {
        spawned_as("sa-1", child, description)
    }
    fn finished_as(subagent: &str, child: &str, status: &str, will_wake: bool) -> Value {
        json!({"sessionId":"root","update":{"sessionUpdate":"subagent_finished","subagent_id":subagent,"attempt_id":"at-1",
            "child_session_id":child,"status":status,"tool_calls":3,"turns":1,"duration_ms":33000,"tokens_used":23421,
            "output":"secret result text","will_wake":will_wake}})
    }
    fn finished(child: &str, status: &str, will_wake: bool) -> Value {
        finished_as("sa-1", child, status, will_wake)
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
    /// The JSON-RPC answer to a prompt as Grok 1.0.116 writes it: the
    /// prompt's id and the turn's count under `_meta`.
    fn response(prompt: &str, usage: Value) -> Value {
        json!({"stopReason":"end_turn","_meta":{"promptId":prompt,"usage":usage}})
    }
    /// `_x.ai/queue/changed` as Grok 1.0.116 sends it: the queued prompts
    /// and the running one at the top level, with the queue's own text.
    fn queue(running: Option<&str>, entries: &[&str]) -> Value {
        let entries: Vec<Value> = entries
            .iter()
            .map(|id| json!({"id":id,"runningKind":"prompt"}))
            .collect();
        json!({"sessionId":"root","runningPromptId":running,"runningKind":running.map(|_| "prompt"),"entries":entries,"runningText":"secret reminder"})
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
    fn queued(activity: &mut Activity, params: Value, now: Instant) -> Vec<Value> {
        let out = project(&mut activity.grok, "_x.ai/queue/changed", &params, now);
        for payload in &out {
            assert!(!payload.to_string().contains("secret"), "{payload}");
            activity.observe(payload);
        }
        out
    }
    fn tasks(payload: &Value) -> &Vec<Value> {
        assert_eq!(payload["update"]["sessionUpdate"], "grok_background_tasks");
        payload["update"]["tasks"].as_array().unwrap()
    }
    fn wake_row<'a>(out: &'a [Value], id: &str, total: Option<u64>) -> &'a Value {
        assert_eq!(out.len(), 1, "{out:?}");
        let rows = tasks(&out[0]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        let row = &rows[0];
        assert_eq!(
            (
                row["id"].as_str(),
                row["kind"].as_str(),
                row["status"].as_str(),
                row["turn"].as_bool()
            ),
            (Some(id), Some("wake"), Some("succeeded"), Some(true))
        );
        match total {
            Some(total) => assert_eq!(row["usage"]["tokens"]["total_tokens"], total),
            None => assert!(row.get("usage").is_none(), "{row}"),
        }
        row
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
    /// holds the session until the wake turn named after the subagent
    /// completes, which pays it with its count, once. A prompt's own turn,
    /// open or known by its answer's `promptId`, projects nothing.
    #[test]
    fn a_wake_turn_pays_its_subagents_debt_and_carries_its_usage() {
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
        // The queue names the wake turn that is owed already: nothing more.
        assert!(queued(&mut activity, queue(None, &[]), t0 + Duration::from_secs(31)).is_empty());
        assert!(
            queued(
                &mut activity,
                queue(Some("subagent-completed-sa-1"), &[]),
                t0 + Duration::from_secs(31)
            )
            .is_empty()
        );
        let out = live(
            &mut activity,
            completed_with("root", "subagent-completed-sa-1", count(23718)),
            t0 + Duration::from_secs(34),
        );
        let row = wake_row(&out, "child-1", Some(23718));
        assert_eq!(row["title"], "Continuing after: Find the callers of foo");
        assert!(!activity.blocks_parking());
        // The same turn reported again is paid once.
        assert!(
            live(
                &mut activity,
                completed_with("root", "subagent-completed-sa-1", count(23718)),
                t0 + Duration::from_secs(35)
            )
            .is_empty()
        );
        // A prompt's own turn owes no wake: its response counts, in the
        // order Grok sends them (queue, turn_completed, answer).
        activity.grok.prompt_sent();
        assert!(queued(&mut activity, queue(None, &["p-3"]), t0 + Duration::from_secs(60)).is_empty());
        assert!(queued(&mut activity, queue(Some("p-3"), &[]), t0 + Duration::from_secs(60)).is_empty());
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-3", count(30000)),
                t0 + Duration::from_secs(61)
            )
            .is_empty()
        );
        activity.grok.prompt_answered(Some(&response("p-3", count(30000))));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-3", count(30000)),
                t0 + Duration::from_secs(62)
            )
            .is_empty()
        );
        assert!(activity.grok.is_empty());
        // A child's turn without a usage that fits projects nothing.
        live(&mut activity, spawned("child-2", "x"), t0);
        let bad = json!({"sessionId":"child-2","update":{"sessionUpdate":"turn_completed","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":5}}});
        assert!(live(&mut activity, bad, t0).is_empty());
    }

    /// Each subagent gets its own wake turn: the turn named after one
    /// settles that subagent's wake alone, the others stay owed and keep
    /// the session from parking, in whichever order the turns come.
    #[test]
    fn each_subagent_gets_its_own_wake_turn_and_the_others_stay_owed() {
        let t0 = Instant::now();
        for first in ["sa-1", "sa-2"] {
            let mut activity = Activity::default();
            live(&mut activity, spawned_as("sa-1", "child-1", "a"), t0);
            live(&mut activity, spawned_as("sa-2", "child-2", "b"), t0);
            live(
                &mut activity,
                finished_as("sa-1", "child-1", "completed", true),
                t0 + Duration::from_secs(40),
            );
            live(
                &mut activity,
                finished_as("sa-2", "child-2", "completed", true),
                t0 + Duration::from_secs(41),
            );
            let (second, first_child, second_child) = if first == "sa-1" {
                ("sa-2", "child-1", "child-2")
            } else {
                ("sa-1", "child-2", "child-1")
            };
            let out = live(
                &mut activity,
                completed_with("root", &format!("subagent-completed-{first}"), count(25000)),
                t0 + Duration::from_secs(45),
            );
            wake_row(&out, first_child, Some(25000));
            assert!(activity.blocks_parking(), "the other wake is still owed");
            assert_eq!(
                activity.grok.next_deadline(),
                Some(t0 + Duration::from_secs(if first == "sa-1" { 41 } else { 40 }) + STALE_AFTER)
            );
            let out = live(
                &mut activity,
                completed_with("root", &format!("subagent-completed-{second}"), count(26000)),
                t0 + Duration::from_secs(50),
            );
            wake_row(&out, second_child, Some(26000));
            assert!(!activity.blocks_parking());
            assert!(activity.grok.is_empty());
        }
    }

    /// A wake turn the queue alone announced is owed from then (under the
    /// child's session when the subagent is known, else under the turn's
    /// name) and paid by its `turn_completed`; a count that does not fit
    /// settles the wake and says the count is missing. A root turn that is
    /// neither a wake turn by name nor a prompt of ours settles nothing
    /// and counts nothing, but says so; the queue outside a prompt teaches
    /// nothing about such an id.
    #[test]
    fn a_wake_turn_the_queue_announced_is_owed_and_an_unknown_turn_counts_nothing() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        // A subagent known from its spawn, its end missed.
        live(&mut activity, spawned_as("sa-1", "child-1", "a"), t0);
        activity.grok.notification(
            "_x.ai/session_notification",
            &finished_as("sa-1", "child-1", "completed", false),
            t0 + Duration::from_secs(5),
        );
        let out = queued(
            &mut activity,
            queue(Some("subagent-completed-sa-1"), &[]),
            t0 + Duration::from_secs(6),
        );
        assert_eq!(out.len(), 1);
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-1"), Some("wake"), Some("running"))
        );
        assert_eq!(row["title"], "Continuing after a subagent");
        assert!(activity.blocks_parking());
        assert!(
            queued(
                &mut activity,
                queue(Some("subagent-completed-sa-1"), &[]),
                t0 + Duration::from_secs(7)
            )
            .is_empty()
        );
        let out = live(
            &mut activity,
            completed_with("root", "subagent-completed-sa-1", count(26000)),
            t0 + Duration::from_secs(10),
        );
        wake_row(&out, "child-1", Some(26000));
        assert!(!activity.blocks_parking());
        assert!(
            queued(
                &mut activity,
                queue(Some("subagent-completed-sa-1"), &[]),
                t0 + Duration::from_secs(11)
            )
            .is_empty(),
            "paid"
        );
        // A subagent this host never saw: owed under the turn's name.
        let out = queued(
            &mut activity,
            queue(Some("subagent-completed-sa-9"), &[]),
            t0 + Duration::from_secs(20),
        );
        assert_eq!(tasks(&out[0])[0]["id"], "subagent-completed-sa-9");
        assert!(activity.blocks_parking());
        let out = live(
            &mut activity,
            completed_with("root", "subagent-completed-sa-9", count(27000)),
            t0 + Duration::from_secs(25),
        );
        wake_row(&out, "subagent-completed-sa-9", Some(27000));
        assert!(!activity.blocks_parking());
        // A wake turn nothing announced at all: a row of its own.
        let out = live(
            &mut activity,
            completed_with("root", "subagent-completed-sa-8", count(28000)),
            t0 + Duration::from_secs(30),
        );
        wake_row(&out, "subagent-completed-sa-8", Some(28000));
        // One whose count does not fit settles the wake, count missing.
        live(&mut activity, spawned_as("sa-2", "child-2", "b"), t0);
        live(
            &mut activity,
            finished_as("sa-2", "child-2", "completed", true),
            t0 + Duration::from_secs(40),
        );
        let bad = completed_with(
            "root",
            "subagent-completed-sa-2",
            json!({"inputTokens":1,"outputTokens":1,"totalTokens":5}),
        );
        let out = live(&mut activity, bad, t0 + Duration::from_secs(41));
        wake_row(&out, "child-2", None);
        assert!(!activity.blocks_parking());
        // An id of neither kind, outside a prompt: not counted, marked.
        live(&mut activity, spawned_as("sa-3", "child-3", "c"), t0);
        live(
            &mut activity,
            finished_as("sa-3", "child-3", "completed", true),
            t0 + Duration::from_secs(50),
        );
        assert!(queued(&mut activity, queue(Some("p-9"), &[]), t0 + Duration::from_secs(51)).is_empty());
        let out = live(
            &mut activity,
            completed_with("root", "p-9", count(29000)),
            t0 + Duration::from_secs(52),
        );
        wake_row(&out, "p-9", None);
        assert!(activity.blocks_parking(), "the subagent's wake is untouched");
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-9", count(29000)),
                t0 + Duration::from_secs(53)
            )
            .is_empty()
        );
        // A turn without a prompt id is nothing.
        assert!(
            live(
                &mut activity,
                json!({"sessionId":"root","update":{"sessionUpdate":"turn_completed","usage":count(1000)}}),
                t0
            )
            .is_empty()
        );
    }

    /// The live probe of 2026-12-27 (Grok 1.0.116), frame by frame: three
    /// prompts, three background subagents, three wake turns, one per
    /// subagent, the third prompt sent while the third wake turn ran. Of
    /// the nine root and child turns each is projected once: the
    /// subagents' and the wake turns' with their counts, the prompts' not
    /// at all (their answers count); nothing is owed at the end.
    #[test]
    fn the_probe_sequence_counts_each_of_nine_turns_once() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let w = |n: &str| format!("subagent-completed-sa-{n}");
        let mut wakes = Vec::new();
        let mut subagents = Vec::new();

        // A: P1 spawns two subagents and ends (incomplete, no cost).
        activity.grok.prompt_sent();
        assert!(queued(&mut activity, queue(None, &["P1"]), at(0)).is_empty());
        assert!(queued(&mut activity, queue(Some("P1"), &[]), at(0)).is_empty());
        live(&mut activity, spawned_as("sa-1", "child-1", "a"), at(5));
        live(&mut activity, spawned_as("sa-2", "child-2", "b"), at(5));
        assert!(queued(&mut activity, queue(None, &[]), at(13)).is_empty());
        let p1 = json!({"inputTokens":40376 - 300,"outputTokens":300,"totalTokens":40376,"cachedReadTokens":30000,"cacheCreationTokens":0,"modelCalls":3,"usageIsIncomplete":true});
        assert!(live(&mut activity, completed_with("root", "P1", p1.clone()), at(13)).is_empty());
        activity.grok.prompt_answered(Some(&response("P1", p1)));
        assert!(activity.blocks_parking(), "the subagents run");
        // The subagents end one after the other, each waking the root.
        for (n, child, total, wake) in [("1", "child-1", 22359, 20877), ("2", "child-2", 22334, 21224)] {
            let out = live(
                &mut activity,
                completed_with(child, &format!("S{n}"), count(total)),
                at(40),
            );
            assert_eq!(out[0]["sessionId"], child);
            assert_eq!(tasks(&out[0])[0]["kind"], "subagent");
            subagents.push(tasks(&out[0])[0]["usage"]["tokens"]["total_tokens"].as_u64().unwrap());
            live(
                &mut activity,
                finished_as(&format!("sa-{n}"), child, "completed", true),
                at(41),
            );
            assert!(queued(&mut activity, queue(None, &[]), at(41)).is_empty());
            assert!(queued(&mut activity, queue(Some(&w(n)), &[]), at(41)).is_empty());
            let out = live(&mut activity, completed_with("root", &w(n), count(wake)), at(44));
            let row = wake_row(&out, child, Some(wake));
            wakes.push(row["usage"]["tokens"]["total_tokens"].as_u64().unwrap());
        }
        assert!(!activity.blocks_parking());

        // B: P2 spawns one subagent; P3 is sent while its wake turn runs.
        activity.grok.prompt_sent();
        assert!(queued(&mut activity, queue(None, &["P2"]), at(100)).is_empty());
        assert!(queued(&mut activity, queue(Some("P2"), &[]), at(100)).is_empty());
        live(&mut activity, spawned_as("sa-3", "child-3", "c"), at(105));
        assert!(queued(&mut activity, queue(None, &[]), at(113)).is_empty());
        let p2 = json!({"inputTokens":43015 - 300,"outputTokens":300,"totalTokens":43015,"cachedReadTokens":30000,"cacheCreationTokens":0,"modelCalls":3,"usageIsIncomplete":true});
        assert!(live(&mut activity, completed_with("root", "P2", p2.clone()), at(113)).is_empty());
        activity.grok.prompt_answered(Some(&response("P2", p2)));
        let out = live(&mut activity, completed_with("child-3", "S3", count(22359)), at(160));
        subagents.push(tasks(&out[0])[0]["usage"]["tokens"]["total_tokens"].as_u64().unwrap());
        live(
            &mut activity,
            finished_as("sa-3", "child-3", "completed", true),
            at(166),
        );
        assert!(queued(&mut activity, queue(None, &[]), at(166)).is_empty());
        assert!(queued(&mut activity, queue(Some(&w("3")), &[]), at(166)).is_empty());
        activity.grok.prompt_sent();
        // 166,593: our prompt waits in the queue behind the wake turn.
        assert!(queued(&mut activity, queue(Some(&w("3")), &["P3"]), at(166)).is_empty());
        assert!(activity.blocks_parking());
        // 169,160: the wake turn completes, the prompt still open.
        let out = live(&mut activity, completed_with("root", &w("3"), count(21947)), at(169));
        let row = wake_row(&out, "child-3", Some(21947));
        wakes.push(row["usage"]["tokens"]["total_tokens"].as_u64().unwrap());
        assert!(!activity.blocks_parking());
        assert!(queued(&mut activity, queue(Some("P3"), &[]), at(169)).is_empty());
        // 170,489: the prompt's own turn, then its answer (21 990 without W3).
        assert!(queued(&mut activity, queue(None, &[]), at(170)).is_empty());
        assert!(live(&mut activity, completed_with("root", "P3", count(21990)), at(170)).is_empty());
        activity.grok.prompt_answered(Some(&response("P3", count(21990))));
        assert!(live(&mut activity, completed_with("root", "P3", count(21990)), at(171)).is_empty());

        assert_eq!(wakes, [20877, 21224, 21947]);
        assert_eq!(subagents, [22359, 22334, 22359]);
        assert_eq!(subagents.iter().sum::<u64>(), 67052);
        assert_eq!(wakes.iter().sum::<u64>() + 40376 + 43015 + 21990, 169429);
        assert!(activity.grok.is_empty());
        assert!(!activity.blocks_parking());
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

    /// A subagent's turn that ends after the ceiling gave the subagent up
    /// (or one whose spawn this host never saw) is the subagent's: its
    /// count goes where it would have gone in time, under the child's row,
    /// and the root's turn it never is: it ends no prompt, pays no wake,
    /// is learnt as no prompt id and marks nothing partial.
    #[test]
    fn a_subagents_turn_after_the_ceiling_is_its_own_and_never_the_roots() {
        let mut activity = Activity::default();
        let t0 = Instant::now();
        live(
            &mut activity,
            spawned_as("sa-1", "child-1", "Find the callers of foo"),
            t0,
        );
        let out = activity.grok.expire("root", t0 + STALE_AFTER);
        assert_eq!(tasks(&out[0])[0]["status"], "unknown");
        assert!(!activity.blocks_parking());
        // Outside a prompt: the child's count, not an uncounted root turn.
        let late = t0 + STALE_AFTER + Duration::from_secs(5);
        let out = live(&mut activity, completed_with("child-1", "c-1", count(23718)), late);
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0]["sessionId"], "child-1");
        let rows = tasks(&out[0]);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!(
            (
                rows[0]["id"].as_str(),
                rows[0]["kind"].as_str(),
                rows[0]["status"].as_str()
            ),
            (Some("child-1"), Some("subagent"), Some("unknown"))
        );
        assert_eq!(rows[0]["usage"]["tokens"]["total_tokens"], 23718);
        assert_eq!(rows[0]["usage"]["cost"]["amount"], 0.028372);
        assert!(rows[0].get("turn").is_none(), "no root turn's count: {}", rows[0]);
        assert!(!activity.blocks_parking(), "a late count reopens nothing");
        assert!(!known(&activity.grok.paid, Some("c-1")));
        assert!(!known(&activity.grok.prompt_turns, Some("c-1")));
        // Its end still closes it, and a wake it owes is owed as before.
        let out = live(
            &mut activity,
            finished_as("sa-1", "child-1", "completed", true),
            late + Duration::from_secs(1),
        );
        assert_eq!(tasks(&out[0])[0]["status"], "succeeded");
        assert_eq!(tasks(&out[0])[1]["kind"], "wake");
        assert!(activity.blocks_parking());
        live(
            &mut activity,
            completed_with("root", "subagent-completed-sa-1", count(20877)),
            late + Duration::from_secs(9),
        );
        assert!(!activity.blocks_parking());
        // During a prompt: the child's turn is not the prompt's own, so
        // the prompt's own turn is still known from its answer alone.
        live(&mut activity, spawned_as("sa-2", "child-2", "b"), late);
        activity.grok.expire("root", late + STALE_AFTER);
        activity.grok.prompt_sent();
        let in_prompt = late + STALE_AFTER + Duration::from_secs(1);
        assert!(queued(&mut activity, queue(Some("p-5"), &[]), in_prompt).is_empty());
        let out = live(&mut activity, completed_with("child-2", "c-2", count(24000)), in_prompt);
        assert_eq!(out.len(), 1, "{out:?}");
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str()),
            (Some("child-2"), Some("subagent"))
        );
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 24000);
        assert!(!known(&activity.grok.prompt_turns, Some("c-2")));
        assert!(
            live(
                &mut activity,
                completed_with("root", "p-5", count(30000)),
                in_prompt + Duration::from_secs(1)
            )
            .is_empty(),
            "the prompt's own turn: its answer counts"
        );
        activity.grok.prompt_answered(Some(&response("p-5", count(30000))));
        assert!(known(&activity.grok.prompt_turns, Some("p-5")));
        // A child this host never saw spawned (started before this
        // attachment): known as a child by the root's id alone.
        activity.grok.attached("root");
        let out = live(
            &mut activity,
            completed_with("child-9", "c-9", count(25000)),
            in_prompt + Duration::from_secs(2),
        );
        assert_eq!(out.len(), 1, "{out:?}");
        let row = &tasks(&out[0])[0];
        assert_eq!(
            (row["id"].as_str(), row["kind"].as_str(), row["status"].as_str()),
            (Some("child-9"), Some("subagent"), Some("unknown"))
        );
        assert_eq!(row["usage"]["tokens"]["total_tokens"], 25000);
        // Without the root's id, a session neither watched nor spawned is
        // taken for the root's, as before.
        let mut fresh = Activity::default();
        let out = live(&mut fresh, completed_with("child-9", "c-9", count(25000)), t0);
        wake_row(&out, "c-9", None);
        // A late child's count that does not fit projects nothing.
        let bad = json!({"sessionId":"child-9","update":{"sessionUpdate":"turn_completed","prompt_id":"c-10","usage":{"inputTokens":1,"outputTokens":1,"totalTokens":5}}});
        assert!(live(&mut activity, bad, t0).is_empty());
        assert!(!known(&activity.grok.paid, Some("c-10")));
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
