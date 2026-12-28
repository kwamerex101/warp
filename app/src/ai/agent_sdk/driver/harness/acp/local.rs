//! Runs a conversation in a pane's agent view on a local ACP agent, with no Warp server and no
//! agent driver.
//!
//! The pane's AI controller binds a native conversation and opens its first turn; the agent is
//! started as a child process on the user's `PATH` (or in-process, over an in-memory stream) and
//! spoken to with the same [`AcpConnection`], [`AcpTurnMapper`] and [`TurnDriver`] the driver's
//! ACP runner uses. What the driver adds on top (the bridge through the terminal, the server
//! conversation, the inbox, attachment downloads, transcript and snapshot uploads) is left out.
//!
//! The session lives on a background task. It ends when the controller releases the prompt sink
//! (the conversation was unbound, or the controller dropped), or when the agent leaves; the
//! agent is then stopped.
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ai_types::AIConversationId;
use anyhow::{Context as _, Result, anyhow};
use async_compat::Compat;
use async_trait::async_trait;
use cloud_object_models::HarnessModelConfig;
use futures::future::BoxFuture;
use futures::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, BufReader};
use futures::stream::FuturesUnordered;
use futures::{FutureExt as _, pin_mut, select};
use parking_lot::Mutex;
use session_sharing_protocol::common::ParticipantId;
use tokio::io::DuplexStream;
use uuid::Uuid;
use warp_cli::agent::Harness;
use warp_core::channel::ChannelState;
use warp_multi_agent_api::response_event::{StreamFinished, stream_finished};
use warp_multi_agent_api::{ClientAction, ResponseEvent, response_event};
use warp_util::path::{EscapeChar, resolve_executable, resolve_executable_in_path};
use warpui::r#async::Timer;
use warpui::r#async::executor::{Background, BackgroundTask};
use warpui::{ModelContext, ModelSpawner, SingletonEntity};

use super::attachments::AttachmentResolver;
use super::connection::{AcpConnection, AgentRequestHandler, RpcError};
use super::mapping::AcpTurnMapper;
use super::mcp_projection::KnownMcpServers;
use super::model_config::configure_saved_model_and_thinking_through_acp;
use super::policy::{PolicyDecision, PolicyRequest};
use super::protocol::{
    self, ClientCapabilities, ClientInfo, FsCapabilities, InitializeParams, InitializeResponse,
    McpServer, PROTOCOL_VERSION,
};
use super::resume::{PhaseClock, SessionPlan, open_session};
use super::turn_driver::{
    STEER_CANCEL_DEADLINE, STEER_SETTLE_DEADLINE, TurnCancellation, TurnDriver, TurnHost,
    TurnState, TurnTelemetry, cancel_deadline,
};
use super::{HANDSHAKE_TIMEOUT, HarnessSetupStage, PolicyEvaluator, agent_request_handler};
use crate::ai::agent::CancellationReason;
use crate::ai::agent_sdk::setup_observability::AcpActionEvent;
use crate::ai::attachment_utils::attachments_download_dir;
use crate::ai::blocklist::{
    BlocklistAIController, BlocklistAIHistoryModel, ExternalHarnessCancel, ExternalHarnessPrompt,
    ExternalHarnessTurn, QueuedQueryId, ResponseStreamId,
};
use crate::server::server_api::ServerApiProvider;
use crate::terminal::local_shell::LocalShellState;
#[cfg(target_os = "macos")]
use crate::workspace::header_toolbar_item::HeaderToolbarItemKind;

/// Names Claude's ACP adapter is installed under, preferred first. `claude-code-acp` is the
/// package's name before it moved to the `agentclientprotocol` scope.
const CLAUDE_ACP_PROGRAMS: [&str; 2] = ["claude-agent-acp", "claude-code-acp"];

const CLAUDE_ACP_INSTALL_HINT: &str =
    "install it with `npm i -g @agentclientprotocol/claude-agent-acp`";

