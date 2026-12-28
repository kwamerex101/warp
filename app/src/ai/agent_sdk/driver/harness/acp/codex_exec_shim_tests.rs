use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::*;
use crate::ai::agent_sdk::driver::harness::acp::protocol::{
    SessionUpdate, SessionUpdateParams, ToolCallStatus, ToolKind,
};

const FIRST_TURN: &str = include_str!("testdata/codex_exec_first_turn.jsonl");
const RESUME_TURN: &str = include_str!("testdata/codex_exec_resume_turn.jsonl");
const TURN_FAILED: &str = include_str!("testdata/codex_exec_turn_failed.jsonl");
const SYNTHETIC_ITEMS: &str = include_str!("testdata/codex_exec_synthetic_items.jsonl");

fn testdata(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/ai/agent_sdk/driver/harness/acp/testdata")
        .join(name)
}

/// Maps every event of a recorded run, checking each update parses as the client reads it.
fn map_fixture(fixture: &str, turn: u64) -> (MapState, Vec<Value>) {
    let mut state = MapState::new(turn, PathBuf::from("/tmp/fixture"));
    let mut updates = Vec::new();
    for line in fixture.lines().filter(|line| !line.trim().is_empty()) {
        let event: Value = serde_json::from_str(line).expect("fixture line is JSON");
        updates.extend(map_codex_event(&mut state, &event));
    }
    for update in &updates {
        parse_update(update);
    }
    (state, updates)
}

fn parse_update(update: &Value) -> SessionUpdate {
    let params: SessionUpdateParams =
        serde_json::from_value(json!({ "update": update })).expect("update parses");
    assert!(
        !matches!(params.update, SessionUpdate::Unsupported),
        "unsupported update {update}"
    );
    params.update
}

fn kinds(updates: &[Value]) -> Vec<&str> {
    updates
        .iter()
        .map(|update| update["sessionUpdate"].as_str().unwrap_or_default())
        .collect()
}

#[test]
fn maps_recorded_first_turn() {
    let (state, updates) = map_fixture(FIRST_TURN, 1);
    assert_eq!(
        state.thread_id.as_deref(),
        Some("01a255c2-2fc1-7550-94db-c8f262060829")
    );
    assert!(state.turn_completed);
    assert!(state.failure.is_none());
    assert_eq!(
        kinds(&updates),
        [
            "agent_message_chunk",
            "tool_call",
            "tool_call_update",
            "agent_message_chunk"
        ]
    );

    assert_eq!(
        updates[0]["content"]["text"],
        "I’ll list the contents of the current directory."
    );
    assert_eq!(updates[0]["messageId"], "codex-1-item_0");

    let SessionUpdate::ToolCall { call } = parse_update(&updates[1]) else {
        panic!("expected a tool call");
    };
    assert_eq!(call.tool_call_id, "codex-1-item_1");
    assert_eq!(call.title.as_deref(), Some("ls -1a"));
    assert_eq!(call.kind, Some(ToolKind::Execute));
    assert_eq!(call.status, Some(ToolCallStatus::InProgress));
    assert_eq!(
        call.raw_input,
        Some(json!({ "command": "/bin/zsh -lc 'ls -1a'" }))
    );

    let SessionUpdate::ToolCallUpdate { call } = parse_update(&updates[2]) else {
        panic!("expected a tool call update");
    };
    assert_eq!(call.tool_call_id, "codex-1-item_1");
    assert_eq!(call.status, Some(ToolCallStatus::Completed));
    assert_eq!(
        updates[2]["content"][0]["content"]["text"],
        ".\n..\na.txt\nb.md\npodcli-clips\n"
    );
    assert_eq!(updates[2]["rawOutput"]["exit_code"], 0);

    assert_eq!(updates[3]["messageId"], "codex-1-item_2");
    assert_eq!(
        updates[3]["content"]["text"],
        "- `a.txt`\n- `b.md`\n- `podcli-clips`\n\nDONE"
    );
}

