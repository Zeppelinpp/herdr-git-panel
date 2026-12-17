use herdr_git_panel::host::{available_agents, send_selection, SelectionDelivery};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

fn agent(pane: &str, kind: &str, status: &str) -> Value {
    json!({"pane_id":pane,"agent":kind,"agent_status":status,"name":pane,
        "workspace_id":"w1","tab_id":"w1:t1","terminal_id":format!("term-{pane}"),"revision":3})
}

fn other_workspace() -> Value {
    let mut target = agent("w2:elsewhere", "codex", "idle");
    target["workspace_id"] = json!("w2");
    target["tab_id"] = json!("w2:t1");
    target["tokens"] = json!({"thread_title": "Review changes"});
    target
}

fn agents() -> Vec<Value> {
    let mut not_ready = agent("w1:not-ready", "codex", "idle");
    not_ready["interactive_ready"] = json!(false);
    let mut launching = agent("w1:launching", "codex", "idle");
    launching["launch_pending"] = json!(true);
    vec![
        agent("w1:codex", "codex", "idle"),
        agent("w1:claude", "claude", "done"),
        agent("w1:pi", "pi", "idle"),
        agent("w1:gemini", "gemini", "idle"),
        agent("w1:busy", "codex", "working"),
        agent("w1:blocked", "codex", "blocked"),
        agent("w1:unknown", "codex", "unknown"),
        agent("w1:plugin", "codex", "idle"),
        agent("w1:suspended", "codex", "idle"),
        other_workspace(),
        not_ready,
        launching,
    ]
}

fn reply(mode: &str, request: &Value, process_reads: &mut HashMap<String, usize>) -> Value {
    let method = request["method"].as_str().unwrap();
    let result = match method {
        "session.snapshot" => json!({"snapshot": {
            "workspaces": [
                {"workspace_id":"w2", "label":"Other"},
                {"workspace_id":"w1", "label":"Current"}
            ],
            "agents": agents()
        }}),
        "agent.get" => {
            if mode == "closed" {
                return json!({"error":{"code":"pane_not_found","message":"Pane closed"}});
            }
            let mut target = match request["params"]["target"].as_str().unwrap() {
                "w1:codex" => agent("w1:codex", "codex", "idle"),
                "w2:elsewhere" => other_workspace(),
                unexpected => panic!("Unexpected target: {unexpected}"),
            };
            match mode {
                "moved" => target["workspace_id"] = json!("w3"),
                "replaced" => {
                    target["terminal_id"] = json!("replacement");
                }
                "revision" => {
                    target["revision"] = json!(4);
                }
                "blocked" => {
                    target["agent_status"] = json!("blocked");
                }
                _ => (),
            }
            json!({"agent":target})
        }
        "pane.process_info" => {
            let pane = request["params"]["pane_id"].as_str().unwrap();
            let reads = process_reads.entry(pane.to_string()).or_default();
            *reads += 1;
            let process = if matches!(pane, "w1:suspended" | "w1:plugin")
                || (mode == "background" && pane == "w1:codex" && *reads > 1)
            {
                json!({"name":"zsh","argv0":"zsh","argv":["zsh","-c","echo codex"]})
            } else if pane == "w1:claude" {
                json!({"name":"node","argv0":"node","argv":["node","/lib/node_modules/@anthropic-ai/claude-code/cli.js"]})
            } else if pane == "w1:pi" {
                json!({"name":"node","argv0":"node","argv":["node","/lib/node_modules/@mariozechner/pi-coding-agent/dist/cli.js"]})
            } else if pane == "w1:gemini" {
                json!({"name":"node","argv0":"node","argv":["node","/lib/node_modules/@google/gemini-cli/dist/index.js"]})
            } else {
                json!({"name":"codex","argv0":"codex","argv":["/vendor/codex-darwin-arm64/codex"]})
            };
            json!({"process_info":{"foreground_processes":[process]}})
        }
        "pane.send_text" if mode == "uncertain" => {
            return json!({"error":{"code":"write_failed","message":"write failed"}});
        }
        "pane.send_text" => json!({"type":"pane_text_sent"}),
        "pane.focus" if mode == "focus_failed" => {
            return json!({"error":{"code":"pane_not_found","message":"Pane closed"}});
        }
        "pane.focus" => json!({"type":"pane_info","pane":{"pane_id":request["params"]["pane_id"]}}),
        _ => panic!("Unexpected Herdr request: {request}"),
    };
    json!({"result": result})
}