/// How long a stopped agent process gets to exit on its own once its stdin is closed, before it
/// is killed.
const PROCESS_EXIT_GRACE: Duration = Duration::from_secs(2);

/// Capacity of each direction of the in-memory stream to an in-process agent.
const IN_PROCESS_BUFFER_BYTES: usize = 1 << 16;

/// An ACP agent that runs inside Warp. It is handed the agent's end of an in-memory stream and
/// serves ACP on it until the client closes its end.
pub(crate) type InProcessAgent = Box<dyn FnOnce(DuplexStream) -> BoxFuture<'static, ()> + Send>;

/// What runs the agent.
pub(crate) enum LocalAgentProgram {
    /// An ACP adapter on the user's `PATH`: the first of `candidates` found is run with `args`.
    Process {
        candidates: Vec<String>,
        args: Vec<String>,
        /// Appended to the error when none of `candidates` is found.
        install_hint: String,
    },
    InProcess(InProcessAgent),
    /// No agent can be run; starting the session fails with this message.
    Unavailable(String),
}

/// The agent a local session runs, and the directory it works in.
pub(crate) struct LocalAgentLaunch {
    /// Which agent is on the other end, for the conventions only its adapter follows.
    pub harness: Harness,
    pub program: LocalAgentProgram,
    pub cwd: PathBuf,
    /// The user's saved model and effort, set through the adapter's session settings. A value
    /// the adapter does not offer is skipped, so the session runs on its default.
    pub model_config: Option<HarnessModelConfig>,
}

impl LocalAgentLaunch {
    /// Claude Code through its ACP adapter, `claude-agent-acp`, which uses the user's own
    /// Claude login.
    pub(crate) fn claude(cwd: PathBuf, model_config: Option<HarnessModelConfig>) -> Self {
        Self {
            harness: Harness::Claude,
            program: claude_adapter_program(),
            cwd,
            model_config,
        }
    }

    /// An agent that cannot be run, such as a CLI that is not installed. The session's opening
    /// turn fails with `message`.
    pub(crate) fn unavailable(harness: Harness, cwd: PathBuf, message: String) -> Self {
        Self {
            harness,
            program: LocalAgentProgram::Unavailable(message),
            cwd,
            model_config: None,
        }
    }

    /// An agent served in-process by `agent`, such as the `codex exec` shim.
    pub(crate) fn in_process(harness: Harness, cwd: PathBuf, agent: InProcessAgent) -> Self {
        Self {
            harness,
            program: LocalAgentProgram::InProcess(agent),
            cwd,
            model_config: None,
        }
    }
}

/// Claude's ACP adapter on the user's `PATH`.
pub(super) fn claude_adapter_program() -> LocalAgentProgram {
    LocalAgentProgram::Process {
        candidates: CLAUDE_ACP_PROGRAMS.map(str::to_owned).to_vec(),
        args: Vec::new(),
        install_hint: CLAUDE_ACP_INSTALL_HINT.to_owned(),
    }
}

/// A conversation in a pane's agent view, driven by a local ACP agent.
pub(crate) struct LocalAcpSession;

