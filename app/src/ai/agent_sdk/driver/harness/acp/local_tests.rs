use std::sync::atomic::{AtomicBool, Ordering};

use futures::StreamExt as _;
use futures::executor::block_on;
use futures::io::AsyncWriteExt as _;
use serde_json::{Value, json};
use warp_multi_agent_api::client_action::Action;
use warp_multi_agent_api::message::Message as MessageKind;
use warp_multi_agent_api::response_event::StreamInit;

use super::super::connection::AgentRequestHandler;
use super::*;
use crate::server::server_api::ai::MockAIClient;

const SESSION: &str = "local_sess_1";

#[test]
fn resolve_program_takes_the_first_candidate_found() {
    let candidates = vec!["first".to_owned(), "second".to_owned(), "third".to_owned()];
    let resolved = resolve_program(&candidates, |name| {
        matches!(name, "second" | "third").then(|| PathBuf::from(format!("/bin/{name}")))
    });
    assert_eq!(resolved, Some(PathBuf::from("/bin/second")));
    assert_eq!(resolve_program(&candidates, |_| None), None);
}

#[test]
fn claude_launch_prefers_the_agent_adapter_over_its_old_name() {
    let launch = LocalAgentLaunch::claude(PathBuf::from("/work"), None);
    assert_eq!(launch.harness, Harness::Claude);
    assert_eq!(launch.cwd, PathBuf::from("/work"));
    let LocalAgentProgram::Process {
        candidates,
        args,
        install_hint,
    } = launch.program
    else {
        panic!("Claude runs as a process");
    };
    assert_eq!(candidates, ["claude-agent-acp", "claude-code-acp"]);
    assert!(args.is_empty());
    assert!(install_hint.contains("@agentclientprotocol/claude-agent-acp"));
}

/// What the session asked of the pane.
#[derive(Debug, Clone, PartialEq)]
enum HostEvent {
    Texts(Vec<String>),
    Finished(String),
}

#[derive(Default)]
struct RecordingHost {
    events: Mutex<Vec<HostEvent>>,
}

impl RecordingHost {
    fn events(&self) -> Vec<HostEvent> {
        self.events.lock().clone()
    }
}

fn opening_turn() -> ExternalHarnessTurn {
    let request_id = "req-1".to_owned();
    ExternalHarnessTurn {
        stream_id: ResponseStreamId::for_shared_session(&StreamInit {
            conversation_id: "conversation".to_owned(),
            request_id: request_id.clone(),
            run_id: String::new(),
        }),
        request_id,
    }
}

fn texts(actions: &[ClientAction]) -> Vec<String> {
    let mut texts = Vec::new();
    for action in actions {
        let messages = match &action.action {
            Some(Action::AddMessagesToTask(add)) => add.messages.iter().collect::<Vec<_>>(),
            Some(Action::AppendToMessageContent(append)) => append.message.iter().collect(),
            _ => Vec::new(),
        };
        for message in messages {
            match &message.message {
                Some(MessageKind::UserQuery(query)) => texts.push(query.query.clone()),
                Some(MessageKind::AgentOutput(output)) => texts.push(output.text.clone()),
                _ => {}
            }
        }
    }
    texts
}

#[async_trait]
impl TurnHost for RecordingHost {
    async fn begin_turn(&self, _initiator: Option<ParticipantId>) -> Result<ExternalHarnessTurn> {
        Err(anyhow!("this test opens no follow-up turns"))
    }

    async fn on_prompt_submitted(&self) {}

    async fn apply_actions(
        &self,
        _stream_id: &ResponseStreamId,
        actions: Vec<ClientAction>,
    ) -> Result<()> {
        let texts = texts(&actions);
        if !texts.is_empty() {
            self.events.lock().push(HostEvent::Texts(texts));
        }
        Ok(())
    }

    async fn finish_turn(
        &self,
        _stream_id: ResponseStreamId,
        finished: StreamFinished,
    ) -> Result<()> {
        let reason = match finished.reason {
            Some(stream_finished::Reason::Done(_)) => "done".to_owned(),
            Some(stream_finished::Reason::InternalError(error)) => {
                format!("internal_error: {}", error.message)
            }
            other => format!("{other:?}"),
        };
        self.events.lock().push(HostEvent::Finished(reason));
        Ok(())
    }

    async fn cancel_turn(&self, _stream_id: ResponseStreamId, _by: TurnCancellation) {}

    async fn mark_conversation_cancelled(&self) {}

