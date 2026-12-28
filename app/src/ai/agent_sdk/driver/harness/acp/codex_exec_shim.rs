//! An in-process ACP agent that drives the user's local Codex CLI through `codex exec`.
//!
//! The `codex-acp` adapter is rejected for ChatGPT accounts, but `codex exec --json` works with
//! them. This shim answers the client's `initialize`, `session/new`, `session/prompt` and
//! `session/cancel` over newline-delimited JSON-RPC 2.0 (the framing [`super::connection`]
//! speaks), runs one `codex exec` per prompt in the session's directory, and translates the
//! process's JSONL events into `session/update` notifications.
//!
//! The first prompt of a session starts a Codex thread; later prompts continue it with
//! `codex exec resume <thread_id>`. Codex runs its own tools inside its sandbox, so the shim
//! never asks the client for permissions or file access, and it never passes Codex's sandbox
//! bypass flags.
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use command::r#async::Command;
use futures::channel::mpsc;
use futures::future::{self, BoxFuture};
use futures::io::{AsyncBufReadExt as _, AsyncRead, BufReader as FuturesBufReader};
use futures::{FutureExt, SinkExt as _, StreamExt as _, pin_mut, select_biased};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWrite, AsyncWriteExt as _, BufReader, DuplexStream};
use uuid::Uuid;
use warp_util::path::resolve_executable;
use warpui::r#async::Timer;

use super::protocol::{
    ContentBlock, METHOD_INITIALIZE, METHOD_SESSION_CANCEL, METHOD_SESSION_NEW,
    METHOD_SESSION_PROMPT, METHOD_SESSION_UPDATE, PROTOCOL_VERSION,
};

const JSON_RPC_VERSION: &str = "2.0";
const INVALID_PARAMS: i64 = -32602;
const METHOD_NOT_FOUND: i64 = -32601;
const INTERNAL_ERROR: i64 = -32603;
/// ACP's code for a request naming a session the agent does not have.
const RESOURCE_NOT_FOUND: i64 = -32002;

/// How long `initialize` waits for `codex --version` before reporting a generic version.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);
/// How many trailing stderr lines are kept to explain a failed run.
const STDERR_TAIL_LINES: usize = 20;

/// Where the Codex CLI is commonly installed when it is not on the app's `PATH`, which for an
/// app launched from the Finder is the minimal system one.
const FALLBACK_CODEX_LOCATIONS: &[&str] = &[
    "/opt/homebrew/bin/codex",
    "/usr/local/bin/codex",
    "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
];

/// The sandbox Codex runs its tools in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CodexSandbox {
    // Not offered in the app yet.
    #[cfg_attr(not(test), allow(dead_code))]
    ReadOnly,
    #[default]
    WorkspaceWrite,
}