impl LocalAcpSession {
    /// Opens a turn for `opening_prompt` on the controller's native prompt conversation (binding
    /// one if there is none), routes the conversation's follow-ups and cancellations to the
    /// agent, and starts the agent on a background task. Returns the conversation.
    ///
    /// Only opening the turn can fail here. A failure to start the agent or to open its session
    /// is shown in the conversation as the turn's error, and the controller's prompt and cancel
    /// sinks are released again. Starting a session while another one owns the controller's
    /// sinks replaces them, which ends the earlier session once it is between turns.
    pub(crate) fn start(
        launch: LocalAgentLaunch,
        opening_prompt: String,
        controller: &mut BlocklistAIController,
        ctx: &mut ModelContext<BlocklistAIController>,
    ) -> Result<AIConversationId> {
        let conversation_id = controller
            .native_prompt_conversation_id()
            .unwrap_or_else(|| controller.bind_native_prompt_conversation(None, ctx));
        // A conversation that already holds turns (from an earlier session on this pane)
        // continues its root task; a new one has its task created by the first turn.
        let continued_task_id = BlocklistAIHistoryModel::as_ref(ctx)
            .conversation(&conversation_id)
            .filter(|conversation| !conversation.is_empty())
            .map(|conversation| conversation.get_root_task_id().to_string());
        let turn = controller
            .begin_external_harness_turn(conversation_id, None, ctx)
            .map_err(|error| anyhow!("could not open a conversation turn: {error}"))?;
        let (mapper, opening_actions) = match continued_task_id {
            Some(task_id) => {
                let mapper = AcpTurnMapper::new(
                    task_id,
                    turn.request_id.clone(),
                    KnownMcpServers::default(),
                );
                let actions = vec![mapper.user_query_action(&opening_prompt, None)];
                (mapper, actions)
            }
            None => {
                let mapper = AcpTurnMapper::new(
                    Uuid::new_v4().to_string(),
                    turn.request_id.clone(),
                    KnownMcpServers::default(),
                );
                let actions = mapper.initial_actions(&opening_prompt, None);
                (mapper, actions)
            }
        };
        controller.apply_external_harness_event(
            &turn.stream_id,
            actions_event(opening_actions),
            ctx,
        );

        let (follow_up_tx, follow_ups) = async_channel::unbounded::<ExternalHarnessPrompt>();
        let (cancel_tx, cancels) = async_channel::unbounded::<ExternalHarnessCancel>();
        controller.set_external_harness_prompt_sink(follow_up_tx, ctx);
        controller.set_external_harness_cancel_sink(cancel_tx);

        let spawner = ctx.spawner();
        let release_spawner = spawner.clone();
        let background = ctx.background_executor();
        let policy = Arc::new(ControllerPolicy {
            controller: spawner.clone(),
            escape_char: controller.active_shell_family(ctx).escape_char(),
        });
        // Uploaded files are only downloaded for a task, and a local session has none, so the
        // resolver only shapes text for the agent.
        let server_api = ServerApiProvider::as_ref(ctx).get();
        let attachments = Arc::new(AttachmentResolver::new(
            server_api.clone(),
            server_api.owned_http_client(),
            None,
            attachments_download_dir(&launch.cwd),
        ));
        // A GUI app launched from the Dock has a minimal `PATH`; the interactive shell's is the
        // one the user installed the adapter (and the `node` it runs on) under.
        let interactive_path = LocalShellState::interactive_path_env_var(ctx);

        let session = LocalSession {
            launch,
            opening_prompt,
            host: Arc::new(GuiTurnHost {
                controller: spawner,
                conversation_id,
            }),
            handler: agent_request_handler(policy),
            attachments,
            turn,
            mapper,
            follow_ups,
            cancels,
            release_sinks: async move {
                let released = release_spawner
                    .spawn(|controller, _| controller.release_closed_external_harness_sinks())
                    .await;
                if released.is_err() {
                    log::debug!("The pane closed before the local agent's sinks were released");
                }
            }
            .boxed(),
            background: background.clone(),
        };
        background
            .spawn(async move {
                let path_env = interactive_path.await;
                if let Err(error) = session.run(path_env.as_deref()).await {
                    log::warn!("Local ACP session ended: {error:#}");
                }
            })
            .detach();
        Ok(conversation_id)
    }
}

/// Everything a local session needs once its first turn is open.
struct LocalSession {
    launch: LocalAgentLaunch,
    opening_prompt: String,
    host: Arc<dyn TurnHost>,
    handler: AgentRequestHandler,
    attachments: Arc<AttachmentResolver>,
    turn: ExternalHarnessTurn,
    mapper: AcpTurnMapper,
    follow_ups: async_channel::Receiver<ExternalHarnessPrompt>,
    cancels: async_channel::Receiver<ExternalHarnessCancel>,
    /// Run once the session is over and its prompt and cancel receivers are gone, so the
    /// controller stops routing to it (and keeps routing to any session that replaced it).
    release_sinks: BoxFuture<'static, ()>,
    background: Arc<Background>,
}