#[test]
fn maps_recorded_resume_turn_with_file_change() {
    let (state, updates) = map_fixture(RESUME_TURN, 2);
    assert!(state.turn_completed);
    assert_eq!(
        kinds(&updates),
        [
            "agent_message_chunk",
            "tool_call",
            "tool_call_update",
            "tool_call",
            "tool_call_update",
            "agent_message_chunk"
        ]
    );
    let SessionUpdate::ToolCall { call } = parse_update(&updates[1]) else {
        panic!("expected a tool call");
    };
    assert_eq!(call.tool_call_id, "codex-2-item_1");
    assert_eq!(call.title.as_deref(), Some("Edit c.txt"));
    assert_eq!(call.kind, Some(ToolKind::Edit));
    assert_eq!(call.status, Some(ToolCallStatus::InProgress));
    let locations = call.locations.expect("locations");
    assert_eq!(locations[0].path, "/tmp/fixture/c.txt");

    let SessionUpdate::ToolCallUpdate { call } = parse_update(&updates[2]) else {
        panic!("expected a tool call update");
    };
    assert_eq!(call.status, Some(ToolCallStatus::Completed));
    assert_eq!(updates[2]["content"][0]["content"]["text"], "add c.txt");
    assert_eq!(updates[5]["content"]["text"], "DONE");
}

#[test]
fn maps_recorded_turn_failure() {
    let (state, updates) = map_fixture(TURN_FAILED, 1);
    assert!(!state.turn_completed);
    assert_eq!(
        state.failure.as_deref(),
        Some(
            "The 'no-such-model-xyz' model is not supported when using Codex with a ChatGPT account."
        )
    );
    // The two non-fatal `error` items are shown as thoughts.
    assert_eq!(
        kinds(&updates),
        ["agent_thought_chunk", "agent_thought_chunk"]
    );
    assert!(
        updates[1]["content"]["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Model metadata for `no-such-model-xyz`"))
    );

    let outcome = turn_outcome(
        &state,
        Err(std::io::Error::other("not waited")),
        "noise on stderr",
    );
    let error = outcome.expect_err("the turn failed");
    assert!(error.contains("not supported when using Codex with a ChatGPT account"));
    assert!(!error.contains("noise"));
}

#[test]
fn maps_other_item_kinds() {
    let (state, updates) = map_fixture(SYNTHETIC_ITEMS, 3);
    assert!(state.turn_completed);
    assert_eq!(
        kinds(&updates),
        [
            "agent_thought_chunk",
            "plan",
            "plan",
            "tool_call",
            "tool_call_update",
            "tool_call",
            "tool_call_update",
            "tool_call",
            "tool_call",
            "agent_message_chunk"
        ]
    );
    assert_eq!(updates[0]["content"]["text"], "**Planning** the change");

    let SessionUpdate::Plan { entries } = parse_update(&updates[2]) else {
        panic!("expected a plan");
    };
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].content, "Read the config");
    assert_eq!(entries[0].status.as_deref(), Some("completed"));
    assert_eq!(entries[1].status.as_deref(), Some("pending"));

    // A command that exited non-zero failed.
    let SessionUpdate::ToolCallUpdate { call } = parse_update(&updates[4]) else {
        panic!("expected a tool call update");
    };
    assert_eq!(call.status, Some(ToolCallStatus::Failed));
    assert_eq!(updates[4]["content"][0]["content"]["text"], "boom\n");

    let SessionUpdate::ToolCall { call } = parse_update(&updates[5]) else {
        panic!("expected a tool call");
    };
    assert_eq!(call.title.as_deref(), Some("docs: search"));
    assert_eq!(call.kind, Some(ToolKind::Other));
    assert_eq!(call.raw_input, Some(json!({ "q": "acp" })));
    assert_eq!(updates[6]["content"][0]["content"]["text"], "found 2 pages");

    let SessionUpdate::ToolCall { call } = parse_update(&updates[7]) else {
        panic!("expected a tool call");
    };
    assert_eq!(call.kind, Some(ToolKind::Fetch));
    assert_eq!(call.status, Some(ToolCallStatus::Completed));
    assert_eq!(
        call.title.as_deref(),
        Some("Search the web: agent client protocol")
    );

    let SessionUpdate::ToolCall { call } = parse_update(&updates[8]) else {
        panic!("expected a tool call");
    };
    assert_eq!(call.title.as_deref(), Some("Edit src/lib.rs, old.rs"));
    assert_eq!(call.status, Some(ToolCallStatus::Completed));
    assert_eq!(
        updates[8]["content"][0]["content"]["text"],
        "update src/lib.rs\ndelete old.rs"
    );
}