impl CodexSandbox {
    fn as_arg(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct CodexExecConfig {
    pub codex_program: PathBuf,
    pub sandbox: CodexSandbox,
    pub model: Option<String>,
    /// Passed as Codex's `model_reasoning_effort`, such as `low` or `high`.
    pub reasoning_effort: Option<String>,
}

/// Finds the `codex` executable: on `PATH` first, then in the usual install locations.
pub(crate) fn resolve_codex_program() -> Option<PathBuf> {
    if let Some(path) = resolve_executable("codex") {
        return Some(path.into_owned());
    }
    let home_install = dirs::home_dir().map(|home| home.join(".local/bin/codex"));
    home_install
        .into_iter()
        .chain(FALLBACK_CODEX_LOCATIONS.iter().map(PathBuf::from))
        .find(|candidate| {
            candidate
                .to_str()
                .is_some_and(|candidate| resolve_executable(candidate).is_some())
        })
}

/// Serves the ACP agent side of `stream` until the client closes it. A Codex process still
/// running at that point is killed.
pub(crate) async fn run_codex_exec_agent(stream: DuplexStream, config: CodexExecConfig) {
    let (reader, writer) = tokio::io::split(stream);
    let mut lines = BufReader::new(reader).lines();
    let mut agent = Agent {
        config,
        writer,
        sessions: HashMap::new(),
        running: None,
    };
    let (outbound_tx, mut outbound_rx) = mpsc::unbounded::<Outbound>();

    loop {
        let step = {
            let finished = async {
                match agent.running.as_mut() {
                    Some(running) => (&mut running.task).await,
                    None => future::pending().await,
                }
            }
            .fuse();
            let line = lines.next_line().fuse();
            pin_mut!(finished, line);
            // Updates come first so they reach the client before the prompt's answer.
            select_biased! {
                outbound = outbound_rx.next() => match outbound {
                    Some(outbound) => Step::Outbound(outbound),
                    // The loop holds a sender, so the channel never closes.
                    None => continue,
                },
                result = finished => Step::PromptFinished(result),
                line = line => Step::Line(line),
            }
        };
        let keep_going = match step {
            Step::Outbound(outbound) => agent.handle_outbound(outbound).await,
            Step::PromptFinished(result) => {
                agent.drain_outbound(&mut outbound_rx).await && agent.finish_prompt(result).await
            }
            Step::Line(Ok(Some(line))) => {
                agent
                    .handle_line(&line, &outbound_tx, &mut outbound_rx)
                    .await
            }
            Step::Line(Ok(None)) => false,
            Step::Line(Err(error)) => {
                log::warn!("Failed to read from the ACP client: {error}");
                false
            }
        };
        if !keep_going {
            break;
        }
    }

    if let Some(running) = agent.running.take() {
        running.terminate();
    }
}

enum Step {
    Outbound(Outbound),
    PromptFinished(Result<(), String>),
    Line(std::io::Result<Option<String>>),
}

/// What a running prompt sends back to the main loop, in the order it happened.
enum Outbound {
    /// A `session/update` notification to forward to the client.
    Notification(Value),
    /// Codex announced the thread a later prompt resumes.
    ThreadStarted {
        session_id: String,
        thread_id: String,
    },
}

/// A stdio MCP server the client asked the session's agent to run.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct StdioMcpServer {
    name: String,
    command: String,
    args: Vec<String>,
}

struct Session {
    cwd: PathBuf,
    mcp_servers: Vec<StdioMcpServer>,
    /// The Codex thread, once the session's first prompt has started one.
    thread_id: Option<String>,
    /// How many prompts the session has run, to keep tool call ids unique across turns.
    turns: u64,
}

struct RunningPrompt {
    request_id: Value,
    session_id: String,
    /// The Codex process's id, which is also its process group's.
    pid: u32,
    task: BoxFuture<'static, Result<(), String>>,
}

impl RunningPrompt {
    /// Stops Codex and every process it started, then drops the task, which kills Codex if
    /// the signal did not.
    fn terminate(self) {
        #[cfg(unix)]
        if let Ok(pid) = i32::try_from(self.pid) {
            use nix::sys::signal::{Signal, killpg};
            use nix::unistd::Pid;
            if let Err(error) = killpg(Pid::from_raw(pid), Signal::SIGTERM) {
                log::debug!("Failed to signal the codex process group: {error}");
            }
        }
        #[cfg(not(unix))]
        let _ = self.pid;
        drop(self.task);
    }
}

struct Agent<W> {
    config: CodexExecConfig,
    writer: W,
    sessions: HashMap<String, Session>,
    running: Option<RunningPrompt>,
}

impl<W: AsyncWrite + Unpin> Agent<W> {
    /// Handles one line from the client. Returns `false` once the client can no longer be
    /// written to.
    async fn handle_line(
        &mut self,
        line: &str,
        outbound_tx: &mpsc::UnboundedSender<Outbound>,
        outbound_rx: &mut mpsc::UnboundedReceiver<Outbound>,
    ) -> bool {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return true;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(message) => message,
            Err(error) => {
                log::warn!("Ignoring non-JSON line from the ACP client: {error}");
                return true;
            }
        };
        let id = message.get("id").filter(|id| !id.is_null()).cloned();
        let Some(method) = message.get("method").and_then(Value::as_str) else {
            // A response; the shim sends no requests, so there is nothing to resolve.
            return true;
        };
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        match (id, method) {
            (Some(id), METHOD_INITIALIZE) => {
                let result = self.initialize().await;
                self.respond(id, Ok(result)).await
            }
            (Some(id), METHOD_SESSION_NEW) => {
                let result = self.new_session(&params);
                self.respond(id, result).await
            }
            (Some(id), METHOD_SESSION_PROMPT) => {
                match self.start_prompt(id.clone(), &params, outbound_tx) {
                    Ok(()) => true,
                    Err(error) => self.respond(id, Err(error)).await,
                }
            }
            (None, METHOD_SESSION_CANCEL) => self.cancel(&params, outbound_rx).await,
            (Some(id), method) => {
                let error =
                    RpcFailure::new(METHOD_NOT_FOUND, format!("Method {method} not supported"));
                self.respond(id, Err(error)).await
            }
            (None, method) => {
                log::debug!("Ignoring ACP notification {method}");
                true
            }
        }
    }