impl LocalSession {
    /// Starts the agent, opens its session and runs turns until the session ends. `path_env` is
    /// the `PATH` to find and run a process agent with, ahead of this process's own. A failure
    /// before the first prompt finishes the opening turn with the error.
    async fn run(self, path_env: Option<&str>) -> Result<()> {
        let Self {
            launch,
            opening_prompt,
            host,
            handler,
            attachments,
            turn,
            mut mapper,
            follow_ups,
            cancels,
            release_sinks,
            background,
        } = self;
        let LocalAgentLaunch {
            harness,
            program,
            cwd,
            model_config,
        } = launch;

        let agent = match connect(program, &cwd, path_env, &background).await {
            Ok(agent) => agent,
            Err(error) => {
                fail_opening_turn(host.as_ref(), turn, &error).await;
                drop((follow_ups, cancels));
                release_sinks.await;
                return Err(error);
            }
        };
        let (connection, notifications) =
            AcpConnection::new(agent.reader, agent.writer, handler, &background);
        let connection = Arc::new(connection);

        let handshake = {
            let handshake = handshake(
                &connection,
                &cwd,
                &attachments,
                model_config.as_ref(),
                panels_mcp_servers(),
            )
            .fuse();
            pin_mut!(handshake);
            let timeout = Timer::after(HANDSHAKE_TIMEOUT).fuse();
            pin_mut!(timeout);
            select! {
                result = handshake => result,
                _ = timeout => Err(anyhow!(
                    "the agent did not open its session within {HANDSHAKE_TIMEOUT:?}"
                )),
            }
        };
        let (session_id, steering_supported) = match handshake {
            Ok(session) => session,
            Err(error) => {
                connection.close().await;
                agent.stop.await;
                fail_opening_turn(host.as_ref(), turn, &error).await;
                drop((follow_ups, cancels));
                release_sinks.await;
                return Err(error);
            }
        };
        log::info!("Local ACP session {session_id} opened in {}", cwd.display());

        let (save_requests, _) = async_channel::unbounded();
        let turn_driver = TurnDriver {
            connection,
            notifications,
            follow_ups: Some(follow_ups),
            cancels: Some(cancels),
            host,
            telemetry: Arc::new(NoTelemetry),
            state: Arc::new(TurnState::default()),
            harness,
            turn,
            session_id,
            suppressed_startup_message: None,
            prompt_text: opening_prompt,
            initial_inbox_ready: None,
            skip_initial_prompt: false,
            initial_attachments: Vec::new(),
            attachments,
            boundary_snapshot: Arc::default(),
            save_requests,
            queued: VecDeque::new(),
            cancel_deadline: STEER_CANCEL_DEADLINE,
            steer_settle_deadline: STEER_SETTLE_DEADLINE,
            timer_factory: Arc::new(cancel_deadline),
            steering_supported,
            steering: None,
            awaiting_steer: VecDeque::new(),
            late_steers: Mutex::new(FuturesUnordered::new()),
        };
        // Closes the connection itself once the session is over.
        turn_driver.run(&mut mapper).await;
        release_sinks.await;
        agent.stop.await;
        Ok(())
    }
}

/// The client's ends of the agent's stdio, and how to stop the agent.
pub(super) struct ConnectedAgent {
    pub reader: Box<dyn AsyncRead + Send + Unpin>,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// Stops the agent once the connection has been closed. Dropping it unpolled stops the
    /// agent at once.
    pub stop: BoxFuture<'static, ()>,
}

