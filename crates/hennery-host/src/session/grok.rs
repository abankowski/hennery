//! Grok Build's ACP v1 extensions. Only project task metadata into the outbox.
//! Completion frames also carry terminal output and host paths.
use serde_json::{Value, json};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp_activity::Activity;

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