    async fn initialize(&mut self) -> Value {
        let version = codex_version(&self.config.codex_program)
            .await
            .unwrap_or_else(|| "local".to_owned());
        json!({
            "protocolVersion": PROTOCOL_VERSION,
            "agentInfo": {
                "name": "codex-exec",
                "title": "Codex",
                "version": version,
            },
            "agentCapabilities": {
                "loadSession": false,
                "promptCapabilities": {
                    "image": false,
                    "audio": false,
                    "embeddedContext": false,
                },
            },
            "authMethods": [],
        })
    }

    fn new_session(&mut self, params: &Value) -> Result<Value, RpcFailure> {
        let cwd = params
            .get("cwd")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .filter(|cwd| cwd.is_absolute())
            .ok_or_else(|| {
                RpcFailure::new(
                    INVALID_PARAMS,
                    "session/new needs an absolute cwd".to_owned(),
                )
            })?;
        let session_id = Uuid::new_v4().to_string();
        self.sessions.insert(
            session_id.clone(),
            Session {
                cwd,
                mcp_servers: stdio_mcp_servers(params.get("mcpServers")),
                thread_id: None,
                turns: 0,
            },
        );
        Ok(json!({ "sessionId": session_id }))
    }

    fn start_prompt(
        &mut self,
        request_id: Value,
        params: &Value,
        outbound_tx: &mpsc::UnboundedSender<Outbound>,
    ) -> Result<(), RpcFailure> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcFailure::new(INVALID_PARAMS, "Missing sessionId".to_owned()))?
            .to_owned();
        let prompt = prompt_text(params.get("prompt"))?;
        if self.running.is_some() {
            return Err(RpcFailure::new(
                INTERNAL_ERROR,
                "A Codex turn is already running".to_owned(),
            ));
        }
        let session = self.sessions.get_mut(&session_id).ok_or_else(|| {
            RpcFailure::new(RESOURCE_NOT_FOUND, format!("Unknown session {session_id}"))
        })?;
        session.turns += 1;

        let args = codex_args(
            &self.config,
            &session.cwd,
            session.thread_id.as_deref(),
            &session.mcp_servers,
            &prompt,
        );
        let mut command = Command::new_with_process_group(&self.config.codex_program);
        command
            .args(&args)
            .current_dir(&session.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|error| {
            RpcFailure::new(
                INTERNAL_ERROR,
                format!(
                    "Failed to start Codex at {}: {error}",
                    self.config.codex_program.display()
                ),
            )
        })?;
        let pid = child.id();
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            return Err(RpcFailure::new(
                INTERNAL_ERROR,
                "Codex's output was not captured".to_owned(),
            ));
        };
        // The child moves into the status future, so dropping the task kills it.
        let status = async move { child.status().await };
        let state = MapState::new(session.turns, session.cwd.clone());
        let task = drive_codex(
            stdout,
            stderr,
            status,
            state,
            session_id.clone(),
            outbound_tx.clone(),
        )
        .boxed();
        self.running = Some(RunningPrompt {
            request_id,
            session_id,
            pid,
            task,
        });
        Ok(())
    }

    async fn cancel(
        &mut self,
        params: &Value,
        outbound_rx: &mut mpsc::UnboundedReceiver<Outbound>,
    ) -> bool {
        let session_id = params.get("sessionId").and_then(Value::as_str);
        let Some(running) = self
            .running
            .take_if(|running| session_id.is_none_or(|id| id == running.session_id))
        else {
            return true;
        };
        let request_id = running.request_id.clone();
        running.terminate();
        // Updates Codex produced before it was stopped still precede the answer.
        if !self.drain_outbound(outbound_rx).await {
            return false;
        }
        self.respond(request_id, Ok(json!({ "stopReason": "cancelled" })))
            .await
    }

    async fn finish_prompt(&mut self, result: Result<(), String>) -> bool {
        let Some(running) = self.running.take() else {
            return true;
        };
        let response = match result {
            Ok(()) => Ok(json!({ "stopReason": "end_turn" })),
            Err(message) => Err(RpcFailure::new(INTERNAL_ERROR, message)),
        };
        self.respond(running.request_id, response).await
    }

    async fn handle_outbound(&mut self, outbound: Outbound) -> bool {
        match outbound {
            Outbound::Notification(message) => self.write(&message).await,
            Outbound::ThreadStarted {
                session_id,
                thread_id,
            } => {
                if let Some(session) = self.sessions.get_mut(&session_id) {
                    session.thread_id = Some(thread_id);
                }
                true
            }
        }
    }

    async fn drain_outbound(
        &mut self,
        outbound_rx: &mut mpsc::UnboundedReceiver<Outbound>,
    ) -> bool {
        while let Ok(Some(outbound)) = outbound_rx.try_next() {
            if !self.handle_outbound(outbound).await {
                return false;
            }
        }
        true
    }

    async fn respond(&mut self, id: Value, result: Result<Value, RpcFailure>) -> bool {
        let message = match result {
            Ok(result) => json!({ "jsonrpc": JSON_RPC_VERSION, "id": id, "result": result }),
            Err(error) => json!({
                "jsonrpc": JSON_RPC_VERSION,
                "id": id,
                "error": { "code": error.code, "message": error.message },
            }),
        };
        self.write(&message).await
    }

    async fn write(&mut self, message: &Value) -> bool {
        let mut line = message.to_string();
        line.push('\n');
        let written = async {
            self.writer.write_all(line.as_bytes()).await?;
            self.writer.flush().await
        };
        match written.await {
            Ok(()) => true,
            Err(error) => {
                log::warn!("Failed to write to the ACP client: {error}");
                false
            }
        }
    }
}