pub(super) async fn connect(
    program: LocalAgentProgram,
    cwd: &Path,
    path_env: Option<&str>,
    background: &Arc<Background>,
) -> Result<ConnectedAgent> {
    match program {
        LocalAgentProgram::Process {
            candidates,
            args,
            install_hint,
        } => {
            let program = resolve_program(&candidates, |name| {
                path_env
                    .and_then(|path| resolve_executable_in_path(name, OsStr::new(path)))
                    .or_else(|| resolve_executable(name))
                    .map(Cow::into_owned)
            })
            .ok_or_else(|| {
                anyhow!(
                    "{} not found on PATH; {install_hint}",
                    candidates
                        .first()
                        .map(String::as_str)
                        .unwrap_or("the agent")
                )
            })?;
            spawn_process(&program, &args, cwd, path_env, background)
        }
        LocalAgentProgram::InProcess(agent) => Ok(connect_in_process(agent, background)),
        LocalAgentProgram::Unavailable(message) => Err(anyhow!(message)),
    }
}

/// The first of `candidates` that `resolve` finds.
fn resolve_program(
    candidates: &[String],
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Option<PathBuf> {
    candidates.iter().find_map(|name| resolve(name))
}

fn spawn_process(
    program: &Path,
    args: &[String],
    cwd: &Path,
    path_env: Option<&str>,
    background: &Arc<Background>,
) -> Result<ConnectedAgent> {
    let mut command = command::r#async::Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(command::Stdio::piped())
        .stdout(command::Stdio::piped())
        .stderr(command::Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = path_env {
        command.env("PATH", path);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("could not start {}", program.display()))?;
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err(anyhow!("{} started without piped stdio", program.display()));
    };
    if let Some(stderr) = child.stderr.take() {
        let name = program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        background
            .spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Some(Ok(line)) = futures::StreamExt::next(&mut lines).await {
                    log::warn!("{name}: {line}");
                }
            })
            .detach();
    }
    let name = program.display().to_string();
    let stop = async move {
        let exited = select! {
            status = child.status().fuse() => status.ok(),
            _ = Timer::after(PROCESS_EXIT_GRACE).fuse() => None,
        };
        match exited {
            Some(status) => log::info!("{name} exited ({status})"),
            None => log::info!("Stopping {name}"),
        }
        // Killed on drop if it is still running.
        drop(child);
    }
    .boxed();
    Ok(ConnectedAgent {
        reader: Box::new(stdout),
        writer: Box::new(stdin),
        stop,
    })
}

/// Aborts an in-process agent's task when dropped.
struct AbortOnDrop(BackgroundTask);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn connect_in_process(agent: InProcessAgent, background: &Arc<Background>) -> ConnectedAgent {
    let (client, agent_end) = tokio::io::duplex(IN_PROCESS_BUFFER_BYTES);
    let task = AbortOnDrop(background.spawn(agent(agent_end)));
    let (reader, writer) = tokio::io::split(client);
    ConnectedAgent {
        reader: Box::new(Compat::new(reader)),
        writer: Box::new(Compat::new(writer)),
        stop: async move { drop(task) }.boxed(),
    }
}

/// The server that gives the agent the app's browser and notes panels, where they exist.
fn panels_mcp_servers() -> Vec<McpServer> {
    #[cfg(target_os = "macos")]
    if HeaderToolbarItemKind::is_browser_supported()
        && let Some(spec) = crate::workspace::panel_agents::panels_spec()
    {
        return vec![McpServer::Stdio {
            name: spec.name.to_owned(),
            command: spec.command,
            args: spec.args,
            env: Vec::new(),
        }];
    }
    Vec::new()
}

/// What this client tells an agent about itself at `initialize`.
pub(super) fn initialize_params() -> InitializeParams {
    InitializeParams {
        protocol_version: PROTOCOL_VERSION,
        client_capabilities: ClientCapabilities {
            fs: FsCapabilities {
                read_text_file: true,
                write_text_file: true,
            },
            terminal: false,
        },
        client_info: ClientInfo {
            name: "warp".to_owned(),
            title: "Warp".to_owned(),
            version: ChannelState::app_version()
                .unwrap_or(env!("CARGO_PKG_VERSION"))
                .to_owned(),
        },
    }
}

