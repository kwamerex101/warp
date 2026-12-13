//! The "Installed agents" section of the third-party CLI agents page: the local Claude Code,
//! Claude ACP adapter and Codex versions, their updates, and cleanup of old Claude Code versions.
//! Only used under `FeatureFlag::LocalOnlyNoAccount` on macOS.

mod probe;
mod render;
mod system;

use std::path::PathBuf;
use std::time::Duration;

use instant::Instant;
use warpui::clipboard::ClipboardContent;
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

pub use probe::{CleanupCandidate, CleanupReport, InstallSource, Version};
pub use render::{InstalledAgentsMouseStates, render_installed_agents};

use crate::terminal::local_shell::LocalShellState;

/// How long a check result is reused before opening the page checks again.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// Used when the bundle can't be found from the Codex executable's path.
const CHATGPT_BUNDLE_ID: &str = "com.openai.codex";

/// One locally installed piece of the agent backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    Claude,
    /// The ACP adapter Lazy Terminal runs Claude Code through.
    ClaudeAdapter,
    Codex,
}

impl Component {
    pub const ALL: [Component; 3] = [
        Component::Claude,
        Component::ClaudeAdapter,
        Component::Codex,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Component::Claude => "Claude Code",
            Component::ClaudeAdapter => "claude-agent-acp",
            Component::Codex => "Codex",
        }
    }

    fn program(self) -> &'static str {
        match self {
            Component::Claude => "claude",
            Component::ClaudeAdapter => "claude-agent-acp",
            Component::Codex => "codex",
        }
    }

    fn npm_package(self) -> &'static str {
        match self {
            Component::Claude => "@anthropic-ai/claude-code",
            Component::ClaudeAdapter => "@agentclientprotocol/claude-agent-acp",
            Component::Codex => "@openai/codex",
        }
    }

    /// The command that installs it, shown for the user to copy.
    pub fn install_command(self) -> &'static str {
        match self {
            Component::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
            Component::ClaudeAdapter => "npm i -g @agentclientprotocol/claude-agent-acp",
            Component::Codex => "npm i -g @openai/codex",
        }
    }
}

/// Whether `component`'s program resolves on `interactive_path`, or on the fallback `PATH` when
/// the interactive shell's isn't known.
pub fn is_installed(component: Component, interactive_path: Option<String>) -> bool {
    system::ProbeEnv::new(interactive_path)
        .resolve(component.program())
        .is_some()
}

/// The path of `program` on `interactive_path`, or on the fallback `PATH` when the interactive
/// shell's isn't known.
pub fn resolve_program(
    program: &str,
    interactive_path: Option<String>,
) -> Option<std::path::PathBuf> {
    system::ProbeEnv::new(interactive_path).resolve(program)
}

/// An argv-only command; `program` is looked up on the interactive shell's `PATH`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateCommand {
    pub program: &'static str,
    pub args: Vec<String>,
}

impl UpdateCommand {
    fn new(program: &'static str, args: &[&str]) -> Self {
        Self {
            program,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        }
    }

    fn npm_install_latest(component: Component) -> Self {
        Self::new(
            "npm",
            &["i", "-g", &format!("{}@latest", component.npm_package())],
        )
    }
}

/// How Warp updates `component` installed from `source`, or `None` when Warp can't.
pub fn update_command(component: Component, source: InstallSource) -> Option<UpdateCommand> {
    match (component, source) {
        (Component::Claude, InstallSource::ClaudeNative) => {
            Some(UpdateCommand::new("claude", &["update"]))
        }
        (Component::Claude | Component::Codex, InstallSource::Npm)
        | (Component::ClaudeAdapter, _) => Some(UpdateCommand::npm_install_latest(component)),
        (Component::Codex, InstallSource::Homebrew) => {
            Some(UpdateCommand::new("brew", &["upgrade", "codex"]))
        }
        (
            Component::Claude,
            InstallSource::Homebrew | InstallSource::ChatGptBundle | InstallSource::Other,
        )
        | (
            Component::Codex,
            InstallSource::ClaudeNative | InstallSource::ChatGptBundle | InstallSource::Other,
        ) => None,
    }
}

/// A failed command or request: a one-line message and the detail behind it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub message: String,
    pub detail: String,
}

impl Failure {
    fn new(message: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ComponentStatus {
    Checking,
    UpToDate,
    UpdateAvailable {
        latest: Version,
    },
    Updating,
    Updated {
        version: Version,
    },
    NotInstalled,
    /// Installed by something Warp doesn't update, such as the ChatGPT app.
    ExternallyManaged,
    Error(Failure),
}

/// What is known about one component.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentState {
    pub installed: Option<Version>,
    pub source: InstallSource,
    /// The executable's fully resolved path.
    pub location: Option<PathBuf>,
    pub status: ComponentStatus,
}

impl ComponentState {
    fn checking() -> Self {
        Self {
            installed: None,
            source: InstallSource::Other,
            location: None,
            status: ComponentStatus::Checking,
        }
    }