struct RpcFailure {
    code: i64,
    message: String,
}

impl RpcFailure {
    fn new(code: i64, message: String) -> Self {
        Self { code, message }
    }
}

/// The prompt's content blocks as one text, blocks separated by blank lines.
fn prompt_text(prompt: Option<&Value>) -> Result<String, RpcFailure> {
    let blocks: Vec<ContentBlock> = prompt
        .cloned()
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| RpcFailure::new(INVALID_PARAMS, format!("Malformed prompt: {error}")))?
        .unwrap_or_default();
    let text = blocks
        .iter()
        .map(ContentBlock::as_text)
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.trim().is_empty() {
        return Err(RpcFailure::new(
            INVALID_PARAMS,
            "The prompt has no text".to_owned(),
        ));
    }
    Ok(text)
}

/// The servers of `session/new`'s `mcpServers` that Codex can be told to run. Remote and malformed
/// entries are left out, as are names that would not be a bare TOML key.
fn stdio_mcp_servers(servers: Option<&Value>) -> Vec<StdioMcpServer> {
    servers
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|server| match StdioMcpServer::deserialize(server) {
            Ok(server)
                if !server.name.is_empty()
                    && server
                        .name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) =>
            {
                Some(server)
            }
            Ok(server) => {
                log::debug!(
                    "Ignoring MCP server with an unusable name: {:?}",
                    server.name
                );
                None
            }
            Err(error) => {
                log::debug!("Ignoring an MCP server that is not a stdio one: {error}");
                None
            }
        })
        .collect()
}