/// Runs `initialize` and opens a new session in `cwd`. Returns the session id and whether the
/// agent takes steering.
async fn handshake(
    connection: &AcpConnection,
    cwd: &Path,
    attachments: &AttachmentResolver,
    model_config: Option<&HarnessModelConfig>,
    mcp_servers: Vec<McpServer>,
) -> Result<(String, bool)> {
    let initialize: InitializeResponse = connection
        .request(protocol::METHOD_INITIALIZE, initialize_params())
        .await
        .context("initialize failed")?;
    let agent_description = initialize
        .agent_info
        .as_ref()
        .map(|info| format!("{} {}", info.name, info.version))
        .unwrap_or_else(|| "unknown".to_owned());
    if initialize.protocol_version != PROTOCOL_VERSION {
        return Err(anyhow!(
            "agent {agent_description} speaks ACP protocol v{} but this client requires v{PROTOCOL_VERSION}",
            initialize.protocol_version
        ));
    }
    let capabilities = &initialize.agent_capabilities;
    let steering_supported = initialize.supports_steering();
    log::info!(
        "Local ACP agent initialized: agent={agent_description} auth_methods={} \
         steering={steering_supported} prompt_capabilities={:?}",
        initialize.auth_methods.len(),
        capabilities.prompt_capabilities,
    );
    attachments.set_prompt_capabilities(capabilities.prompt_capabilities);
    let clock = PhaseClock::start(HarnessSetupStage::SessionOpen, "opening its session");
    let (mut session, _) = open_session(
        connection,
        SessionPlan::New,
        cwd.display().to_string(),
        mcp_servers,
        &clock,
    )
    .await
    .map_err(|error| match error.downcast_ref::<RpcError>() {
        // The agent refusing the session for lack of credentials.
        Some(rpc_error) if rpc_error.code == -32000 => anyhow!(
            "{agent_description} is not signed in: {}",
            rpc_error.detail()
        ),
        Some(_) | None => error,
    })?;
    configure_saved_model_and_thinking_through_acp(connection, &mut session, model_config).await?;
    Ok((session.session_id, steering_supported))
}

/// Finishes the opening turn with `error`, so the conversation shows why the agent did not
/// answer.
async fn fail_opening_turn(host: &dyn TurnHost, turn: ExternalHarnessTurn, error: &anyhow::Error) {
    let finished = StreamFinished {
        reason: Some(stream_finished::Reason::InternalError(
            stream_finished::InternalError {
                message: format!("{error:#}"),
            },
        )),
        ..Default::default()
    };
    if host.finish_turn(turn.stream_id, finished).await.is_err() {
        log::warn!("The pane closed before the local agent's failure could be shown");
    }
}

fn actions_event(actions: Vec<ClientAction>) -> ResponseEvent {
    ResponseEvent {
        r#type: Some(response_event::Type::ClientActions(
            response_event::ClientActions { actions },
        )),
    }
}

/// Evaluates the agent's requests against the pane's controller.
struct ControllerPolicy {
    controller: ModelSpawner<BlocklistAIController>,
    escape_char: EscapeChar,
}

#[async_trait]
impl PolicyEvaluator for ControllerPolicy {
    async fn evaluate(&self, request: PolicyRequest) -> Result<PolicyDecision, RpcError> {
        let escape_char = self.escape_char;
        self.controller
            .spawn(move |controller, ctx| {
                request.evaluate(
                    controller,
                    controller.terminal_surface_id(),
                    escape_char,
                    ctx,
                )
            })
            .await
            .map_err(|_| RpcError::internal("the pane's agent view has closed"))
    }
}

/// The turn driver's view of a pane: its controller's native conversation, reached on the main
/// thread. Every call fails (or is skipped) once the controller has dropped.
struct GuiTurnHost {
    controller: ModelSpawner<BlocklistAIController>,
    conversation_id: AIConversationId,
}