    async fn capture_snapshot(&self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    async fn interrupt_terminal(&self) {}

    async fn show_queued_prompt(&self, _prompt: &ExternalHarnessPrompt) -> Option<QueuedQueryId> {
        None
    }

    async fn hide_queued_prompt(&self, _query_id: QueuedQueryId) {}

    async fn turn_driver_stopped(&self) {}
}

fn rejecting_handler() -> AgentRequestHandler {
    Arc::new(|method, _| futures::future::ready(Err(RpcError::method_not_found(method))).boxed())
}

/// A session wired to `host`, with the controller's follow-up and cancel senders and a flag set
/// once the session releases them.
struct Harnessed {
    session: LocalSession,
    follow_ups: async_channel::Sender<ExternalHarnessPrompt>,
    cancels: async_channel::Sender<ExternalHarnessCancel>,
    released: Arc<AtomicBool>,
}

fn session(program: LocalAgentProgram, host: Arc<RecordingHost>) -> Harnessed {
    let (follow_up_tx, follow_ups) = async_channel::unbounded();
    let (cancel_tx, cancels) = async_channel::unbounded();
    let released = Arc::new(AtomicBool::new(false));
    let release_flag = released.clone();
    let turn = opening_turn();
    let mapper = AcpTurnMapper::new(
        "task-1".to_owned(),
        turn.request_id.clone(),
        KnownMcpServers::default(),
    );
    let session = LocalSession {
        launch: LocalAgentLaunch {
            harness: Harness::Claude,
            program,
            cwd: std::env::temp_dir(),
            model_config: None,
        },
        opening_prompt: "hello agent".to_owned(),
        host,
        handler: rejecting_handler(),
        attachments: Arc::new(AttachmentResolver::new(
            Arc::new(MockAIClient::new()),
            Arc::new(http_client::Client::new()),
            None,
            std::env::temp_dir().join("acp-local-session-test"),
        )),
        turn,
        mapper,
        follow_ups,
        cancels,
        release_sinks: async move { release_flag.store(true, Ordering::SeqCst) }.boxed(),
        background: Arc::new(Background::new(1, |_| "acp-local-test".to_string())),
    };
    Harnessed {
        session,
        follow_ups: follow_up_tx,
        cancels: cancel_tx,
        released,
    }
}

/// How the scripted agent answers `initialize`.
#[derive(Clone, Copy)]
enum Script {
    /// Opens a session and answers each prompt with one message chunk.
    Answer,
    /// Claims a protocol version this client does not speak.
    WrongProtocol,
}

/// A minimal ACP agent served over the in-memory stream.
fn scripted_agent(script: Script, prompts_seen: Arc<Mutex<Vec<Value>>>) -> InProcessAgent {
    recording_agent(script, prompts_seen, Arc::default())
}

/// [`scripted_agent`] that also records each `session/new`'s params.
fn recording_agent(
    script: Script,
    prompts_seen: Arc<Mutex<Vec<Value>>>,
    new_sessions_seen: Arc<Mutex<Vec<Value>>>,
) -> InProcessAgent {
    Box::new(move |stream: DuplexStream| {
        async move {
            let (reader, writer) = tokio::io::split(stream);
            let mut lines = BufReader::new(Compat::new(reader)).lines();
            let mut writer = Compat::new(writer);
            while let Some(Ok(line)) = lines.next().await {
                let message: Value = serde_json::from_str(&line).expect("one JSON object per line");
                let id = message["id"].clone();
                let replies = match message["method"].as_str() {
                    Some("initialize") => {
                        let version = match script {
                            Script::Answer => 1,
                            Script::WrongProtocol => 2,
                        };
                        vec![json!({
                            "jsonrpc": "2.0", "id": id,
                            "result": {
                                "protocolVersion": version,
                                "agentCapabilities": {},
                                "agentInfo": { "name": "scripted", "version": "0.0.1" },
                            },
                        })]
                    }
                    Some("session/new") => {
                        new_sessions_seen.lock().push(message["params"].clone());
                        vec![json!({
                            "jsonrpc": "2.0", "id": id, "result": { "sessionId": SESSION },
                        })]
                    }
                    Some("session/prompt") => {
                        prompts_seen.lock().push(message["params"].clone());
                        vec![
                            json!({
                                "jsonrpc": "2.0",
                                "method": "session/update",
                                "params": {
                                    "sessionId": SESSION,
                                    "update": {
                                        "sessionUpdate": "agent_message_chunk",
                                        "content": { "type": "text", "text": "hi from the agent" },
                                    },
                                },
                            }),
                            json!({
                                "jsonrpc": "2.0", "id": id, "result": { "stopReason": "end_turn" },
                            }),
                        ]
                    }
                    _ => Vec::new(),
                };
                for reply in replies {
                    let mut encoded = reply.to_string();
                    encoded.push('\n');
                    if writer.write_all(encoded.as_bytes()).await.is_err() {
                        return;
                    }
                }
                if writer.flush().await.is_err() {
                    return;
                }
            }
        }
        .boxed()
    })
}

/// Waits until `host` has recorded `count` finished turns.
async fn wait_for_finished(host: &RecordingHost, count: usize) {
    loop {
        let finished = host
            .events()
            .iter()
            .filter(|event| matches!(event, HostEvent::Finished(_)))
            .count();
        if finished >= count {
            return;
        }
        Timer::after(Duration::from_millis(10)).await;
    }
}

#[test]
fn an_in_process_agent_answers_the_opening_prompt_in_the_conversation() {
    let host = Arc::new(RecordingHost::default());
    let prompts = Arc::new(Mutex::new(Vec::new()));
    let Harnessed {
        session,
        follow_ups,
        cancels,
        released,
    } = session(
        LocalAgentProgram::InProcess(scripted_agent(Script::Answer, prompts.clone())),
        host.clone(),
    );
    let script = async {
        wait_for_finished(&host, 1).await;
        // The pane releases its sinks, which ends the session between turns.
        drop((follow_ups, cancels));
    };
    let (result, ()) = block_on(futures::future::join(session.run(None), script));

    result.expect("the session runs to completion");
    assert_eq!(
        host.events(),
        vec![
            HostEvent::Texts(vec!["hi from the agent".to_owned()]),
            HostEvent::Finished("done".to_owned()),
        ]
    );
    let prompts = prompts.lock();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0]["sessionId"], SESSION);
    assert_eq!(prompts[0]["prompt"][0]["text"], "hello agent");
    assert!(released.load(Ordering::SeqCst), "the sinks are released");
}

