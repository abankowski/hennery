use hennery_host::{
    outbox::Outbox,
    session::{self, AgentCommand, Attach, Launch, SessionCmd, SessionOptions},
    uplink::Uplink,
};
use hennery_proto::frames::{AcpProtocolPreference, HostFrame, SessionBody, SessionConfig};
use serde_json::json;
use std::time::Duration;

async fn wait(uplink: &Uplink, predicate: impl Fn(&[HostFrame]) -> bool) -> Vec<HostFrame> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let frames = uplink.pending().unwrap();
            if predicate(&frames) {
                return frames;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("fixture actor deadline")
}
fn started(frames: &[HostFrame]) -> bool {
    frames.iter().any(|frame| {
        matches!(
            frame,
            HostFrame::Session {
                body: SessionBody::SessionStarted { .. },
                ..
            }
        )
    })
}
fn ended(frames: &[HostFrame]) -> bool {
    frames.iter().any(|frame| {
        matches!(
            frame,
            HostFrame::Session {
                body: SessionBody::TurnEnded { .. },
                ..
            }
        )
    })
}
fn fixture(protocol: AcpProtocolPreference, selected: u16, idle: Option<Duration>) -> (Uplink, session::SessionHandle) {
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.push(("FAKE_ACP_SELECTED".into(), selected.to_string()));
    let launch = Launch {
        hooks: None,
        request_id: "start".into(),
        session_id: "s".into(),
        attach: Attach::New,
        config: SessionConfig {
            protocol,
            ..Default::default()
        },
        agent,
        cwd: std::env::temp_dir(),
        profile: Default::default(),
        mcp_servers: vec![],
        mcp_source_policy: None,
    };
    let handle = session::launch(
        uplink.clone(),
        launch,
        SessionOptions {
            idle_timeout: idle,
            ..Default::default()
        },
    );
    (uplink, handle)
}

#[tokio::test]
async fn v2_resume_confirms_the_requested_model_even_when_the_alias_is_already_current() {
    const PIN: &str = "claude-opus-5-6";
    let root = tempfile::tempdir().unwrap();
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.push(("FAKE_ACP_MODEL_PIN".into(), "1".into()));
    agent.env.push(("FAKE_ACP_STEERING".into(), "1".into()));
    let handle = session::launch(
        uplink.clone(),
        Launch {
            hooks: None,
            request_id: "resume".into(),
            session_id: "s".into(),
            attach: Attach::Load {
                agent_session_id: "fixture".into(),
            },
            config: SessionConfig {
                protocol: AcpProtocolPreference::V2,
                model: Some(PIN.into()),
                pin_model: true,
                ..Default::default()
            },
            agent,
            cwd: root.path().to_owned(),
            profile: hennery_host::profile::Profile::Claude,
            mcp_servers: vec![],
            mcp_source_policy: None,
        },
        SessionOptions::default(),
    );
    let frames = wait(&uplink, |frames| {
        started(frames)
            || frames.iter().any(|frame| {
                matches!(
                    frame,
                    HostFrame::Session {
                        body: SessionBody::StartFailed { .. },
                        ..
                    }
                )
            })
    })
    .await;
    assert!(started(&frames), "{frames:?}");
    assert!(frames.iter().any(|frame| matches!(frame, HostFrame::Session {
        body: SessionBody::SessionStarted { indexed, .. }, ..
    } if indexed.config_evidence.as_ref().is_some_and(|evidence|
        evidence.actual.model.as_deref() == Some("opus") && evidence.confirms_model(PIN)
    ))));
    handle.send(SessionCmd::Close {
        request_id: "close".into(),
    });
    handle.finished().await;
}