impl GuiTurnHost {
    async fn with_controller<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut BlocklistAIController, &mut ModelContext<BlocklistAIController>) -> T
        + Send
        + 'static,
    ) -> Result<T> {
        self.controller
            .spawn(f)
            .await
            .map_err(|_| anyhow!("the pane's agent view has closed"))
    }

    async fn apply_event(
        &self,
        stream_id: ResponseStreamId,
        event: response_event::Type,
    ) -> Result<()> {
        self.with_controller(move |controller, ctx| {
            controller.apply_external_harness_event(
                &stream_id,
                ResponseEvent {
                    r#type: Some(event),
                },
                ctx,
            );
        })
        .await
    }
}

#[async_trait]
impl TurnHost for GuiTurnHost {
    async fn begin_turn(&self, initiator: Option<ParticipantId>) -> Result<ExternalHarnessTurn> {
        let conversation_id = self.conversation_id;
        self.with_controller(move |controller, ctx| {
            if let Some(initiator) = initiator {
                controller.set_current_response_initiator(initiator);
            }
            controller.begin_external_harness_turn(conversation_id, None, ctx)
        })
        .await?
        .map_err(|error| anyhow!("could not open a conversation turn: {error}"))
    }

    async fn on_prompt_submitted(&self) {}

    async fn apply_actions(
        &self,
        stream_id: &ResponseStreamId,
        actions: Vec<ClientAction>,
    ) -> Result<()> {
        if actions.is_empty() {
            return Ok(());
        }
        self.apply_event(
            stream_id.clone(),
            response_event::Type::ClientActions(response_event::ClientActions { actions }),
        )
        .await
    }

    async fn finish_turn(
        &self,
        stream_id: ResponseStreamId,
        finished: StreamFinished,
    ) -> Result<()> {
        self.apply_event(stream_id, response_event::Type::Finished(finished))
            .await
    }

    async fn cancel_turn(&self, stream_id: ResponseStreamId, by: TurnCancellation) {
        let reason = match by {
            TurnCancellation::FollowUp => CancellationReason::FollowUpSubmitted {
                is_for_same_conversation: true,
            },
            TurnCancellation::Interrupt => CancellationReason::ManuallyCancelled,
        };
        let cancelled = self
            .with_controller(move |controller, ctx| {
                controller.cancel_external_harness_turn(&stream_id, reason, ctx);
            })
            .await;
        if cancelled.is_err() {
            log::warn!("The pane closed before the cancelled local agent turn could be finished");
        }
    }

    async fn mark_conversation_cancelled(&self) {
        let conversation_id = self.conversation_id;
        let marked = self
            .with_controller(move |controller, ctx| {
                controller.mark_external_harness_conversation_cancelled(conversation_id, ctx);
            })
            .await;
        if marked.is_err() {
            log::warn!("The pane closed before the local agent conversation could be cancelled");
        }
    }

    async fn capture_snapshot(&self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// The agent is not a terminal block, so there is nothing to interrupt.
    async fn interrupt_terminal(&self) {}

    async fn show_queued_prompt(&self, prompt: &ExternalHarnessPrompt) -> Option<QueuedQueryId> {
        let conversation_id = self.conversation_id;
        let prompt = prompt.clone();
        self.with_controller(move |controller, ctx| {
            controller.show_external_harness_prompt_queued(conversation_id, &prompt, ctx)
        })
        .await
        .ok()
    }

    async fn hide_queued_prompt(&self, query_id: QueuedQueryId) {
        let conversation_id = self.conversation_id;
        let _ = self
            .with_controller(move |controller, ctx| {
                controller.hide_external_harness_prompt_queued(conversation_id, query_id, ctx);
            })
            .await;
    }

    /// The session releases the controller's sinks itself once the turn driver has dropped
    /// its receivers, and only if they are still its own (see
    /// [`BlocklistAIController::release_closed_external_harness_sinks`]).
    async fn turn_driver_stopped(&self) {}
}

/// A local session reports no telemetry.
struct NoTelemetry;

impl TurnTelemetry for NoTelemetry {
    fn action(
        &self,
        _event: AcpActionEvent,
        _outcome: &'static str,
        _started: chrono::DateTime<chrono::Utc>,
        _is_error: bool,
    ) {
    }
}

#[cfg(test)]
#[path = "local_tests.rs"]
mod tests;
