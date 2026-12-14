//! Switching a pane's CLI agent between the installed agents (Claude Code, Codex, Gemini and
//! more), carrying the work over in a handoff file (WarpOss, `FeatureFlag::LocalOnlyNoAccount`,
//! macOS). See `specs/agent-handoff.md`.

pub mod commands;
pub mod document;
pub mod locate;
pub mod remote_control;
pub mod switch;
pub mod transcript;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local};
use command::r#async::Command;
use futures::{FutureExt as _, select};
use warp_features::FeatureFlag;
use warpui::r#async::Timer;
use warpui::{Entity, EntityId, ModelContext, SingletonEntity};

use self::document::HandoffDocument;
use self::switch::{AgentSwitch, PrepareError, SwitchEffect, SwitchInput, SwitchPhase};
use self::transcript::TranscriptDigest;
use crate::terminal::CLIAgent;
use crate::terminal::local_shell::LocalShellState;

const GIT_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether agent switching is offered at all.
pub fn is_enabled() -> bool {
    cfg!(target_os = "macos") && FeatureFlag::LocalOnlyNoAccount.is_enabled()
}

/// An agent a pane can switch between. Agents without a brand icon are left out, since the
/// switcher is opened from that icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HandoffAgent {
    Claude,
    Codex,
    Gemini,
    Antigravity,
    Grok,
    OpenCode,
    Copilot,
    Cursor,
    Amp,
    Droid,
    Goose,
    Kiro,
    Auggie,
    Pi,
    OhMyPi,
    Muse,
}

impl HandoffAgent {
    pub const ALL: [HandoffAgent; 16] = [
        HandoffAgent::Claude,
        HandoffAgent::Codex,
        HandoffAgent::Gemini,
        HandoffAgent::Antigravity,
        HandoffAgent::Grok,
        HandoffAgent::OpenCode,
        HandoffAgent::Copilot,
        HandoffAgent::Cursor,
        HandoffAgent::Amp,
        HandoffAgent::Droid,
        HandoffAgent::Goose,
        HandoffAgent::Kiro,
        HandoffAgent::Auggie,
        HandoffAgent::Pi,
        HandoffAgent::OhMyPi,
        HandoffAgent::Muse,
    ];

    pub fn from_cli_agent(agent: CLIAgent) -> Option<Self> {
        match agent {
            CLIAgent::Claude => Some(HandoffAgent::Claude),
            CLIAgent::Codex => Some(HandoffAgent::Codex),
            CLIAgent::Gemini => Some(HandoffAgent::Gemini),
            CLIAgent::Antigravity => Some(HandoffAgent::Antigravity),
            CLIAgent::Grok => Some(HandoffAgent::Grok),
            CLIAgent::OpenCode => Some(HandoffAgent::OpenCode),
            CLIAgent::Copilot => Some(HandoffAgent::Copilot),
            CLIAgent::CursorCli => Some(HandoffAgent::Cursor),
            CLIAgent::Amp => Some(HandoffAgent::Amp),
            CLIAgent::Droid => Some(HandoffAgent::Droid),
            CLIAgent::Goose => Some(HandoffAgent::Goose),
            CLIAgent::Kiro => Some(HandoffAgent::Kiro),
            CLIAgent::Auggie => Some(HandoffAgent::Auggie),
            CLIAgent::Pi => Some(HandoffAgent::Pi),
            CLIAgent::OhMyPi => Some(HandoffAgent::OhMyPi),
            CLIAgent::Muse => Some(HandoffAgent::Muse),
            CLIAgent::Hermes | CLIAgent::Vibe | CLIAgent::WarpTui | CLIAgent::Unknown => None,
        }
    }

    pub fn cli_agent(self) -> CLIAgent {
        match self {
            HandoffAgent::Claude => CLIAgent::Claude,
            HandoffAgent::Codex => CLIAgent::Codex,
            HandoffAgent::Gemini => CLIAgent::Gemini,
            HandoffAgent::Antigravity => CLIAgent::Antigravity,
            HandoffAgent::Grok => CLIAgent::Grok,
            HandoffAgent::OpenCode => CLIAgent::OpenCode,
            HandoffAgent::Copilot => CLIAgent::Copilot,
            HandoffAgent::Cursor => CLIAgent::CursorCli,
            HandoffAgent::Amp => CLIAgent::Amp,
            HandoffAgent::Droid => CLIAgent::Droid,
            HandoffAgent::Goose => CLIAgent::Goose,
            HandoffAgent::Kiro => CLIAgent::Kiro,
            HandoffAgent::Auggie => CLIAgent::Auggie,
            HandoffAgent::Pi => CLIAgent::Pi,
            HandoffAgent::OhMyPi => CLIAgent::OhMyPi,
            HandoffAgent::Muse => CLIAgent::Muse,
        }
    }

