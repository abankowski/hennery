//! Small raw-wire fixture: prompt acceptance and foreground/background lifecycle
//! are deliberately separated. It never launches tools or models.
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    sync::{Arc, Mutex},
    time::Duration,
};

fn send(out: &Arc<Mutex<io::Stdout>>, value: Value) {
    let mut out = out.lock().unwrap();
    writeln!(out, "{value}").unwrap();
    out.flush().unwrap();
}
fn update(out: &Arc<Mutex<io::Stdout>>, value: Value) {
    send(
        out,
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"fixture","update":value}}),
    );
}
/// A Fable limit met just after a steered message, as claude-agent-acp 0.119.2
/// sent it on 27 December 2026 (ids and texts replaced): the turn ends with a
/// plain `end_turn`, and only the rejected window and the notice tell why.
fn steered_into_a_limit(out: &Arc<Mutex<io::Stdout>>, resets_at: i64) {
    let window = |status: &str| {
        json!({"sessionUpdate":"usage_update","used":120000,"size":200000,"_meta":{"_claude/rateLimit":{
            "status":status,"rateLimitType":"seven_day_overage_included","resetsAt":resets_at}}})
    };
    for value in [
        json!({"sessionUpdate":"user_message","messageId":"steered","content":[{"type":"text","text":"change"}]}),
        json!({"sessionUpdate":"cursor_update","cursorId":"before:steered"}),
        window("rejected"),
        json!({"sessionUpdate":"notice","severity":"error","title":"You've hit your limit"}),
        json!({"sessionUpdate":"cursor_update","cursorId":"after:steered"}),
        json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[],
            "usage":{"inputTokens":0,"outputTokens":0,"totalTokens":0}}),
    ] {
        update(out, value);
    }
}
/// The work of the turn before that message.
fn work_near_a_limit(out: &Arc<Mutex<io::Stdout>>, resets_at: i64) {
    for value in [
        json!({"sessionUpdate":"agent_message_chunk","messageId":"a","content":{"type":"text","text":"working"}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","title":"ls","status":"in_progress"}),
        json!({"sessionUpdate":"usage_update","used":110000,"size":200000}),
        json!({"sessionUpdate":"usage_update","used":120000,"size":200000,"_meta":{"_claude/rateLimit":{
            "status":"allowed_warning","rateLimitType":"seven_day_overage_included","resetsAt":resets_at}}}),
        json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"ls"}),
        json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}),
    ] {
        update(out, value);
    }
}
fn main() {
    let out = Arc::new(Mutex::new(io::stdout()));
    let selected = std::env::var("FAKE_ACP_SELECTED")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .unwrap_or(2);
    let native = std::env::var("FAKE_ACP_NATIVE").as_deref() == Ok("1");
    let limit: Option<i64> = std::env::var("FAKE_ACP_LIMIT_RESET").ok().and_then(|v| v.parse().ok());
    // The prompt's text is the turn: a list of updates after `running`.
    let scripted = std::env::var("FAKE_ACP_SCRIPTED").as_deref() == Ok("1");
    let model_pin_fixture = std::env::var("FAKE_ACP_MODEL_PIN").as_deref() == Ok("1");
    let model_options = if model_pin_fixture {
        json!([{"configId":"model","name":"Model","category":"model","type":"select","currentValue":"opus",
            "options":[{"value":"opus","name":"Opus 5.6"}]}])
    } else {
        json!([])
    };
    let mut native_prompts = 0;
    let mut wire_version = selected;
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let method = message["method"].as_str().unwrap_or("");
        let id = message["id"].clone();
        let requested = message["params"]["protocolVersion"].as_u64().unwrap_or(2) as u16;
        if method == "initialize" {
            wire_version = selected.min(requested);
        }
        let selected = wire_version;
        if let Ok(path) = std::env::var("FAKE_ACP_REQUEST_LOG") {
            let mut log = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .unwrap();
            writeln!(log, "{method}:{selected}").unwrap();
        }
        if method == "initialize" {
            if let Ok(path) = std::env::var("FAKE_ACP_PROCESS_LOG") {
                let mut log = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(path)
                    .unwrap();
                writeln!(log, "{}:{requested}", std::process::id()).unwrap();
            }
            if requested == 2 && std::env::var("FAKE_ACP_REJECT_V2").as_deref() == Ok("1") {
                send(
                    &out,
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32022,
                    "message":"Unsupported protocol version","data":{"requested":2,"supported":[1]}}}),
                );
                continue;
            }
        }
        let result = match method {
            "initialize" => {
                if native {
                    json!({"protocolVersion":2,"info":{"name":"@agentclientprotocol/claude-agent-acp","version":"0.115.1"},"capabilities":{"session":{}}})
                } else if selected == 1 {
                    json!({"protocolVersion":1,"agentCapabilities":{}})
                } else {
                    json!({"protocolVersion":2,"info":{"name":"fixture","version":"0"},"capabilities":{"session":{}},"_meta":{"steering":{"supported":std::env::var("FAKE_ACP_STEERING").as_deref()==Ok("1")}}})
                }
            }
            "session/new" | "session/resume" | "session/load" => {
                json!({"sessionId":"fixture","configOptions":model_options})
            }
            "session/set_config_option" if model_pin_fixture => {
                let params = &message["params"];
                assert_eq!(params["configId"], "model");
                assert_eq!(params["type"], "id");
                assert_eq!(params["value"], "claude-opus-5-6");
                json!({"configOptions":model_options})
            }
            "session/prompt" => {
                if scripted {
                    send(&out, json!({"jsonrpc":"2.0","id":id,"result":{"messageId":"m"}}));
                    update(
                        &out,
                        json!({"sessionUpdate":"state_update","state":"running","background":[]}),
                    );
                    let text = message["params"]["prompt"][0]["text"].as_str().unwrap();
                    for value in serde_json::from_str::<Vec<Value>>(text).unwrap() {
                        if value["sessionId"].is_string() {
                            // A subagent's, on its own session.
                            send(&out, json!({"jsonrpc":"2.0","method":"session/update","params":value}));
                        } else {
                            update(&out, value);
                        }
                    }
                    continue;
                } else if native {
                    native_prompts += 1;
                    if native_prompts == 1 {
                        send(&out, json!({"jsonrpc":"2.0","id":id,"result":{"messageId":"first"}}));
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
                        );
                        if let Some(resets_at) = limit {
                            work_near_a_limit(&out, resets_at);
                        }
                    } else {
                        assert!(
                            message["params"]["idempotencyKey"]
                                .as_str()
                                .unwrap()
                                .starts_with("hennery-steer:")
                        );
                        if let Some(resets_at) = limit {
                            send(&out, json!({"jsonrpc":"2.0","id":id,"result":{"messageId":"steered"}}));
                            steered_into_a_limit(&out, resets_at);
                            continue;
                        }
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
                        );
                        std::thread::sleep(Duration::from_millis(150));
                        send(&out, json!({"jsonrpc":"2.0","id":id,"result":{"messageId":"steered"}}));
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
                        );
                        std::thread::sleep(Duration::from_millis(50));
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
                        );
                    }
                    continue;
                } else if selected == 1 {
                    json!({"stopReason":"end_turn"})
                } else {
                    send(&out, json!({"jsonrpc":"2.0","id":id,"result":{"messageId":"m"}}));
                    let out = out.clone();
                    std::thread::spawn(move || {
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"running","background":[]}),
                        );
                        std::thread::sleep(Duration::from_millis(100));
                        update(
                            &out,
                            json!({"sessionUpdate":"terminal_update","terminalId":"t","command":"fixture"}),
                        );
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"idle","stopReason":"end_turn","background":[{"type":"terminal","terminalId":"t"}]}),
                        );
                        std::thread::sleep(Duration::from_millis(450));
                        update(
                            &out,
                            json!({"sessionUpdate":"terminal_update","terminalId":"t","exitStatus":{"exitCode":0}}),
                        );
                        update(
                            &out,
                            json!({"sessionUpdate":"state_update","state":"idle","background":[]}),
                        );
                    });
                    continue;
                }
            }
            "session/close" => json!({}),
            "session/cancel" => continue,
            _ => {
                if !id.is_null() {
                    send(
                        &out,
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"unsupported fixture request"}}),
                    );
                }
                continue;
            }
        };
        send(&out, json!({"jsonrpc":"2.0","id":id,"result":result}));
    }
}