#[tokio::test]
async fn v2_ack_waits_for_idle_and_background_prevents_idle_reaping() {
    let (uplink, handle) = fixture(AcpProtocolPreference::V2, 2, Some(Duration::from_millis(150)));
    wait(&uplink, started).await;
    assert!(handle.send(SessionCmd::Prompt {
        request_id: "p".into(),
        turn_id: "turn".into(),
        content: vec![json!({"type":"text","text":"hi"})],
        plugin_context: None
    }));
    wait(&uplink,|frames|frames.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::AcpUpdate{payload,..},..} if payload["update"]["state"]=="running"))).await;
    assert!(
        !ended(&uplink.pending().unwrap()),
        "prompt acknowledgement cannot end the turn"
    );
    wait(&uplink, ended).await;
    tokio::time::sleep(Duration::from_millis(220)).await;
    assert!(!handle.is_ended(), "background task must inhibit the idle reaper");
    let frames=wait(&uplink,|frames|frames.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::AcpUpdate{payload,..},..} if payload["update"].get("exitStatus").is_some()))).await;
    assert_eq!(
        frames
            .iter()
            .filter(|f| matches!(
                f,
                HostFrame::Session {
                    body: SessionBody::TurnEnded { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    wait(&uplink, |frames| {
        frames.iter().any(|f| {
            matches!(
                f,
                HostFrame::Session {
                    body: SessionBody::SessionParked { .. },
                    ..
                }
            )
        })
    })
    .await;
}

#[tokio::test]
async fn automatic_negotiates_v1_but_strict_v2_refuses_before_session_creation() {
    for (preference, success) in [(AcpProtocolPreference::V2V1, true), (AcpProtocolPreference::V2, false)] {
        let (uplink, handle) = fixture(preference, 1, None);
        let frames = wait(&uplink, |f| {
            started(f)
                || f.iter().any(|f| {
                    matches!(
                        f,
                        HostFrame::Session {
                            body: SessionBody::StartFailed { .. },
                            ..
                        }
                    )
                })
        })
        .await;
        assert_eq!(started(&frames), success);
        if success {
            assert!(frames.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::SessionStarted{indexed,..},..} if indexed.acp_protocol==Some(1)&&indexed.acp_fallback.is_some())));
            handle.send(SessionCmd::Close {
                request_id: "close".into(),
            });
            wait(&uplink, |f| {
                f.iter().any(|f| {
                    matches!(
                        f,
                        HostFrame::Session {
                            body: SessionBody::SessionClosed,
                            ..
                        }
                    )
                })
            })
            .await;
        }
    }
}

#[tokio::test]
async fn managed_adapter_feature_gap_falls_back_before_session_creation_or_refuses_strict_v2() {
    for (preference, automatic) in [(AcpProtocolPreference::V2V1, true), (AcpProtocolPreference::V2, false)] {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("wire-methods");
        let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
        let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
        agent
            .env
            .push(("FAKE_ACP_REQUEST_LOG".into(), log.to_string_lossy().into_owned()));
        let launch = Launch {
            hooks: None,
            request_id: "start".into(),
            session_id: "s".into(),
            attach: Attach::New,
            config: SessionConfig {
                protocol: preference,
                ..Default::default()
            },
            agent,
            cwd: directory.path().to_path_buf(),
            profile: hennery_host::profile::Profile::Claude,
            mcp_servers: vec![],
            mcp_source_policy: None,
        };
        let handle = session::launch(
            uplink.clone(),
            launch,
            SessionOptions {
                idle_timeout: None,
                ..Default::default()
            },
        );
        let frames = wait(&uplink, |frames| {
            started(frames)
                || frames.iter().any(|f| {
                    matches!(
                        f,
                        HostFrame::Session {
                            body: SessionBody::StartFailed { .. },
                            ..
                        }
                    )
                })
        })
        .await;
        let methods = std::fs::read_to_string(&log).unwrap();
        assert_eq!(methods.lines().next(), Some("initialize:2"));
        if automatic {
            assert!(started(&frames));
            assert_eq!(
                methods.lines().filter(|line| line.starts_with("session/new")).count(),
                1
            );
            assert!(methods.contains("initialize:1"));
            assert!(frames.iter().any(|frame| matches!(frame, HostFrame::Session {
                body: SessionBody::SessionStarted { indexed, .. }, ..
            } if indexed.acp_protocol == Some(1) && indexed.acp_fallback.as_ref().is_some_and(|reason| reason.contains("steering")))));
            handle.send(SessionCmd::Close {
                request_id: "close".into(),
            });
            wait(&uplink, |frames| {
                frames.iter().any(|frame| {
                    matches!(
                        frame,
                        HostFrame::Session {
                            body: SessionBody::SessionClosed,
                            ..
                        }
                    )
                })
            })
            .await;
        } else {
            assert!(!started(&frames));
            assert!(!methods.contains("session/new"));
            assert!(frames.iter().any(|frame| matches!(frame, HostFrame::Session {
                body: SessionBody::StartFailed { code, message, .. }, ..
            } if code == "acp_v2_feature_gap" && message.contains("steering"))));
        }
    }
}

#[tokio::test]
async fn unsupported_version_error_restarts_process_before_v1_initialization() {
    let directory = tempfile::tempdir().unwrap();
    let log = directory.path().join("methods");
    let processes = directory.path().join("processes");
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.extend([
        ("FAKE_ACP_REQUEST_LOG".into(), log.to_string_lossy().into_owned()),
        ("FAKE_ACP_PROCESS_LOG".into(), processes.to_string_lossy().into_owned()),
        ("FAKE_ACP_REJECT_V2".into(), "1".into()),
    ]);
    let handle = session::launch(
        uplink.clone(),
        Launch {
            hooks: None,
            request_id: "start".into(),
            session_id: "s".into(),
            attach: Attach::New,
            config: SessionConfig {
                protocol: AcpProtocolPreference::V2V1,
                ..Default::default()
            },
            agent,
            cwd: directory.path().to_path_buf(),
            profile: Default::default(),
            mcp_servers: vec![],
            mcp_source_policy: None,
        },
        SessionOptions {
            idle_timeout: None,
            ..Default::default()
        },
    );
    let frames = wait(&uplink, started).await;
    let processes = std::fs::read_to_string(processes).unwrap();
    let attempts: Vec<_> = processes.lines().map(|line| line.split_once(':').unwrap()).collect();
    assert_eq!(attempts.len(), 2);
    assert_eq!((attempts[0].1, attempts[1].1), ("2", "1"));
    assert_ne!(
        attempts[0].0, attempts[1].0,
        "fallback must create a fresh adapter process"
    );
    let methods = std::fs::read_to_string(log).unwrap();
    assert_eq!(
        methods.lines().filter(|line| line.starts_with("session/new:")).count(),
        1
    );
    assert!(frames.iter().any(|frame|matches!(frame, HostFrame::Session {
        body: SessionBody::SessionStarted { indexed, .. }, ..
    } if indexed.acp_protocol==Some(1)&&indexed.acp_fallback.as_ref().is_some_and(|reason|reason.contains("supports ACP v1")))));
    handle.send(SessionCmd::Close {
        request_id: "close".into(),
    });
    wait(&uplink, |frames| {
        frames.iter().any(|frame| {
            matches!(
                frame,
                HostFrame::Session {
                    body: SessionBody::SessionClosed,
                    ..
                }
            )
        })
    })
    .await;
}

#[tokio::test]
async fn native_claude_steers_over_prompt_and_holds_intermediate_idle() {
    use hennery_host::profile::Profile;
    use hennery_proto::frames::SteeringOutcome;
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.push(("FAKE_ACP_NATIVE".into(), "1".into()));
    let handle = session::launch(
        uplink.clone(),
        Launch {
            hooks: None,
            request_id: "start".into(),
            session_id: "s".into(),
            attach: Attach::New,
            config: SessionConfig {
                protocol: AcpProtocolPreference::V2,
                ..Default::default()
            },
            agent,
            cwd: std::env::temp_dir(),
            profile: Profile::Claude,
            mcp_servers: vec![],
            mcp_source_policy: None,
        },
        SessionOptions::default(),
    );
    wait(&uplink, started).await;
    assert!(handle.send(SessionCmd::Prompt {
        request_id: "p".into(),
        turn_id: "turn".into(),
        content: vec![json!({"type":"text","text":"hi"})],
        plugin_context: None
    }));
    wait(&uplink, |fs|fs.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::AcpUpdate{payload,..},..} if payload["update"]["state"]=="running"))).await;
    assert!(handle.send(SessionCmd::Steer {
        request_id: "steer".into(),
        turn_id: "turn".into(),
        content: vec![json!({"type":"text","text":"change"})]
    }));
    wait(&uplink, |fs|fs.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::AcpUpdate{payload,..},..} if payload["update"]["state"]=="idle"))).await;
    assert!(
        !ended(&uplink.pending().unwrap()),
        "idle before delivery acknowledgement must not finish the logical turn"
    );
    let frames = wait(&uplink, ended).await;
    assert!(frames.iter().any(|f|matches!(f,HostFrame::Session{body:SessionBody::SteeringResult{request_id,outcome:SteeringOutcome::Injected},..} if request_id=="steer")));
    assert_eq!(
        frames
            .iter()
            .filter(|f| matches!(
                f,
                HostFrame::Session {
                    body: SessionBody::TurnEnded { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    assert!(handle.send(SessionCmd::Close {
        request_id: "close".into()
    }));
}

#[tokio::test]
async fn ordinary_v1_start_reports_its_negotiated_protocol() {
    let (uplink, handle) = fixture(AcpProtocolPreference::V1, 1, None);
    let frames = wait(&uplink, started).await;
    assert!(frames.iter().any(|frame| matches!(frame, HostFrame::Session {
        body: SessionBody::SessionStarted { indexed, .. }, ..
    } if indexed.acp_protocol == Some(1) && indexed.acp_fallback.is_none())));
    assert!(handle.send(SessionCmd::Close {
        request_id: "close".into()
    }));
}

/// The host's facts of a turn steered into a usage limit, given to a collector
/// whose hat continues by itself: the turn failed, and its continuation waits
/// for the reset the adapter reported.
#[tokio::test]
async fn a_turn_steered_into_a_limit_fails_and_is_continued_after_the_reset() {
    use hennery_host::profile::Profile;
    use hennery_proto::frames::{SteeringOutcome, TurnOutcome};
    let resets_at = hennery_kernel::secret::unix_now() + 3600;
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.push(("FAKE_ACP_NATIVE".into(), "1".into()));
    agent.env.push(("FAKE_ACP_LIMIT_RESET".into(), resets_at.to_string()));
    let handle = session::launch(
        uplink.clone(),
        Launch {
            hooks: None,
            request_id: "start".into(),
            session_id: "s".into(),
            attach: Attach::New,
            config: SessionConfig {
                protocol: AcpProtocolPreference::V2,
                ..Default::default()
            },
            agent,
            cwd: std::env::temp_dir(),
            profile: Profile::Claude,
            mcp_servers: vec![],
            mcp_source_policy: None,
        },
        SessionOptions::default(),
    );
    wait(&uplink, started).await;
    let content = vec![json!({"type":"text","text":"hi"})];
    assert!(handle.send(SessionCmd::Prompt {
        request_id: "p".into(),
        turn_id: "turn".into(),
        content: content.clone(),
        plugin_context: None
    }));
    wait(&uplink, |fs| fs.iter().any(|f| matches!(f, HostFrame::Session { body: SessionBody::AcpUpdate { payload, .. }, .. } if payload["update"]["status"] == "completed"))).await;
    assert!(handle.send(SessionCmd::Steer {
        request_id: "steer".into(),
        turn_id: "turn".into(),
        content: vec![json!({"type":"text","text":"change"})]
    }));
    let frames = wait(&uplink, ended).await;
    assert!(frames.iter().any(|f| matches!(
        f,
        HostFrame::Session {
            body: SessionBody::SteeringResult {
                outcome: SteeringOutcome::Injected,
                ..
            },
            ..
        }
    )));

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hennery.db");
    let hosts = hennery_kernel::hosts::Hosts::open(&db).unwrap();
    let enrollment = hennery_kernel::hosts::Enrollment {
        public_key: "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a".into(),
        name: "fixture".into(),
        host_version: "fixture".into(),
        platform: "fixture".into(),
    };
    hosts.register("host", &enrollment, 0).unwrap();
    let hat = hosts.host("host").unwrap().unwrap().default_hat_id;
    let store = hennery_sessions::store::Store::open(&db).unwrap();
    store
        .create_session("s", "host", "claude", "/project", &hat, None)
        .unwrap();
    store.hat_auto_continue(&hat, Some(true)).unwrap();
    let mut seq = 0;
    for frame in &frames {
        let HostFrame::Session { body, .. } = frame else {
            continue;
        };
        if matches!(body, SessionBody::TurnStarted { .. }) {
            assert!(store.open_turn("s", "turn", &content).unwrap());
        }
        if let SessionBody::TurnEnded { outcome, error, .. } = body {
            assert_eq!(*outcome, TurnOutcome::Failed);
            assert!(error.as_ref().unwrap().starts_with("Usage limit reached: {"));
        }
        seq += 1;
        store.ingest("s", seq, body).unwrap();
    }
    let queue = store.operator_prompt_queue("s").unwrap();
    assert_eq!(queue.len(), 1);
    assert!(queue[0].reason.as_ref().unwrap().starts_with("Scheduled for"));
    let conn = hennery_kernel::db::open(&db).unwrap();
    let at: i64 = conn
        .query_row("SELECT retry_after FROM session_dispatch_queue", [], |r| r.get(0))
        .unwrap();
    assert_eq!(at, resets_at * 1000);
    assert!(handle.send(SessionCmd::Close {
        request_id: "close".into()
    }));
}

/// A session whose adapter plays the updates its prompt's text lists.
fn scripted() -> (Uplink, session::SessionHandle) {
    let (uplink, _) = Uplink::new(Outbox::open_in_memory().unwrap());
    let mut agent = AgentCommand::parse(env!("CARGO_BIN_EXE_hennery-fake-v2")).unwrap();
    agent.env.push(("FAKE_ACP_NATIVE".into(), "1".into()));
    agent.env.push(("FAKE_ACP_SCRIPTED".into(), "1".into()));
    let handle = session::launch(
        uplink.clone(),
        Launch {
            hooks: None,
            request_id: "start".into(),
            session_id: "s".into(),
            attach: Attach::New,
            config: SessionConfig {
                protocol: AcpProtocolPreference::V2,
                ..Default::default()
            },
            agent,
            cwd: std::env::temp_dir(),
            profile: hennery_host::profile::Profile::Claude,
            mcp_servers: vec![],
            mcp_source_policy: None,
        },
        SessionOptions::default(),
    );
    (uplink, handle)
}

/// The adapter reports a window only when it changes, so a limit that ended one
/// turn may end the next with a notice alone. A rejection that ended no turn, or
/// came in a cancelled one, is not the reason of a later error.
#[tokio::test]
async fn only_a_limit_that_ended_a_turn_is_known_in_the_next_one() {
    use hennery_proto::frames::TurnOutcome::{self, Cancelled, Completed, Failed};
    let rejected = json!({"sessionUpdate":"usage_update","used":1,"size":2,"_meta":{"_claude/rateLimit":{
        "status":"rejected","rateLimitType":"seven_day","resetsAt":hennery_kernel::secret::unix_now() + 3600}}});
    let notice = json!({"sessionUpdate":"notice","severity":"error","title":"words"});
    let idle =
        |reason: &str| json!({"sessionUpdate":"state_update","state":"idle","stopReason":reason,"background":[]});
    let both = |reason: &str| json!([rejected, notice, idle(reason)]);
    for (first, outcomes) in [
        (both("end_turn"), [Failed, Failed]),
        (json!([rejected, idle("end_turn")]), [Completed, Completed]),
        (both("cancelled"), [Cancelled, Completed]),
    ] {
        let (uplink, handle) = scripted();
        wait(&uplink, started).await;
        let ends = |frames: &[HostFrame]| -> Vec<TurnOutcome> {
            let outcome = |frame: &HostFrame| match frame {
                HostFrame::Session {
                    body: SessionBody::TurnEnded { outcome, .. },
                    ..
                } => Some(*outcome),
                _ => None,
            };
            frames.iter().filter_map(outcome).collect()
        };
        let mut frames = vec![];
        for (turn, script) in [first.clone(), json!([notice, idle("end_turn")])].iter().enumerate() {
            assert!(handle.send(SessionCmd::Prompt {
                request_id: format!("p{turn}"),
                turn_id: format!("t{turn}"),
                content: vec![json!({"type":"text","text":script.to_string()})],
                plugin_context: None
            }));
            frames = wait(&uplink, |frames| ends(frames).len() > turn).await;
        }
        assert_eq!(ends(&frames), outcomes, "{first}");
        assert!(handle.send(SessionCmd::Close {
            request_id: "close".into()
        }));
    }
}

/// A turn that a limit ended still counts its model calls, by the idle's count
/// or, without one, by the calls; and a limit reported on a subagent's session
/// is not the root turn's.
#[tokio::test]
async fn a_turn_ended_by_a_limit_counts_its_model_calls_and_a_subagents_limit_ends_no_turn() {
    use hennery_proto::{
        frames::TurnOutcome,
        usage::{Precision, SubagentCounted},
    };
    let call = |total: u64| {
        json!({"sessionUpdate":"token_usage","usage":{"totalTokens":total,"inputTokens":total - 100,
            "cachedReadTokens":0,"cachedWriteTokens":0,"outputTokens":100,"thoughtTokens":0}})
    };
    let rejected = json!({"sessionUpdate":"usage_update","used":1,"size":2,"_meta":{"_claude/rateLimit":{
        "status":"rejected","rateLimitType":"seven_day","resetsAt":hennery_kernel::secret::unix_now() + 3600}}});
    let notice = json!({"sessionUpdate":"notice","severity":"error","title":"words"});
    let sub = |update: &serde_json::Value| json!({"sessionId":"sub","update":update});
    let idle = |count: serde_json::Value| {
        json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
            "_meta":{"quota":{"token_count":count,"model_usage":[]}}})
    };
    let count =
        json!({"totalTokens":9000,"inputTokens":8800,"cachedInputTokens":0,"cachedWriteTokens":0,"outputTokens":200});
    let uncounted = || idle(serde_json::Value::Null);
    for (signals, end, outcome, tokens, precision) in [
        // The last call is reported after the signals: a count, not work.
        (
            [rejected.clone(), notice.clone()],
            uncounted(),
            TurnOutcome::Failed,
            8000,
            Precision::Approximate,
        ),
        (
            [rejected.clone(), notice.clone()],
            idle(count),
            TurnOutcome::Failed,
            9000,
            Precision::Exact,
        ),
        (
            [sub(&rejected), sub(&notice)],
            uncounted(),
            TurnOutcome::Completed,
            8000,
            Precision::Approximate,
        ),
    ] {
        let (uplink, handle) = scripted();
        wait(&uplink, started).await;
        let [first, second] = signals;
        let script = json!([call(5000), sub(&call(2000)), first, second, call(3000), end]);
        let content = vec![json!({"type":"text","text":script.to_string()})];
        assert!(handle.send(SessionCmd::Prompt {
            request_id: "p".into(),
            turn_id: "turn".into(),
            content: content.clone(),
            plugin_context: None
        }));
        let frames = wait(&uplink, ended).await;
        let store = hennery_sessions::store::Store::open_in_memory().unwrap();
        store
            .create_session("s", "host", "claude", "/project", "hat", None)
            .unwrap();
        let mut seq = 0;
        for frame in &frames {
            let HostFrame::Session { body, .. } = frame else {
                continue;
            };
            if matches!(body, SessionBody::TurnStarted { .. }) {
                assert!(store.open_turn("s", "turn", &content).unwrap());
            }
            if let SessionBody::TurnEnded {
                outcome: got, error, ..
            } = body
            {
                assert_eq!(*got, outcome, "{script}");
                assert_eq!(error.is_some(), outcome == TurnOutcome::Failed);
            }
            seq += 1;
            store.ingest("s", seq, body).unwrap();
        }
        let usage = store.session_usage("s").unwrap().unwrap();
        let turn = usage.last_turn.unwrap().usage.expect("a counted turn");
        assert_eq!(
            (turn.tokens.total_tokens, turn.precision),
            (tokens, precision),
            "{script}"
        );
        let child = turn.subagents.unwrap();
        assert_eq!((child.calls, child.tokens.total_tokens), (1, 2000));
        if precision == Precision::Approximate {
            assert_eq!(child.counted, SubagentCounted::Apart);
        }
        assert!(handle.send(SessionCmd::Close {
            request_id: "close".into()
        }));
    }
}