    pub fn display_name(self) -> &'static str {
        self.cli_agent().display_name()
    }

    /// The executable, also used in handoff file names.
    pub fn program(self) -> &'static str {
        match self {
            // `agent` is Cursor's newer alias; `cursor-agent` is on every install.
            HandoffAgent::Cursor => "cursor-agent",
            HandoffAgent::Claude
            | HandoffAgent::Codex
            | HandoffAgent::Gemini
            | HandoffAgent::Antigravity
            | HandoffAgent::Grok
            | HandoffAgent::OpenCode
            | HandoffAgent::Copilot
            | HandoffAgent::Amp
            | HandoffAgent::Droid
            | HandoffAgent::Goose
            | HandoffAgent::Kiro
            | HandoffAgent::Auggie
            | HandoffAgent::Pi
            | HandoffAgent::OhMyPi
            | HandoffAgent::Muse => self.cli_agent().command_prefix(),
        }
    }

    /// Whether the switcher lists this agent even when it isn't installed.
    pub fn is_always_listed(self) -> bool {
        matches!(self, HandoffAgent::Claude | HandoffAgent::Codex)
    }

    /// The target of the Command Palette's switch: Codex from Claude Code, otherwise Claude Code.
    pub fn default_switch_target(self) -> Self {
        match self {
            HandoffAgent::Claude => HandoffAgent::Codex,
            HandoffAgent::Codex
            | HandoffAgent::Gemini
            | HandoffAgent::Antigravity
            | HandoffAgent::Grok
            | HandoffAgent::OpenCode
            | HandoffAgent::Copilot
            | HandoffAgent::Cursor
            | HandoffAgent::Amp
            | HandoffAgent::Droid
            | HandoffAgent::Goose
            | HandoffAgent::Kiro
            | HandoffAgent::Auggie
            | HandoffAgent::Pi
            | HandoffAgent::OhMyPi
            | HandoffAgent::Muse => HandoffAgent::Claude,
        }
    }
}

/// What the user asked of the footer's agent switcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSwitchRequest {
    SwitchTo(HandoffAgent),
    ForceQuit,
    Dismiss,
}

/// An agent session this pane switched away from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub agent: HandoffAgent,
    pub session_id: Option<String>,
    pub transcript_path: Option<PathBuf>,
    pub last_handoff: PathBuf,
}

/// Per-pane switch state, kept for the app run only.
#[derive(Default)]
pub struct PaneHandoff {
    switch: AgentSwitch,
    /// One entry per agent, the latest session the pane left.
    history: Vec<HistoryEntry>,
    /// The agent the last switch launched and whether it resumed an earlier session.
    launched: Option<(HandoffAgent, bool)>,
    pending: Option<PendingSwitch>,
    /// What the user hadn't sent to the previous agent, offered again to the next one.
    unsent_text: Option<String>,
}

/// The switch in progress, until its target launches.
struct PendingSwitch {
    target: HandoffAgent,
    resumes_session: bool,
    request: Option<PrepareRequest>,
}

#[derive(Debug, Clone)]
pub enum AgentHandoffEvent {
    Changed { terminal_view_id: EntityId },
}

/// Switch state for every pane, plus which agents are installed.
#[derive(Default)]
pub struct AgentHandoffModel {
    panes: HashMap<EntityId, PaneHandoff>,
    installed: HashMap<HandoffAgent, bool>,
}

impl Entity for AgentHandoffModel {
    type Event = AgentHandoffEvent;
}

impl SingletonEntity for AgentHandoffModel {}