#[test]
fn a_failed_handshake_is_shown_as_the_opening_turns_error() {
    let host = Arc::new(RecordingHost::default());
    let Harnessed {
        session,
        follow_ups,
        cancels,
        released,
    } = session(
        LocalAgentProgram::InProcess(scripted_agent(
            Script::WrongProtocol,
            Arc::new(Mutex::new(Vec::new())),
        )),
        host.clone(),
    );

    let error = block_on(session.run(None)).expect_err("the handshake fails");

    assert!(
        format!("{error:#}").contains("ACP protocol v2"),
        "{error:#}"
    );
    let events = host.events();
    assert_eq!(events.len(), 1, "{events:?}");
    let HostEvent::Finished(reason) = &events[0] else {
        panic!("the opening turn is finished: {events:?}");
    };
    assert!(reason.starts_with("internal_error: "), "{reason}");
    assert!(reason.contains("ACP protocol v2"), "{reason}");
    assert!(released.load(Ordering::SeqCst), "the sinks are released");
    assert!(follow_ups.is_closed() && cancels.is_closed());
}

#[test]
fn a_missing_adapter_is_reported_with_how_to_install_it() {
    let host = Arc::new(RecordingHost::default());
    let Harnessed {
        session, released, ..
    } = session(
        LocalAgentProgram::Process {
            candidates: vec!["warp-test-no-such-acp-agent".to_owned()],
            args: Vec::new(),
            install_hint: "install it somehow".to_owned(),
        },
        host.clone(),
    );

    let error = block_on(session.run(Some(""))).expect_err("nothing to run");

    assert_eq!(
        format!("{error:#}"),
        "warp-test-no-such-acp-agent not found on PATH; install it somehow"
    );
    assert_eq!(
        host.events(),
        vec![HostEvent::Finished(
            "internal_error: warp-test-no-such-acp-agent not found on PATH; install it somehow"
                .to_owned()
        )]
    );
    assert!(released.load(Ordering::SeqCst), "the sinks are released");
}

#[test]
fn an_unavailable_agent_fails_the_opening_turn_with_its_message() {
    let host = Arc::new(RecordingHost::default());
    let Harnessed {
        session, released, ..
    } = session(
        LocalAgentProgram::Unavailable("Codex CLI not found.".to_owned()),
        host.clone(),
    );

    let error = block_on(session.run(None)).expect_err("nothing to run");

    assert_eq!(format!("{error:#}"), "Codex CLI not found.");
    assert_eq!(
        host.events(),
        vec![HostEvent::Finished(
            "internal_error: Codex CLI not found.".to_owned()
        )]
    );
    assert!(released.load(Ordering::SeqCst), "the sinks are released");
}

#[test]
fn the_handshake_offers_its_mcp_servers_to_the_new_session() {
    let new_sessions = Arc::new(Mutex::new(Vec::new()));
    let background = Arc::new(Background::new(1, |_| "acp-local-test".to_string()));
    let agent = connect_in_process(
        recording_agent(Script::Answer, Arc::default(), new_sessions.clone()),
        &background,
    );
    let (connection, _notifications) =
        AcpConnection::new(agent.reader, agent.writer, rejecting_handler(), &background);
    let attachments = AttachmentResolver::new(
        Arc::new(MockAIClient::new()),
        Arc::new(http_client::Client::new()),
        None,
        std::env::temp_dir().join("acp-local-session-test"),
    );

    block_on(handshake(
        &connection,
        &std::env::temp_dir(),
        &attachments,
        None,
        vec![McpServer::Stdio {
            name: "panels".to_owned(),
            command: "/bin/panels".to_owned(),
            args: vec!["panels-mcp".to_owned()],
            env: Vec::new(),
        }],
    ))
    .expect("the session opens");

    assert_eq!(
        new_sessions.lock()[0]["mcpServers"],
        json!([{
            "name": "panels",
            "command": "/bin/panels",
            "args": ["panels-mcp"],
            "env": [],
        }])
    );
}