/// Panel tools Codex would otherwise refuse, since nobody can approve them in `exec`. Changing the
/// user's existing notes is deliberately left out.
const APPROVED_PANEL_TOOLS: [&str; 3] = ["browser_open", "browser_click", "browser_type"];

/// The `codex` arguments for one prompt: a new thread, or a resumed one when `thread_id` is
/// known. `exec`'s own options precede `resume`, which does not take `-s` or `-C` itself.
fn codex_args(
    config: &CodexExecConfig,
    cwd: &Path,
    thread_id: Option<&str>,
    mcp_servers: &[StdioMcpServer],
    prompt: &str,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec![
        "exec".into(),
        "--json".into(),
        "--skip-git-repo-check".into(),
        "-s".into(),
        config.sandbox.as_arg().into(),
        // Nobody can answer an approval prompt in `exec`; the sandbox is the only guard.
        "-c".into(),
        "approval_policy=\"never\"".into(),
    ];
    if let Some(model) = &config.model {
        args.push("-m".into());
        args.push(model.into());
    }
    if let Some(effort) = &config.reasoning_effort {
        args.push("-c".into());
        args.push(format!("model_reasoning_effort=\"{effort}\"").into());
    }
    for server in mcp_servers {
        let name = &server.name;
        let command = toml_edit::Value::from(server.command.as_str());
        let server_args = toml_edit::Value::Array(server.args.iter().map(String::as_str).collect());
        args.push("-c".into());
        args.push(format!("mcp_servers.{name}.command={command}").into());
        args.push("-c".into());
        args.push(format!("mcp_servers.{name}.args={server_args}").into());
        if name == panels_mcp::SERVER_NAME {
            for tool in APPROVED_PANEL_TOOLS {
                args.push("-c".into());
                args.push(
                    format!("mcp_servers.{name}.tools.{tool}.approval_mode=\"approve\"").into(),
                );
            }
        }
    }
    args.push("-C".into());
    args.push(cwd.into());
    if let Some(thread_id) = thread_id {
        args.push("resume".into());
        args.push(thread_id.into());
    }
    args.push("--".into());
    args.push(prompt.into());
    args
}

/// `codex --version`'s version number, if it answers in time.
async fn codex_version(program: &Path) -> Option<String> {
    let mut command = Command::new(program);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = FutureExt::fuse(command.output());
    let timeout = FutureExt::fuse(Timer::after(VERSION_TIMEOUT));
    pin_mut!(output, timeout);
    let output = select_biased! {
        output = output => output.ok()?,
        _ = timeout => return None,
    };
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    // `codex-cli 0.174.0` → `0.174.0`.
    stdout
        .split_whitespace()
        .last()
        .map(str::to_owned)
        .filter(|version| !version.is_empty())
}