impl AgentHandoffModel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn phase(&self, terminal_view_id: EntityId) -> &SwitchPhase {
        static IDLE: SwitchPhase = SwitchPhase::Idle;
        self.panes
            .get(&terminal_view_id)
            .map_or(&IDLE, |pane| pane.switch.phase())
    }

    pub fn is_switching(&self, terminal_view_id: EntityId) -> bool {
        self.panes
            .get(&terminal_view_id)
            .is_some_and(|pane| pane.switch.is_active())
    }

    /// `None` until the first check finishes.
    pub fn is_installed(&self, agent: HandoffAgent) -> Option<bool> {
        self.installed.get(&agent).copied()
    }

    pub fn apply(
        &mut self,
        terminal_view_id: EntityId,
        input: SwitchInput,
        ctx: &mut ModelContext<Self>,
    ) -> Vec<SwitchEffect> {
        let pane = self.panes.entry(terminal_view_id).or_default();
        let effects = pane.switch.handle(input);
        if !pane.switch.is_active() {
            pane.pending = None;
        }
        ctx.emit(AgentHandoffEvent::Changed { terminal_view_id });
        effects
    }

    /// The session to resume when switching this pane to `agent`.
    pub fn resume_session(&self, terminal_view_id: EntityId, agent: HandoffAgent) -> Option<&str> {
        self.panes
            .get(&terminal_view_id)?
            .history
            .iter()
            .find(|entry| entry.agent == agent)?
            .session_id
            .as_deref()
    }

    /// Whether the agent now running was resumed by an earlier switch.
    pub fn was_resumed(&self, terminal_view_id: EntityId, agent: HandoffAgent) -> bool {
        self.panes
            .get(&terminal_view_id)
            .and_then(|pane| pane.launched)
            .is_some_and(|(launched, resumed)| launched == agent && resumed)
    }

    /// Stores what a switch needs before its first input is handled.
    pub fn begin(
        &mut self,
        terminal_view_id: EntityId,
        request: PrepareRequest,
        resumes_session: bool,
        unsent_text: Option<String>,
    ) {
        let pane = self.panes.entry(terminal_view_id).or_default();
        pane.pending = Some(PendingSwitch {
            target: request.to,
            resumes_session,
            request: Some(request),
        });
        pane.unsent_text = unsent_text;
    }

    pub fn take_prepare_request(&mut self, terminal_view_id: EntityId) -> Option<PrepareRequest> {
        self.panes
            .get_mut(&terminal_view_id)?
            .pending
            .as_mut()?
            .request
            .take()
    }

    /// Records that the pending switch's target was launched.
    pub fn mark_launched(&mut self, terminal_view_id: EntityId) {
        if let Some(pane) = self.panes.get_mut(&terminal_view_id)
            && let Some(pending) = pane.pending.take()
        {
            pane.launched = Some((pending.target, pending.resumes_session));
        }
    }

    pub fn record_left_session(&mut self, terminal_view_id: EntityId, entry: HistoryEntry) {
        let history = &mut self.panes.entry(terminal_view_id).or_default().history;
        history.retain(|existing| existing.agent != entry.agent);
        history.push(entry);
    }

    pub fn take_unsent_text(&mut self, terminal_view_id: EntityId) -> Option<String> {
        self.panes
            .get_mut(&terminal_view_id)
            .and_then(|pane| pane.unsent_text.take())
    }

    /// Re-checks which agents are on the interactive shell's `PATH`.
    pub fn refresh_installed(&mut self, ctx: &mut ModelContext<Self>) {
        let path = LocalShellState::interactive_path_env_var(ctx);
        ctx.spawn(
            async move {
                let path = path.await;
                HandoffAgent::ALL.map(|agent| (agent, is_installed(agent, path.clone())))
            },
            |me, results, ctx| {
                me.installed.extend(results);
                ctx.notify();
            },
        );
    }
}

#[cfg(target_os = "macos")]
fn is_installed(agent: HandoffAgent, interactive_path: Option<String>) -> bool {
    crate::settings_view::cli_agent_versions::resolve_program(agent.program(), interactive_path)
        .is_some()
}

#[cfg(not(target_os = "macos"))]
fn is_installed(_agent: HandoffAgent, _interactive_path: Option<String>) -> bool {
    true
}

/// Everything the background job needs to write the handoff file.
pub struct PrepareRequest {
    pub from: HandoffAgent,
    pub to: HandoffAgent,
    pub cwd: String,
    /// Reported by the agent's hooks, when it has them.
    pub session_id: Option<String>,
    pub transcript_path: Option<PathBuf>,
    /// When the agent's command block started.
    pub agent_started_at: SystemTime,
    /// Set when only work since the agent was resumed belongs in the handoff.
    pub digest_since: Option<SystemTime>,
    pub home: Option<PathBuf>,
    pub handoffs_dir: PathBuf,
}

