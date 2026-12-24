use herdr_git_panel::host::{available_agents, send_selection, SelectionDelivery};
use serde_json::{json, Value};
use std::{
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
    let mut unidentified = agent("w1:no-identity", "codex", "unknown");
    let fields = unidentified.as_object_mut().unwrap();
    fields.remove("terminal_id");
    fields.remove("agent_status");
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
        unidentified,
    ]
}

fn reply(mode: &str, request: &Value) -> Value {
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
            let mut target = agents()
                .into_iter()
                .find(|agent| agent["pane_id"] == request["params"]["target"])
                .unwrap();
            match mode {
                "moved" => target["workspace_id"] = json!("w3"),
                "replaced" => {
                    target["terminal_id"] = json!("replacement");
                }
                "revision" => {
                    target["revision"] = json!(4);
                }
                _ => (),
            }
            json!({"agent":target})
        }
        "pane.process_info" => {
            let pane = request["params"]["pane_id"].as_str().unwrap();
            let process = if matches!(pane, "w1:suspended" | "w1:plugin") {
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
        "pane.send_input" if mode == "uncertain" => {
            return json!({"error":{"code":"write_failed","message":"write failed"}});
        }
        "pane.send_input" => json!({"type":"ok"}),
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
        "comments",
        "cross_workspace",
        "popup",
        "moved",
        "self",
        "focus_failed",
        "replaced",
        "revision",
        "closed",
        "working",
        "blocked",
        "background",
        "not_ready",
        "launching",
        "no_identity",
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
                        writeln!(socket, "{}", reply(mode, &request)).unwrap();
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
                    Some("pane.send_input" | "pane.focus")
                )
            })
            .map(|request| {
                (
                    request["method"].as_str().unwrap(),
                    request["params"].clone(),
                )
            })
            .collect();
        let pane = target_pane(mode);
        let paste = (
            "pane.send_input",
            json!({"pane_id":pane, "text": payload(mode), "keys": []}),
        );
        match mode {
            "success" | "comments" | "cross_workspace" | "popup" | "working" | "blocked"
            | "focus_failed" => {
                assert_eq!(
                    writes,
                    [paste, ("pane.focus", json!({"pane_id":pane}))],
                    "{mode}"
                )
            }
            "uncertain" => assert_eq!(writes, [paste]),
            _ => assert!(writes.is_empty(), "{mode}: unexpected delivery or focus"),
        }
        assert!(!requests.iter().any(|request| matches!(
            request["method"].as_str(),
            Some("pane.send_keys" | "agent.send_keys" | "agent.prompt" | "pane.send_text")
        )));
        if mode == "outside" {
            assert!(requests.is_empty());
        } else {
            assert_eq!(requests[0]["method"], "session.snapshot");
            assert!(
                requests
                    .get(1)
                    .is_none_or(|request| request["method"] == "agent.get"),
                "{mode}: discovery must not probe foreground processes"
            );
        }
        // The harness writes only its temporary socket and fixture directory.
        fs::remove_file(socket).unwrap();
    }
}

fn target_pane(mode: &str) -> &'static str {
    match mode {
        "cross_workspace" | "popup" | "moved" => "w2:elsewhere",
        "working" => "w1:busy",
        "blocked" => "w1:blocked",
        "background" => "w1:suspended",
        "not_ready" => "w1:not-ready",
        "launching" => "w1:launching",
        "no_identity" => "w1:no-identity",
        _ => "w1:codex",
    }
}

fn payload(mode: &str) -> &'static str {
    if mode == "comments" {
        "/repo/中文/src/[x] file.rs:L12-L13\n\n这段为什么重试？\n请检查失败分支。"
    } else {
        "/repo/中文/src/[x] file.rs:L12-L13"
    }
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
    let mut expected = vec![
        "w2:elsewhere",
        "w1:codex",
        "w1:claude",
        "w1:pi",
        "w1:gemini",
        "w1:busy",
        "w1:blocked",
        "w1:unknown",
        "w1:suspended",
        "w1:not-ready",
        "w1:launching",
        "w1:no-identity",
    ];
    if mode == "popup" {
        expected.insert(8, "w1:plugin");
    }
    assert_eq!(
        targets
            .iter()
            .map(|target| target.pane_id.as_str())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(targets[0].name, "Review changes");
    assert_eq!(targets.last().unwrap().status, "unknown");
    let mut target = targets
        .into_iter()
        .find(|target| target.pane_id == target_pane(&mode))
        .unwrap();
    if mode == "self" {
        target.pane_id = "w1:plugin".into();
    }
    let oversized = "x".repeat(128 * 1024 + 1);
    let text = match mode.as_str() {
        "unsafe" => "unsafe\u{1b}[201~\r",
        "oversize" => oversized.as_str(),
        _ => payload(&mode),
    };
    let result = send_selection(&target, text);
    if matches!(
        mode.as_str(),
        "success" | "comments" | "cross_workspace" | "popup" | "working" | "blocked"
    ) {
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
            "not_ready" | "launching" => assert!(error.contains("input is not ready"), "{error}"),
            "no_identity" => assert!(error.contains("no terminal identity"), "{error}"),
            "background" => assert!(error.contains("foreground"), "{error}"),
            "unsafe" => assert!(error.contains("control characters"), "{error}"),
            "oversize" => assert!(error.contains("128 KiB"), "{error}"),
            "uncertain" => assert!(error.contains("may have reached"), "{error}"),
            _ => panic!("unknown test mode"),
        }
    }
}