#[test]
fn growing_text_is_sent_as_deltas() {
    let mut state = MapState::new(1, PathBuf::from("/tmp/fixture"));
    let event = |kind: &str, text: &str| json!({ "type": kind, "item": { "id": "item_0", "type": "agent_message", "text": text } });
    let first = map_codex_event(&mut state, &event("item.updated", "Hello"));
    let second = map_codex_event(&mut state, &event("item.completed", "Hello world"));
    let repeat = map_codex_event(&mut state, &event("item.completed", "Hello world"));
    assert_eq!(first[0]["content"]["text"], "Hello");
    assert_eq!(second[0]["content"]["text"], " world");
    assert!(repeat.is_empty());
}

#[test]
fn ignores_unknown_events_and_items() {
    let mut state = MapState::new(1, PathBuf::from("/tmp/fixture"));
    assert!(map_codex_event(&mut state, &json!({ "type": "turn.started" })).is_empty());
    assert!(map_codex_event(&mut state, &json!({ "type": "something.new" })).is_empty());
    assert!(map_codex_event(&mut state, &json!("not an object")).is_empty());
    assert!(
        map_codex_event(
            &mut state,
            &json!({ "type": "item.completed", "item": { "id": "x", "type": "new_kind" } })
        )
        .is_empty()
    );
    assert!(
        map_codex_event(
            &mut state,
            &json!({ "type": "item.completed", "item": { "type": "agent_message" } })
        )
        .is_empty()
    );
}

#[test]
fn builds_exec_and_resume_arguments() {
    let config = CodexExecConfig {
        codex_program: PathBuf::from("codex"),
        sandbox: CodexSandbox::default(),
        model: Some("gpt-5".to_owned()),
        reasoning_effort: None,
    };
    let to_strings = |args: Vec<OsString>| -> Vec<String> {
        args.into_iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    };
    let first = to_strings(codex_args(&config, Path::new("/work"), None, &[], "-do it"));
    assert_eq!(
        first,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "-s",
            "workspace-write",
            "-c",
            "approval_policy=\"never\"",
            "-m",
            "gpt-5",
            "-C",
            "/work",
            "--",
            "-do it"
        ]
    );

    let read_only = CodexExecConfig {
        sandbox: CodexSandbox::ReadOnly,
        model: None,
        reasoning_effort: None,
        ..config
    };
    let resumed = to_strings(codex_args(
        &read_only,
        Path::new("/work"),
        Some("thread-1"),
        &[],
        "next",
    ));
    assert_eq!(
        resumed,
        [
            "exec",
            "--json",
            "--skip-git-repo-check",
            "-s",
            "read-only",
            "-c",
            "approval_policy=\"never\"",
            "-C",
            "/work",
            "resume",
            "thread-1",
            "--",
            "next"
        ]
    );
    for arg in first.iter().chain(&resumed) {
        assert!(!arg.contains("dangerously") && arg != "--yolo");
    }
}

#[test]
fn unwraps_shell_commands_for_titles() {
    assert_eq!(display_command("/bin/zsh -lc 'ls -1a'"), "ls -1a");
    assert_eq!(display_command("bash -c 'echo hi'"), "echo hi");
    assert_eq!(
        display_command("/bin/zsh -lc 'echo '\\''quoted'\\'''"),
        "echo 'quoted'"
    );
    assert_eq!(display_command("git status"), "git status");
}

#[cfg(unix)]
#[test]
fn explains_runs_that_end_without_a_turn() {
    let state = MapState::new(1, PathBuf::from("/tmp"));
    let error = turn_outcome(&state, Ok(exit_status(1)), "Error: not logged in")
        .expect_err("the run failed");
    assert!(error.contains("Error: not logged in"), "{error}");

    let error = turn_outcome(&state, Ok(exit_status(0)), "").expect_err("no turn completed");
    assert_eq!(error, "Codex exited without finishing the turn");
}