/// The written handoff and what was learnt about the session it summarises.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub handoff: PathBuf,
    pub session_id: Option<String>,
    pub transcript_path: Option<PathBuf>,
}

/// Checks the target is installed, then writes the handoff file.
pub async fn prepare_handoff(
    request: PrepareRequest,
    interactive_path: impl std::future::Future<Output = Option<String>>,
) -> Result<Prepared, PrepareError> {
    if !is_installed(request.to, interactive_path.await) {
        return Err(PrepareError::TargetNotInstalled);
    }
    let (session_id, transcript_path) = locate_transcript(&request);
    let digest = match &transcript_path {
        Some(path) => transcript::digest_file(request.from, path, request.digest_since)
            .unwrap_or_else(|error| {
                log::warn!("Couldn't read the agent transcript for the handoff: {error}");
                TranscriptDigest::default()
            }),
        None => TranscriptDigest::default(),
    };
    let branch = run_git(&request.cwd, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await
        .map(|out| out.trim().to_owned())
        .filter(|branch| !branch.is_empty());
    let git_status = run_git(&request.cwd, &["status", "--short"]).await;
    let created_at = Local::now();
    let contents = document::render(&HandoffDocument {
        from: request.from,
        to: request.to,
        project_path: &request.cwd,
        branch: branch.as_deref(),
        git_status: git_status.as_deref(),
        digest: &digest,
        transcript_path: transcript_path.as_deref(),
        covers_since: request.digest_since.map(DateTime::<Local>::from),
        created_at,
    });
    let handoff =
        request
            .handoffs_dir
            .join(document::file_name(created_at, request.from, request.to));
    write_private(&handoff, &contents)
        .map_err(|error| PrepareError::Failed(format!("{}: {error}", handoff.display())))?;
    Ok(Prepared {
        handoff,
        session_id,
        transcript_path,
    })
}

fn locate_transcript(request: &PrepareRequest) -> (Option<String>, Option<PathBuf>) {
    let reported = request
        .transcript_path
        .clone()
        .filter(|path| path.is_file());
    if let Some(path) = reported {
        return (request.session_id.clone(), Some(path));
    }
    let Some(home) = &request.home else {
        return (request.session_id.clone(), None);
    };
    match request.from {
        HandoffAgent::Claude => {
            let path =
                locate::newest_claude_transcript(home, &request.cwd, request.agent_started_at);
            // Claude names each transcript after its session id.
            let session_id = request.session_id.clone().or_else(|| {
                path.as_ref()
                    .and_then(|path| path.file_stem())
                    .and_then(|stem| stem.to_str())
                    .map(str::to_owned)
            });
            (session_id, path)
        }
        HandoffAgent::Codex => {
            if let Some(id) = &request.session_id
                && let Some(path) = locate::find_codex_rollout_by_id(home, id)
            {
                return (Some(id.clone()), Some(path));
            }
            match locate::find_codex_rollout_since(home, &request.cwd, request.agent_started_at) {
                Some((path, meta)) => (Some(meta.id), Some(path)),
                None => (request.session_id.clone(), None),
            }
        }
        HandoffAgent::Gemini
        | HandoffAgent::Antigravity
        | HandoffAgent::Grok
        | HandoffAgent::OpenCode
        | HandoffAgent::Copilot
        | HandoffAgent::Cursor
        | HandoffAgent::Amp
        | HandoffAgent::Droid
        | HandoffAgent::Goose
        | HandoffAgent::Kiro
        | HandoffAgent::Auggie
        | HandoffAgent::Pi
        | HandoffAgent::OhMyPi
        | HandoffAgent::Muse => (request.session_id.clone(), None),
    }
}

/// The trimmed stdout of a successful `git` run in `cwd`.
async fn run_git(cwd: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(command::Stdio::null())
        .stdout(command::Stdio::piped())
        .stderr(command::Stdio::null())
        .kill_on_drop(true);
    let output = command.output().fuse();
    let timer = Timer::after(GIT_TIMEOUT).fuse();
    futures::pin_mut!(output, timer);
    let output = select! {
        output = output => output.ok()?,
        _ = timer => return None,
    };
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Writes `contents` readable by the user only, since it quotes their prompts.
fn write_private(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(contents.as_bytes())
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, contents)
    }
}

/// `state_dir()/handoffs`
pub fn handoffs_dir() -> PathBuf {
    warp_core::paths::state_dir().join("handoffs")
}