    fn not_installed() -> Self {
        Self {
            status: ComponentStatus::NotInstalled,
            ..Self::checking()
        }
    }
}

/// The status for an installed version given the registry's latest version.
pub fn resolve_status(installed: &Version, latest: Result<Version, Failure>) -> ComponentStatus {
    match latest {
        Ok(latest) if latest > *installed => ComponentStatus::UpdateAvailable { latest },
        Ok(_) => ComponentStatus::UpToDate,
        Err(failure) => ComponentStatus::Error(Failure::new(
            format!("Couldn't check for updates: {}", failure.message),
            failure.detail,
        )),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Muted,
    Positive,
    Accent,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusLabel {
    pub text: String,
    pub tone: StatusTone,
}

impl StatusLabel {
    fn new(text: impl Into<String>, tone: StatusTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

/// The status text shown next to a component's version.
pub fn status_label(state: &ComponentState) -> StatusLabel {
    match &state.status {
        ComponentStatus::Checking => StatusLabel::new("Checking…", StatusTone::Muted),
        ComponentStatus::UpToDate => StatusLabel::new("Up to date", StatusTone::Positive),
        ComponentStatus::UpdateAvailable { latest } => {
            let text = match &state.installed {
                Some(installed) => format!("{installed} → {latest}"),
                None => format!("→ {latest}"),
            };
            StatusLabel::new(text, StatusTone::Accent)
        }
        ComponentStatus::Updating => StatusLabel::new("Updating…", StatusTone::Muted),
        ComponentStatus::Updated { version } => {
            StatusLabel::new(format!("Updated to {version}"), StatusTone::Positive)
        }
        ComponentStatus::NotInstalled => StatusLabel::new("Not installed", StatusTone::Muted),
        ComponentStatus::ExternallyManaged => {
            let text = match state.source {
                InstallSource::ChatGptBundle => "Bundled with ChatGPT",
                InstallSource::Homebrew => "Installed with Homebrew",
                InstallSource::ClaudeNative | InstallSource::Npm | InstallSource::Other => {
                    "Update it with its installer"
                }
            };
            StatusLabel::new(text, StatusTone::Muted)
        }
        ComponentStatus::Error(failure) => {
            StatusLabel::new(failure.message.clone(), StatusTone::Error)
        }
    }
}

/// Old Claude Code versions and what cleanup is doing with them.
#[derive(Clone, Debug, PartialEq)]
pub enum CleanupState {
    Unknown,
    Idle(Vec<CleanupCandidate>),
    Confirming(Vec<CleanupCandidate>),
    Deleting,
    Finished(CleanupReport),
    Failed(String),
}

/// Shown once an update succeeds.
#[derive(Clone, Debug, PartialEq)]
pub struct RestartNotice {
    pub component: Component,
    pub version: Version,
    /// Whether an agent session started by this app was running when the update finished, so it
    /// still uses the old version.
    pub session_open: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CliAgentVersionsAction {
    CheckNow,
    Update(Component),
    OpenChatGpt,
    CopyInstallCommand(Component),
    StartCleanup,
    CancelCleanup,
    ConfirmCleanup,
    RestartNow,
}

/// The installed agents' versions, cached for the app run.
pub struct CliAgentVersionsModel {
    claude: ComponentState,
    adapter: ComponentState,
    codex: ComponentState,
    cleanup: CleanupState,
    restart: Option<RestartNotice>,
    checking: bool,
    last_checked: Option<Instant>,
}

impl Entity for CliAgentVersionsModel {
    type Event = ();
}

impl SingletonEntity for CliAgentVersionsModel {}

impl CliAgentVersionsModel {
    fn new() -> Self {
        Self {
            claude: ComponentState::checking(),
            adapter: ComponentState::checking(),
            codex: ComponentState::checking(),
            cleanup: CleanupState::Unknown,
            restart: None,
            checking: false,
            last_checked: None,
        }
    }

    /// Registers the model the first time it is needed.
    pub fn ensure_registered(ctx: &mut AppContext) {
        if !ctx.has_singleton_model::<Self>() {
            ctx.add_singleton_model(|_| Self::new());
        }
    }

    pub fn state(&self, component: Component) -> &ComponentState {
        match component {
            Component::Claude => &self.claude,
            Component::ClaudeAdapter => &self.adapter,
            Component::Codex => &self.codex,
        }
    }

    fn state_mut(&mut self, component: Component) -> &mut ComponentState {
        match component {
            Component::Claude => &mut self.claude,
            Component::ClaudeAdapter => &mut self.adapter,
            Component::Codex => &mut self.codex,
        }
    }

    pub fn cleanup(&self) -> &CleanupState {
        &self.cleanup
    }

    pub fn restart_notice(&self) -> Option<&RestartNotice> {
        self.restart.as_ref()
    }

    pub fn is_checking(&self) -> bool {
        self.checking
    }

    pub fn last_checked(&self) -> Option<Instant> {
        self.last_checked
    }

    fn is_updating(&self) -> bool {
        Component::ALL
            .iter()
            .any(|component| self.state(*component).status == ComponentStatus::Updating)
    }

    /// Checks versions unless a check ran in the last [`CHECK_INTERVAL`] or `force` is set.
    pub fn check(&mut self, force: bool, ctx: &mut ModelContext<Self>) {
        if self.checking || self.is_updating() || self.cleanup == CleanupState::Deleting {
            return;
        }
        if !force
            && self
                .last_checked
                .is_some_and(|checked| checked.elapsed() < CHECK_INTERVAL)
        {
            return;
        }
        self.checking = true;
        ctx.notify();
        let path = LocalShellState::interactive_path_env_var(ctx);
        ctx.spawn(
            async move { system::check_all(system::ProbeEnv::new(path.await)).await },
            |me, report, ctx| {
                me.checking = false;
                me.last_checked = Some(Instant::now());
                me.claude = report.claude;
                me.adapter = report.adapter;
                me.codex = report.codex;
                me.cleanup = report.cleanup;
                ctx.notify();
            },
        );
    }

    fn update(&mut self, component: Component, ctx: &mut ModelContext<Self>) {
        if self.checking || self.is_updating() {
            return;
        }
        let state = self.state(component);
        let ComponentStatus::UpdateAvailable { .. } = state.status else {
            return;
        };
        let Some(command) = update_command(component, state.source) else {
            return;
        };
        let previous = state.installed.clone();
        self.state_mut(component).status = ComponentStatus::Updating;
        ctx.notify();
        let path = LocalShellState::interactive_path_env_var(ctx);
        ctx.spawn(
            async move {
                let env = system::ProbeEnv::new(path.await);
                system::run_update(component, command, previous, &env).await
            },
            move |me, outcome, ctx| {
                if let ComponentStatus::Updated { version } = &outcome.state.status {
                    let session_open = outcome.agent_session_open
                        || me
                            .restart
                            .as_ref()
                            .is_some_and(|notice| notice.session_open);
                    me.restart = Some(RestartNotice {
                        component,
                        version: version.clone(),
                        session_open,
                    });
                }
                *me.state_mut(component) = outcome.state;
                if let Some(cleanup) = outcome.cleanup {
                    me.cleanup = cleanup;
                }
                ctx.notify();
            },
        );
    }

    fn start_cleanup(&mut self, ctx: &mut ModelContext<Self>) {
        if let CleanupState::Idle(candidates) = &self.cleanup {
            self.cleanup = CleanupState::Confirming(candidates.clone());
            ctx.notify();
        }
    }

    fn cancel_cleanup(&mut self, ctx: &mut ModelContext<Self>) {
        if let CleanupState::Confirming(candidates) = &self.cleanup {
            self.cleanup = CleanupState::Idle(candidates.clone());
            ctx.notify();
        }
    }

    fn confirm_cleanup(&mut self, ctx: &mut ModelContext<Self>) {
        let CleanupState::Confirming(candidates) =
            std::mem::replace(&mut self.cleanup, CleanupState::Deleting)
        else {
            return;
        };
        ctx.notify();
        let path = LocalShellState::interactive_path_env_var(ctx);
        ctx.spawn(
            async move {
                let env = system::ProbeEnv::new(path.await);
                system::delete_old_versions(&candidates, &env)
            },
            |me, cleanup, ctx| {
                me.cleanup = cleanup;
                ctx.notify();
            },
        );
    }

    fn open_chatgpt(&mut self, ctx: &mut ModelContext<Self>) {
        let bundle = self
            .codex
            .location
            .as_deref()
            .and_then(probe::outermost_app_bundle);
        ctx.spawn(
            system::open_app(bundle, CHATGPT_BUNDLE_ID),
            |me, result, ctx| {
                if let Err(failure) = result {
                    me.codex.status = ComponentStatus::Error(failure);
                    ctx.notify();
                }
            },
        );
    }
}

/// Runs a section action. `RestartNow` quits the app.
pub fn handle_action(action: &CliAgentVersionsAction, ctx: &mut AppContext) {
    let model = CliAgentVersionsModel::handle(ctx);
    match action {
        CliAgentVersionsAction::CheckNow => model.update(ctx, |me, ctx| me.check(true, ctx)),
        CliAgentVersionsAction::Update(component) => {
            model.update(ctx, |me, ctx| me.update(*component, ctx))
        }
        CliAgentVersionsAction::OpenChatGpt => model.update(ctx, |me, ctx| me.open_chatgpt(ctx)),
        CliAgentVersionsAction::CopyInstallCommand(component) => ctx.clipboard().write(
            ClipboardContent::plain_text(component.install_command().to_owned()),
        ),
        CliAgentVersionsAction::StartCleanup => model.update(ctx, |me, ctx| me.start_cleanup(ctx)),
        CliAgentVersionsAction::CancelCleanup => {
            model.update(ctx, |me, ctx| me.cancel_cleanup(ctx))
        }
        CliAgentVersionsAction::ConfirmCleanup => {
            model.update(ctx, |me, ctx| me.confirm_cleanup(ctx))
        }
        CliAgentVersionsAction::RestartNow => crate::autoupdate::relaunch(ctx),
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