#[test]
fn joins_prompt_blocks() {
    let prompt = json!([
        { "type": "text", "text": "first" },
        { "type": "resource_link", "uri": "file:///a.rs", "name": "a.rs" },
        { "type": "text", "text": "   " },
    ]);
    let text = prompt_text(Some(&prompt)).unwrap_or_else(|_| panic!("prompt parses"));
    assert_eq!(text, "first\n\n[a.rs](file:///a.rs)");
    assert!(prompt_text(Some(&json!([]))).is_err());
    assert!(prompt_text(None).is_err());
    assert!(prompt_text(Some(&json!("not blocks"))).is_err());
}

#[test]
fn agent_future_is_send() {
    fn assert_send<T: Send + 'static>(_: T) {}
    let (_, agent_end) = tokio::io::duplex(64);
    assert_send(run_codex_exec_agent(
        agent_end,
        CodexExecConfig {
            codex_program: PathBuf::from("codex"),
            sandbox: CodexSandbox::default(),
            model: None,
            reasoning_effort: None,
        },
    ));
}

#[cfg(unix)]
fn exit_status(code: i32) -> std::process::ExitStatus {
    use std::os::unix::process::ExitStatusExt as _;
    std::process::ExitStatus::from_raw(code << 8)
}

#[cfg(unix)]
mod end_to_end {
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use tokio::io::{BufReader, DuplexStream, Lines, ReadHalf, WriteHalf};

    use super::*;

    const TIMEOUT: Duration = Duration::from_secs(20);

    /// A fake `codex` that replays the recorded runs, logging each invocation's arguments. A
    /// prompt of `hang` starts a grandchild and waits, recording the grandchild's pid.
    struct FakeCodex {
        dir: tempfile::TempDir,
    }

    impl FakeCodex {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("temp dir");
            let script = format!(
                r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "codex-cli 9.9.9-test"; exit 0; fi
printf '%s\n' "$*" >> '{argv}'
for last; do :; done
case "$last" in
  hang)
    echo '{{"type":"thread.started","thread_id":"hang-thread"}}'
    echo '{{"type":"item.completed","item":{{"id":"item_0","type":"agent_message","text":"working"}}}}'
    sleep 30 &
    echo $! > '{pid}'
    wait
    exit 0 ;;
  fail)
    cat '{failed}'
    echo "fatal: something broke" >&2
    exit 1 ;;
esac
case " $* " in
  *" resume "*) cat '{resume}' ;;
  *) cat '{first}' ;;