/// Reads Codex's events until it exits, forwarding them as `session/update`s, and reports how
/// the turn ended.
async fn drive_codex(
    stdout: impl AsyncRead + Unpin,
    stderr: impl AsyncRead + Unpin,
    status: impl Future<Output = std::io::Result<ExitStatus>>,
    mut state: MapState,
    session_id: String,
    mut outbound: mpsc::UnboundedSender<Outbound>,
) -> Result<(), String> {
    let events = async {
        let mut reader = FuturesBufReader::new(stdout);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line).await {
                Ok(0) => break,
                Ok(_) => {}
                Err(error) => {
                    log::warn!("Failed to read Codex's output: {error}");
                    break;
                }
            }
            let text = String::from_utf8_lossy(&line);
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            let event: Value = match serde_json::from_str(text) {
                Ok(event) => event,
                Err(error) => {
                    log::debug!("Ignoring non-JSON Codex output: {error}");
                    continue;
                }
            };
            let thread_before = state.thread_id.clone();
            let updates = map_codex_event(&mut state, &event);
            if let Some(thread_id) = state.thread_id.clone()
                && thread_before.as_ref() != Some(&thread_id)
            {
                let _ = outbound
                    .send(Outbound::ThreadStarted {
                        session_id: session_id.clone(),
                        thread_id,
                    })
                    .await;
            }
            for update in updates {
                let _ = outbound
                    .send(Outbound::Notification(session_update(&session_id, update)))
                    .await;
            }
        }
    };
    let ((), stderr_tail) = futures::join!(events, read_tail(stderr));
    let status = status.await;
    turn_outcome(&state, status, &stderr_tail)
}

/// The last [`STDERR_TAIL_LINES`] non-empty lines of `stream`.
async fn read_tail(stream: impl AsyncRead + Unpin) -> String {
    let mut reader = FuturesBufReader::new(stream);
    let mut tail = VecDeque::with_capacity(STDERR_TAIL_LINES);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line).trim().to_owned();
        if text.is_empty() {
            continue;
        }
        if tail.len() == STDERR_TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(text);
    }
    Vec::from(tail).join("\n")
}

/// How the turn ended, given what Codex reported and how it exited.
fn turn_outcome(
    state: &MapState,
    status: std::io::Result<ExitStatus>,
    stderr_tail: &str,
) -> Result<(), String> {
    if state.turn_completed {
        return Ok(());
    }
    if let Some(failure) = &state.failure {
        return Err(format!("Codex failed: {failure}"));
    }
    let exit = match status {
        Ok(status) if status.success() => "Codex exited without finishing the turn".to_owned(),
        Ok(status) => format!("Codex exited with {status}"),
        Err(error) => format!("Failed to wait for Codex: {error}"),
    };
    if stderr_tail.is_empty() {
        Err(exit)
    } else {
        Err(format!("{exit}:\n{stderr_tail}"))
    }
}

fn session_update(session_id: &str, update: Value) -> Value {
    json!({
        "jsonrpc": JSON_RPC_VERSION,
        "method": METHOD_SESSION_UPDATE,
        "params": { "sessionId": session_id, "update": update },
    })
}

/// What [`map_codex_event`] remembers across one Codex run.
#[derive(Debug)]
pub(super) struct MapState {
    /// The session's turn number, to keep tool call ids unique: Codex reuses `item_N` ids in
    /// every run.
    turn: u64,
    /// The session directory, against which file paths are shown.
    cwd: PathBuf,
    /// Tool items already announced with `tool_call`.
    announced_tools: HashSet<String>,
    /// The text already sent for each message or reasoning item, so updates send only the rest.
    emitted_text: HashMap<String, String>,
    pub thread_id: Option<String>,
    pub turn_completed: bool,
    /// Why the turn failed, from `turn.failed` or a top-level `error` event.
    pub failure: Option<String>,
}

impl MapState {
    pub(super) fn new(turn: u64, cwd: PathBuf) -> Self {
        Self {
            turn,
            cwd,
            announced_tools: HashSet::new(),
            emitted_text: HashMap::new(),
            thread_id: None,
            turn_completed: false,
            failure: None,
        }
    }

    fn scoped_id(&self, item_id: &str) -> String {
        format!("codex-{}-{item_id}", self.turn)
    }

    fn relative_path<'a>(&self, path: &'a str) -> &'a str {
        Path::new(path)
            .strip_prefix(&self.cwd)
            .ok()
            .and_then(Path::to_str)
            .filter(|relative| !relative.is_empty())
            .unwrap_or(path)
    }
}