#[test]
fn delivery_revalidates_pastes_once_and_focuses_only_after_paste_succeeds() {
    for mode in [
        "success",
        "cross_workspace",
        "popup",
        "moved",
        "self",
        "focus_failed",
        "replaced",
        "revision",
        "closed",
        "blocked",
        "background",
        "unsafe",
        "oversize",
        "uncertain",
        "outside",
    ] {
        let root = tempfile::Builder::new()
            .prefix("agent-delivery-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = root.path().join("herdr.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let running = Arc::clone(&stop);
        let requests = Arc::clone(&recorded);
        let server = thread::spawn(move || {
            let mut process_reads = HashMap::new();
            while !running.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut socket, _)) => {
                        socket.set_nonblocking(false).unwrap();
                        socket
                            .set_read_timeout(Some(Duration::from_secs(3)))
                            .unwrap();
                        let mut line = String::new();
                        BufReader::new(socket.try_clone().unwrap())
                            .read_line(&mut line)
                            .unwrap();
                        let request: Value = serde_json::from_str(&line).unwrap();
                        requests.lock().unwrap().push(request.clone());
                        writeln!(socket, "{}", reply(mode, &request, &mut process_reads)).unwrap();
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1))
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        let mut probe = Command::new(std::env::current_exe().unwrap());
        probe
            .args(["--exact", "agent_delivery_probe", "--nocapture"])
            .env("HERDR_TEST_DELIVERY_MODE", mode)
            .env("HERDR_ENV", if mode == "outside" { "0" } else { "1" })
            .env("HERDR_SOCKET_PATH", &socket);
        if mode == "popup" {
            probe
                .env_remove("HERDR_WORKSPACE_ID")
                .env_remove("HERDR_PANE_ID")
                .env("HERDR_PLUGIN_ENTRYPOINT_ID", "diff")
                .env("HERDR_PLUGIN_CONTEXT_JSON", r#"{"workspace_id":"w1"}"#);
        } else {
            probe
                .env("HERDR_WORKSPACE_ID", "w1")
                .env("HERDR_PANE_ID", "w1:plugin");
        }
        let output = probe.output().unwrap();
        stop.store(true, Ordering::SeqCst);
        server.join().unwrap();
        assert!(
            output.status.success(),
            "{mode}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let requests = recorded.lock().unwrap();
        let writes: Vec<_> = requests
            .iter()
            .filter(|request| {
                matches!(
                    request["method"].as_str(),
                    Some("pane.send_text" | "pane.focus")
                )
            })
            .map(|request| {
                (
                    request["method"].as_str().unwrap(),
                    request["params"].clone(),
                )
            })
            .collect();
        let pane = if matches!(mode, "cross_workspace" | "popup") {
            "w2:elsewhere"
        } else {
            "w1:codex"
        };
        let paste = ("pane.send_text", json!({"pane_id":pane, "text": payload()}));
        match mode {
            "success" | "cross_workspace" | "popup" | "focus_failed" => assert_eq!(
                writes,
                [paste, ("pane.focus", json!({"pane_id":pane}))],
                "{mode}"
            ),
            "uncertain" => assert_eq!(writes, [paste]),
            _ => assert!(writes.is_empty(), "{mode}: unexpected delivery or focus"),
        }
        assert!(!requests.iter().any(|request| matches!(
            request["method"].as_str(),
            Some("pane.send_keys" | "agent.send_keys" | "agent.prompt" | "pane.send_input")
        )));
        if mode == "outside" {
            assert!(requests.is_empty());
        }
        // The harness writes only its temporary socket and fixture directory.
        fs::remove_file(socket).unwrap();
    }
}

fn payload() -> &'static str {
    "/repo/中文/src/[x] file.rs:L12-L13"
}

#[test]
fn agent_delivery_probe() {
    let Ok(mode) = std::env::var("HERDR_TEST_DELIVERY_MODE") else {
        return;
    };
    if mode == "outside" {
        assert!(available_agents()
            .unwrap_err()
            .to_string()
            .contains("Herdr-managed"));
        return;
    }
    let targets = available_agents().unwrap();
    assert_eq!(
        targets
            .iter()
            .map(|target| target.pane_id.as_str())
            .collect::<Vec<_>>(),
        vec![
            "w2:elsewhere",
            "w1:codex",
            "w1:claude",
            "w1:pi",
            "w1:gemini"
        ]
    );
    assert_eq!(targets[0].name, "Review changes");
    let mut target = if matches!(mode.as_str(), "cross_workspace" | "popup" | "moved") {
        targets[0].clone()
    } else {
        targets[1].clone()
    };
    if mode == "self" {
        target.pane_id = "w1:plugin".into();
    }
    let oversized = "x".repeat(128 * 1024 + 1);
    let text = match mode.as_str() {
        "unsafe" => "unsafe\u{1b}[201~\r",
        "oversize" => oversized.as_str(),
        _ => payload(),
    };
    let result = send_selection(&target, text);
    if matches!(mode.as_str(), "success" | "cross_workspace" | "popup") {
        assert!(matches!(result.unwrap(), SelectionDelivery::Focused));
    } else if mode == "focus_failed" {
        let SelectionDelivery::FocusFailed(error) = result.unwrap() else {
            panic!("expected a confirmed paste with a focus error");
        };
        assert!(error.to_string().contains("Pane closed"));
    } else {
        let error = format!("{:#}", result.unwrap_err());
        match mode.as_str() {
            "self" => assert!(error.contains("current pane"), "{error}"),
            "replaced" | "revision" | "moved" => {
                assert!(error.contains("changed occupants"), "{error}")
            }
            "closed" => assert!(error.contains("no longer available"), "{error}"),
            "blocked" => assert!(error.contains("no longer ready"), "{error}"),
            "background" => assert!(error.contains("foreground"), "{error}"),
            "unsafe" => assert!(error.contains("control characters"), "{error}"),
            "oversize" => assert!(error.contains("128 KiB"), "{error}"),
            "uncertain" => assert!(error.contains("may have reached"), "{error}"),
            _ => panic!("unknown test mode"),
        }
    }
}