esac
"#,
                argv = dir.path().join("argv.log").display(),
                pid = dir.path().join("grandchild.pid").display(),
                failed = testdata("codex_exec_turn_failed.jsonl").display(),
                resume = testdata("codex_exec_resume_turn.jsonl").display(),
                first = testdata("codex_exec_first_turn.jsonl").display(),
            );
            let program = dir.path().join("codex");
            std::fs::write(&program, script).expect("write fake codex");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("make fake codex executable");
            Self { dir }
        }

        fn config(&self) -> CodexExecConfig {
            CodexExecConfig {
                codex_program: self.dir.path().join("codex"),
                sandbox: CodexSandbox::WorkspaceWrite,
                model: None,
                reasoning_effort: None,
            }
        }

        fn invocations(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.path().join("argv.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        async fn grandchild_pid(&self) -> i32 {
            let path = self.dir.path().join("grandchild.pid");
            for _ in 0..100 {
                if let Some(pid) = std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|pid| pid.trim().parse().ok())
                {
                    return pid;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("the fake codex never started its grandchild");
        }
    }

    struct Client {
        writer: WriteHalf<DuplexStream>,
        lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
        next_id: i64,
    }

    impl Client {
        fn start(config: CodexExecConfig) -> (Self, tokio::task::JoinHandle<()>) {
            let (client_end, agent_end) = tokio::io::duplex(64 * 1024);
            let agent = tokio::spawn(run_codex_exec_agent(agent_end, config));
            let (reader, writer) = tokio::io::split(client_end);
            let client = Self {
                writer,
                lines: BufReader::new(reader).lines(),
                next_id: 1,
            };
            (client, agent)
        }

        async fn send(&mut self, message: Value) {
            let mut line = message.to_string();
            line.push('\n');
            self.writer
                .write_all(line.as_bytes())
                .await
                .expect("write to agent");
        }

        async fn recv(&mut self) -> Value {
            let line = tokio::time::timeout(TIMEOUT, self.lines.next_line())
                .await
                .expect("agent answered in time")
                .expect("read from agent")
                .expect("agent still connected");
            serde_json::from_str(&line).expect("agent wrote JSON")
        }

        async fn start_request(&mut self, method: &str, params: Value) -> i64 {
            let id = self.next_id;
            self.next_id += 1;
            self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
                .await;
            id
        }

        /// The `session/update`s that precede the response to `id`, and the response.
        async fn finish_request(&mut self, id: i64) -> (Vec<Value>, Value) {
            let mut updates = Vec::new();
            loop {
                let message = self.recv().await;
                if message["method"] == "session/update" {
                    updates.push(message["params"].clone());
                    continue;
                }
                assert_eq!(message["id"], id, "unexpected message {message}");
                return (updates, message);
            }
        }

        async fn request(&mut self, method: &str, params: Value) -> (Vec<Value>, Value) {
            let id = self.start_request(method, params).await;
            self.finish_request(id).await
        }

        async fn new_session(&mut self, cwd: &Path) -> String {
            let (_, response) = self
                .request(
                    "session/new",
                    json!({ "cwd": cwd.to_str(), "mcpServers": [] }),
                )
                .await;
            response["result"]["sessionId"]
                .as_str()
                .expect("session id")
                .to_owned()
        }
    }

    fn prompt(session_id: &str, text: &str) -> Value {
        json!({ "sessionId": session_id, "prompt": [{ "type": "text", "text": text }] })
    }

    fn update_kinds(updates: &[Value]) -> Vec<String> {
        updates
            .iter()
            .map(|params| {
                assert!(params["sessionId"].is_string());
                params["update"]["sessionUpdate"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }

    #[tokio::test]
    async fn runs_turns_and_resumes_the_thread() {
        let codex = FakeCodex::new();
        let workdir = tempfile::tempdir().expect("workdir");
        let (mut client, agent) = Client::start(codex.config());

        let (_, initialized) = client
            .request(
                "initialize",
                json!({ "protocolVersion": 1, "clientCapabilities": {}, "clientInfo": {} }),
            )
            .await;
        let result = &initialized["result"];
        assert_eq!(result["protocolVersion"], 1);
        assert_eq!(result["agentInfo"]["name"], "codex-exec");
        assert_eq!(result["agentInfo"]["version"], "9.9.9-test");
        assert_eq!(result["agentCapabilities"]["loadSession"], false);
        assert_eq!(result["authMethods"], json!([]));

        let session_id = client.new_session(workdir.path()).await;

        let (updates, response) = client
            .request("session/prompt", prompt(&session_id, "list files"))
            .await;
        assert_eq!(
            update_kinds(&updates),
            [
                "agent_message_chunk",
                "tool_call",
                "tool_call_update",
                "agent_message_chunk"
            ]
        );
        assert_eq!(updates[0]["sessionId"], session_id.as_str());
        assert_eq!(response["result"]["stopReason"], "end_turn");

        let (updates, response) = client
            .request("session/prompt", prompt(&session_id, "make c.txt"))
            .await;
        assert_eq!(updates.len(), 6);
        // Tool call ids stay unique across turns although Codex reuses its item ids.
        assert_eq!(updates[1]["update"]["toolCallId"], "codex-2-item_1");
        assert_eq!(response["result"]["stopReason"], "end_turn");

        let invocations = codex.invocations();
        let cwd = workdir.path().display();
        assert_eq!(
            invocations,
            [
                format!(
                    "exec --json --skip-git-repo-check -s workspace-write -c approval_policy=\"never\" \
                     -C {cwd} -- list files"
                ),
                format!(
                    "exec --json --skip-git-repo-check -s workspace-write -c approval_policy=\"never\" \
                     -C {cwd} resume \
                     01a255c2-2fc1-7550-94db-c8f262060829 -- make c.txt"
                ),
            ]
        );

        drop(client);
        tokio::time::timeout(TIMEOUT, agent)
            .await
            .expect("agent stops at EOF")
            .expect("agent did not panic");
    }

    #[tokio::test]
    async fn reports_failed_turns_as_errors() {
        let codex = FakeCodex::new();
        let workdir = tempfile::tempdir().expect("workdir");
        let (mut client, _agent) = Client::start(codex.config());
        let session_id = client.new_session(workdir.path()).await;

        let (updates, response) = client
            .request("session/prompt", prompt(&session_id, "fail"))
            .await;
        assert_eq!(updates.len(), 2);
        let message = response["error"]["message"]
            .as_str()
            .expect("error message");
        assert!(
            message.contains("not supported when using Codex with a ChatGPT account"),
            "{message}"
        );

        // The failed run still started a thread, which the next prompt resumes.
        client
            .request("session/prompt", prompt(&session_id, "again"))
            .await;
        assert!(codex.invocations()[1].contains("resume 01a255c2-be57-7801-8e46-ab9762948da5"));
    }

    #[tokio::test]
    async fn cancel_kills_codex_and_answers_cancelled() {
        let codex = FakeCodex::new();
        let workdir = tempfile::tempdir().expect("workdir");
        let (mut client, _agent) = Client::start(codex.config());
        let session_id = client.new_session(workdir.path()).await;

        let prompt_id = client
            .start_request("session/prompt", prompt(&session_id, "hang"))
            .await;
        let update = client.recv().await;
        assert_eq!(update["params"]["update"]["content"]["text"], "working");
        let grandchild = codex.grandchild_pid().await;

        // A second prompt is refused while the first runs.
        let (_, busy) = client
            .request("session/prompt", prompt(&session_id, "other"))
            .await;
        assert!(busy["error"]["message"].is_string());

        client
            .send(json!({
                "jsonrpc": "2.0",
                "method": "session/cancel",
                "params": { "sessionId": session_id },
            }))
            .await;
        let (_, response) = client.finish_request(prompt_id).await;
        assert_eq!(response["result"]["stopReason"], "cancelled");
        assert_process_exits(grandchild).await;

        // The cancelled run's thread is resumed by the next prompt.
        client
            .request("session/prompt", prompt(&session_id, "next"))
            .await;
        assert!(codex.invocations()[1].contains("resume hang-thread"));
    }

    #[tokio::test]
    async fn closing_the_stream_stops_a_running_turn() {
        let codex = FakeCodex::new();
        let workdir = tempfile::tempdir().expect("workdir");
        let (mut client, agent) = Client::start(codex.config());
        let session_id = client.new_session(workdir.path()).await;
        client
            .start_request("session/prompt", prompt(&session_id, "hang"))
            .await;
        client.recv().await;
        let grandchild = codex.grandchild_pid().await;

        drop(client);
        tokio::time::timeout(TIMEOUT, agent)
            .await
            .expect("agent stops at EOF")
            .expect("agent did not panic");
        assert_process_exits(grandchild).await;
    }

    #[tokio::test]
    async fn answers_protocol_errors() {
        let codex = FakeCodex::new();
        let (mut client, _agent) = Client::start(codex.config());

        let (_, response) = client.request("session/load", json!({})).await;
        assert_eq!(response["error"]["code"], -32601);

        let (_, response) = client
            .request("session/prompt", prompt("no-such-session", "hi"))
            .await;
        assert_eq!(response["error"]["code"], -32002);

        let (_, response) = client
            .request(
                "session/new",
                json!({ "cwd": "relative", "mcpServers": [] }),
            )
            .await;
        assert_eq!(response["error"]["code"], -32602);

        // Malformed lines and unknown notifications are skipped.
        client
            .writer
            .write_all(b"not json\n")
            .await
            .expect("write to agent");
        client
            .send(json!({ "jsonrpc": "2.0", "method": "something/else", "params": {} }))
            .await;
        let (_, response) = client.request("initialize", json!({})).await;
        assert_eq!(response["result"]["protocolVersion"], 1);
        assert!(codex.invocations().is_empty());
    }

    async fn assert_process_exits(pid: i32) {
        use nix::sys::signal::kill;
        use nix::unistd::Pid;
        for _ in 0..100 {
            if kill(Pid::from_raw(pid), None).is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("process {pid} is still running");
    }
}

#[test]
fn passes_the_reasoning_effort_as_a_config_override() {
    let config = CodexExecConfig {
        codex_program: PathBuf::from("codex"),
        sandbox: CodexSandbox::default(),
        model: Some("gpt-6-luna".to_owned()),
        reasoning_effort: Some("high".to_owned()),
    };
    let args: Vec<String> = codex_args(&config, Path::new("/work"), None, &[], "hi")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let model = args.iter().position(|arg| arg == "-m").unwrap();
    assert_eq!(args[model + 1], "gpt-6-luna");
    assert_eq!(
        args[model + 2..model + 4],
        ["-c", "model_reasoning_effort=\"high\""]
    );
}

#[test]
fn passes_stdio_mcp_servers_as_config_overrides() {
    let config = CodexExecConfig {
        codex_program: PathBuf::from("codex"),
        sandbox: CodexSandbox::default(),
        model: None,
        reasoning_effort: None,
    };
    let command = r#"/Applications/Lazy "Terminal".app/lt's"#;
    let servers = stdio_mcp_servers(Some(&json!([
        { "name": "other", "command": command, "args": ["panels-mcp"], "env": [] },
    ])));

    let args: Vec<String> = codex_args(&config, Path::new("/work"), None, &servers, "hi")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();

    let cwd_flag = args.iter().position(|arg| arg == "-C").unwrap();
    assert_eq!(args[cwd_flag - 4], "-c");
    assert_eq!(args[cwd_flag - 2], "-c");
    let parsed = |arg: &str, key: &str| -> toml_edit::Value {
        arg.strip_prefix(key).unwrap().parse().unwrap()
    };
    let rendered_command = parsed(&args[cwd_flag - 3], "mcp_servers.other.command=");
    assert_eq!(rendered_command.as_str(), Some(command));
    let rendered_args = parsed(&args[cwd_flag - 1], "mcp_servers.other.args=");
    let rendered_args: Vec<_> = rendered_args
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|arg| arg.as_str())
        .collect();
    assert_eq!(rendered_args, ["panels-mcp"]);
    assert!(!args.iter().any(|arg| arg.contains("approval_mode")));
}

#[test]
fn approves_the_browser_tools_but_not_editing_notes() {
    let config = CodexExecConfig {
        codex_program: PathBuf::from("codex"),
        sandbox: CodexSandbox::default(),
        model: None,
        reasoning_effort: None,
    };
    let servers = stdio_mcp_servers(Some(&json!([
        { "name": panels_mcp::SERVER_NAME, "command": "lt", "args": ["panels-mcp"], "env": [] },
    ])));
    let approvals: Vec<_> = codex_args(&config, Path::new("/work"), None, &servers, "hi")
        .into_iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .filter(|arg| arg.contains("approval_mode"))
        .collect();
    assert_eq!(
        approvals,
        ["browser_open", "browser_click", "browser_type"].map(|tool| format!(
            "mcp_servers.lazy-terminal-panels.tools.{tool}.approval_mode=\"approve\""
        ))
    );
}

#[test]
fn ignores_mcp_servers_codex_cannot_run() {
    let servers = stdio_mcp_servers(Some(&json!([
        { "type": "http", "name": "remote", "url": "https://example.com", "headers": [] },
        { "name": "bad.name", "command": "x", "args": [] },
        { "name": "", "command": "x", "args": [] },
        { "name": "no-command", "args": [] },
        { "name": "bad-args", "command": "x", "args": [1] },
        "not an object",
        { "name": "ok_1", "command": "x", "args": [] },
    ])));
    assert_eq!(
        servers,
        [StdioMcpServer {
            name: "ok_1".to_owned(),
            command: "x".to_owned(),
            args: Vec::new(),
        }]
    );
    assert!(stdio_mcp_servers(None).is_empty());
}