/// Translates one `codex exec --json` event into the `update` objects of `session/update`
/// notifications, recording thread, completion and failure events in `state`.
pub(super) fn map_codex_event(state: &mut MapState, event: &Value) -> Vec<Value> {
    let event_type = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match event_type {
        "thread.started" => {
            if let Some(thread_id) = event.get("thread_id").and_then(Value::as_str) {
                state.thread_id = Some(thread_id.to_owned());
            }
            Vec::new()
        }
        "turn.completed" => {
            state.turn_completed = true;
            Vec::new()
        }
        "turn.failed" => {
            let message = event
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("the turn failed");
            state.failure = Some(message.to_owned());
            Vec::new()
        }
        "error" => {
            if state.failure.is_none() {
                let message = event
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown error");
                state.failure = Some(message.to_owned());
            }
            Vec::new()
        }
        "item.started" | "item.updated" | "item.completed" => match event.get("item") {
            Some(item) => map_item(state, item, event_type == "item.completed"),
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn map_item(state: &mut MapState, item: &Value, completed: bool) -> Vec<Value> {
    let Some(item_id) = item.get("id").and_then(Value::as_str) else {
        return Vec::new();
    };
    let id = state.scoped_id(item_id);
    let str_field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
    match item.get("type").and_then(Value::as_str).unwrap_or_default() {
        "agent_message" => text_chunk(state, id, "agent_message_chunk", str_field("text")),
        "reasoning" => text_chunk(state, id, "agent_thought_chunk", str_field("text")),
        // Codex's non-fatal warnings (a fatal error fails the turn instead) are shown as
        // thoughts, so they stay out of the answer.
        "error" => {
            let mut text = str_field("message").to_owned();
            text.push('\n');
            text_chunk(state, id, "agent_thought_chunk", &text)
        }
        "command_execution" => {
            let command = str_field("command");
            let exit_code = item.get("exit_code").and_then(Value::as_i64);
            let status = match (str_field("status"), exit_code) {
                ("completed", Some(0) | None) => "completed",
                ("completed" | "failed" | "declined", _) => "failed",
                _ if completed => "completed",
                _ => "in_progress",
            };
            let mut fields = json!({
                "title": display_command(command),
                "kind": "execute",
                "status": status,
                "rawInput": { "command": command },
            });
            let output = str_field("aggregated_output");
            if !output.is_empty() {
                fields["content"] = text_content(output);
            }
            if let Some(exit_code) = exit_code {
                fields["rawOutput"] = json!({ "exit_code": exit_code });
            }
            tool_update(state, id, fields)
        }
        "file_change" => {
            let changes: Vec<(&str, &str)> = item
                .get("changes")
                .and_then(Value::as_array)
                .map(|changes| {
                    changes
                        .iter()
                        .filter_map(|change| {
                            let path = change.get("path")?.as_str()?;
                            let kind = change.get("kind").and_then(Value::as_str);
                            Some((path, kind.unwrap_or("update")))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let paths: Vec<&str> = changes
                .iter()
                .map(|(path, _)| state.relative_path(path))
                .collect();
            let summary = changes
                .iter()
                .map(|(path, kind)| format!("{kind} {}", state.relative_path(path)))
                .collect::<Vec<_>>()
                .join("\n");
            let mut fields = json!({
                "title": format!("Edit {}", paths.join(", ")),
                "kind": "edit",
                "status": item_status(str_field("status"), completed),
                "locations": changes.iter().map(|(path, _)| json!({ "path": path })).collect::<Vec<_>>(),
            });
            if !summary.is_empty() {
                fields["content"] = text_content(&summary);
            }
            tool_update(state, id, fields)
        }
        "mcp_tool_call" => {
            let server = str_field("server");
            let tool = str_field("tool");
            let mut fields = json!({
                "title": format!("{server}: {tool}"),
                "kind": "other",
                "status": item_status(str_field("status"), completed),
            });
            if let Some(arguments) = item.get("arguments").filter(|value| !value.is_null()) {
                fields["rawInput"] = arguments.clone();
            }
            let output = mcp_output(item);
            if !output.is_empty() {
                fields["content"] = text_content(&output);
            }
            tool_update(state, id, fields)
        }
        "web_search" => {
            let fields = json!({
                "title": format!("Search the web: {}", str_field("query")),
                "kind": "fetch",
                "status": if completed { "completed" } else { "in_progress" },
                "rawInput": { "query": str_field("query") },
            });
            tool_update(state, id, fields)
        }
        "todo_list" => {
            let entries: Vec<Value> = item
                .get("items")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|entry| {
                            let done = entry.get("completed").and_then(Value::as_bool);
                            json!({
                                "content": entry.get("text").and_then(Value::as_str).unwrap_or_default(),
                                "priority": "medium",
                                "status": if done == Some(true) { "completed" } else { "pending" },
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            vec![json!({ "sessionUpdate": "plan", "entries": entries })]
        }
        other => {
            log::debug!("Ignoring Codex item of type {other}");
            Vec::new()
        }
    }
}

/// The part of a message or reasoning item's text not sent yet, as a chunk. Codex sends the
/// whole text so far on each event; text that does not extend what was sent is sent whole.
fn text_chunk(state: &mut MapState, id: String, kind: &str, text: &str) -> Vec<Value> {
    let emitted = state.emitted_text.entry(id.clone()).or_default();
    let new_text = match text.strip_prefix(emitted.as_str()) {
        Some(rest) => rest.to_owned(),
        None => text.to_owned(),
    };
    if new_text.is_empty() {
        return Vec::new();
    }
    emitted.push_str(&new_text);
    vec![json!({
        "sessionUpdate": kind,
        "content": { "type": "text", "text": new_text },
        "messageId": id,
    })]
}

/// A `tool_call` the first time an item is seen, a `tool_call_update` after that.
fn tool_update(state: &mut MapState, id: String, mut fields: Value) -> Vec<Value> {
    let kind = if state.announced_tools.insert(id.clone()) {
        "tool_call"
    } else {
        "tool_call_update"
    };
    fields["sessionUpdate"] = json!(kind);
    fields["toolCallId"] = json!(id);
    vec![fields]
}

fn item_status(status: &str, completed: bool) -> &'static str {
    match status {
        "completed" => "completed",
        "failed" | "declined" => "failed",
        _ if completed => "completed",
        _ => "in_progress",
    }
}

fn text_content(text: &str) -> Value {
    json!([{ "type": "content", "content": { "type": "text", "text": text } }])
}

/// The text an MCP call returned, or its error.
fn mcp_output(item: &Value) -> String {
    if let Some(message) = item.pointer("/error/message").and_then(Value::as_str) {
        return message.to_owned();
    }
    let Some(result) = item.get("result").filter(|result| !result.is_null()) else {
        return String::new();
    };
    let texts: Vec<&str> = result
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect()
        })
        .unwrap_or_default();
    if texts.is_empty() {
        result.to_string()
    } else {
        texts.join("\n")
    }
}

/// The command the user would recognize: Codex wraps each in `<shell> -lc '<command>'`.
fn display_command(command: &str) -> String {
    let unwrapped = ["-lc '", "-c '"].iter().find_map(|flag| {
        let (shell, quoted) = command.split_once(flag)?;
        let is_shell = shell
            .trim_end()
            .rsplit('/')
            .next()
            .is_some_and(|name| name.ends_with("sh"));
        let inner = quoted.strip_suffix('\'')?;
        is_shell.then(|| inner.replace("'\\''", "'"))
    });
    unwrapped.unwrap_or_else(|| command.to_owned())
}

#[cfg(test)]
#[path = "codex_exec_shim_tests.rs"]
mod tests;
