//! One-shot text completions on the user's local Claude Code or Codex CLI, using its smallest
//! model. Personal `LocalOnlyNoAccount` builds have no Warp AI server, so small AI features
//! (next-command hints, command search, commit messages) run here instead.
//!
//! A run has no tools and saves no session, and the prompt goes on stdin, never argv.

mod parse;
mod prompt;
pub mod prompt_history;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::Duration;

use async_lock::Semaphore;
use futures::future::{AbortHandle, Abortable, BoxFuture};
use parking_lot::Mutex;
use warp_features::FeatureFlag;
use warpui::r#async::{FutureExt as _, Timer};
use warpui::{AppContext, Entity, ModelContext, SingletonEntity};

pub use parse::{
    parse_command_suggestions, pr_title, prompt_completion, single_command_line, text_answer,
};
pub use prompt::{
    NextCommandPromptContext, code_review_prompt, command_search_prompt, next_command_prompt,
    prompt_completion_prompt,
};

use crate::settings::AISettings;
use crate::settings::ai::LocalAgentBackend;

/// How long a completion may take before it is dropped.
const COMPLETION_TIMEOUT: Duration = Duration::from_secs(15);
/// Code-review copy is longer and its prompt carries a diff.
const CODE_REVIEW_TIMEOUT: Duration = Duration::from_secs(30);
/// Command search runs per keystroke, so a query waits this long for the next one first.
const COMMAND_SEARCH_DEBOUNCE: Duration = Duration::from_millis(400);
/// On top of the input's own 250 ms, so a prompt completion waits for ~700 ms without typing.
const PROMPT_COMPLETION_DEBOUNCE: Duration = Duration::from_millis(450);
const MAX_IN_FLIGHT: usize = 2;
const STDERR_TAIL_LINES: usize = 5;

/// A feature the helper serves. A newer request for a feature cancels the older one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalHelperFeature {
    NextCommand,
    CommandSearch,
    /// Ghost text for an agent prompt being typed.
    PromptCompletion,
    CommitMessage,
    PrTitle,
    PrDescription,
}

impl LocalHelperFeature {
    fn timeout(self) -> Duration {
        match self {
            Self::NextCommand | Self::CommandSearch | Self::PromptCompletion => COMPLETION_TIMEOUT,
            Self::CommitMessage | Self::PrTitle | Self::PrDescription => CODE_REVIEW_TIMEOUT,
        }
    }

    fn debounce(self) -> Option<Duration> {
        match self {
            Self::CommandSearch => Some(COMMAND_SEARCH_DEBOUNCE),
            Self::PromptCompletion => Some(PROMPT_COMPLETION_DEBOUNCE),
            Self::NextCommand | Self::CommitMessage | Self::PrTitle | Self::PrDescription => None,
        }
    }
}

/// The local CLI a completion runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalHelperCli {
    Claude,
    Codex,
}

impl LocalHelperCli {
    pub fn for_backend(backend: LocalAgentBackend) -> Self {
        match backend {
            LocalAgentBackend::Claude => Self::Claude,
            LocalAgentBackend::Codex => Self::Codex,
        }
    }

    pub fn backend(self) -> LocalAgentBackend {
        match self {
            Self::Claude => LocalAgentBackend::Claude,
            Self::Codex => LocalAgentBackend::Codex,
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Claude => Self::Codex,
            Self::Codex => Self::Claude,
        }
    }

    pub fn program_name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }

    pub fn model(self) -> &'static str {
        match self {
            Self::Claude => "claude-haiku-5-5",
            Self::Codex => "gpt-6-luna",
        }
    }

    pub fn model_display_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude Haiku 5.5",
            Self::Codex => "GPT-6-Luna",
        }
    }

    /// The subscription a run is billed to.
    pub fn subscription_name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
        }
    }

    /// Who receives the prompt.
    pub fn vendor_name(self) -> &'static str {
        match self {
            Self::Claude => "Anthropic",
            Self::Codex => "OpenAI",
        }
    }

    /// The arguments for one run that reads its prompt from stdin.
    ///
    /// Hooks are off because they add seconds to every run and some record prompts. Claude's
    /// `--bare` would also skip them, but it stops reading the subscription's OAuth login.
    pub fn args(self, working_dir: &Path) -> Vec<OsString> {
        let args: &[&str] = match self {
            Self::Claude => &[
                "-p",
                "--model",
                self.model(),
                "--tools",
                "",
                "--no-session-persistence",
                "--output-format",
                "text",
                "--setting-sources",
                "user",
                "--settings",
                r#"{"disableAllHooks":true}"#,
                "--strict-mcp-config",
                "--effort",
                "low",
            ],
            Self::Codex => &[
                "exec",
                "-m",
                self.model(),
                "--sandbox",
                "read-only",
                "--skip-git-repo-check",
                "--ephemeral",
                "--disable",
                "hooks",
                "-c",
                r#"model_reasoning_effort="low""#,
                "-c",
                r#"approval_policy="never""#,
            ],
        };
        let mut args: Vec<OsString> = args.iter().map(OsString::from).collect();
        if self == Self::Codex {
            args.extend(["-C".into(), working_dir.into(), "-".into()]);
        }
        args
    }
}

/// The CLI to run: the one the agent backend names, or the other one when it isn't installed.
pub fn select_cli(
    preferred: LocalHelperCli,
    is_installed: impl Fn(LocalHelperCli) -> bool,
) -> Option<LocalHelperCli> {
    [preferred, preferred.other()]
        .into_iter()
        .find(|cli| is_installed(*cli))
}

/// Whether prompt ghost text may come from past prompts and the helper: only without the Warp
/// AI server, with AI and the user's natural-language autosuggestions toggle on.
pub fn is_prompt_autosuggestions_available(
    local_only_build: bool,
    any_ai_enabled: bool,
    autosuggestions_enabled: bool,
) -> bool {
    local_only_build && any_ai_enabled && autosuggestions_enabled
}

/// Whether a feature may run on the helper. `feature_enabled` is the user's own toggle for that
/// feature.
pub fn is_helper_available(
    local_only_build: bool,
    helper_enabled: bool,
    cli_found: bool,
    feature_enabled: bool,
) -> bool {
    local_only_build && helper_enabled && cli_found && feature_enabled
}

#[derive(Debug, thiserror::Error)]
pub enum LocalHelperError {
    #[error("superseded by a newer request")]
    Superseded,
    #[error("timed out after {0:?}")]
    TimedOut(Duration),
    #[error("could not start {program}: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("could not read the CLI's output: {0}")]
    Io(#[from] std::io::Error),
    #[error("exited with {status}: {stderr}")]
    Failed { status: ExitStatus, stderr: String },
    #[error("returned no text")]
    EmptyOutput,
    #[error("returned an unusable answer")]
    UnusableOutput,
    #[cfg(target_family = "wasm")]
    #[error("local CLIs cannot run on this platform")]
    Unsupported,
}

/// The installed CLIs, found once on the interactive shell's `PATH`.
#[derive(Clone, Debug, Default)]
struct InstalledClis {
    claude: Option<PathBuf>,
    codex: Option<PathBuf>,
    path_env: Option<String>,
}

impl InstalledClis {
    fn program(&self, cli: LocalHelperCli) -> Option<&PathBuf> {
        match cli {
            LocalHelperCli::Claude => self.claude.as_ref(),
            LocalHelperCli::Codex => self.codex.as_ref(),
        }
    }
}

/// State every runner shares: the in-flight cap and each feature's latest request.
struct SharedState {
    slots: Semaphore,
    latest: Mutex<HashMap<LocalHelperFeature, AbortHandle>>,
}

/// Finds the local CLIs and hands out runners. Registered only in `LocalOnlyNoAccount` builds.
pub struct LocalAIHelper {
    /// `None` until the first lookup finishes.
    installed: Option<InstalledClis>,
    shared: Arc<SharedState>,
}

impl Entity for LocalAIHelper {
    type Event = ();
}

impl SingletonEntity for LocalAIHelper {}

impl LocalAIHelper {
    pub fn new(ctx: &mut ModelContext<Self>) -> Self {
        let mut helper = Self {
            installed: None,
            shared: Arc::new(SharedState {
                slots: Semaphore::new(MAX_IN_FLIGHT),
                latest: Mutex::new(HashMap::new()),
            }),
        };
        helper.detect(ctx);
        helper
    }

    /// Looks for the CLIs again, for when one was installed or removed since the last lookup.
    pub fn detect(&mut self, ctx: &mut ModelContext<Self>) {
        let path_future = interactive_path_env(ctx);
        ctx.spawn(
            async move {
                let path_env = path_future.await;
                find_installed_clis(path_env)
            },
            |me, installed, ctx| {
                log::debug!(
                    "Local AI helper CLIs: claude={:?} codex={:?}",
                    installed.claude,
                    installed.codex
                );
                me.installed = Some(installed);
                ctx.notify();
            },
        );
    }

    /// The CLI that serves `backend`, if one is installed.
    pub fn cli_for(&self, backend: LocalAgentBackend) -> Option<LocalHelperCli> {
        let installed = self.installed.as_ref()?;
        select_cli(LocalHelperCli::for_backend(backend), |cli| {
            installed.program(cli).is_some()
        })
    }

    /// [`Self::cli_for`] on the registered helper, or `None` when there is none.
    pub fn installed_cli(backend: LocalAgentBackend, app: &AppContext) -> Option<LocalHelperCli> {
        if !app.has_singleton_model::<Self>() {
            return None;
        }
        Self::as_ref(app).cli_for(backend)
    }

    /// A runner for `feature`, when the helper may serve it.
    pub fn runner_for(feature: LocalHelperFeature, app: &AppContext) -> Option<LocalHelperRunner> {
        let settings = AISettings::as_ref(app);
        if !settings.is_local_ai_helper_available(feature, app) {
            return None;
        }
        let helper = Self::as_ref(app);
        let installed = helper.installed.as_ref()?;
        let cli = helper.cli_for(settings.local_agent_backend())?;
        Some(LocalHelperRunner {
            cli,
            program: installed.program(cli)?.clone(),
            path_env: installed.path_env.clone(),
            shared: helper.shared.clone(),
        })
    }
}

/// Runs completions on one local CLI.
#[derive(Clone)]
pub struct LocalHelperRunner {
    cli: LocalHelperCli,
    program: PathBuf,
    path_env: Option<String>,
    shared: Arc<SharedState>,
}

impl LocalHelperRunner {
    /// Sends `prompt` and returns the CLI's trimmed answer. Starting another completion for the
    /// same `feature` ends this one with [`LocalHelperError::Superseded`], killing its process.
    pub async fn complete(
        &self,
        feature: LocalHelperFeature,
        prompt: String,
    ) -> Result<String, LocalHelperError> {
        let (abort_handle, registration) = AbortHandle::new_pair();
        if let Some(previous) = self.shared.latest.lock().insert(feature, abort_handle) {
            previous.abort();
        }
        let run = async {
            if let Some(delay) = feature.debounce() {
                Timer::after(delay).await;
            }
            let timeout = feature.timeout();
            async {
                let _slot = self.shared.slots.acquire().await;
                run_cli(self.cli, &self.program, self.path_env.as_deref(), &prompt).await
            }
            .with_timeout(timeout)
            .await
            .unwrap_or(Err(LocalHelperError::TimedOut(timeout)))
        };
        Abortable::new(run, registration)
            .await
            .unwrap_or(Err(LocalHelperError::Superseded))
    }
}

fn interactive_path_env(
    ctx: &mut ModelContext<LocalAIHelper>,
) -> BoxFuture<'static, Option<String>> {
    #[cfg(feature = "local_tty")]
    {
        crate::terminal::local_shell::LocalShellState::interactive_path_env_var(ctx)
    }
    #[cfg(not(feature = "local_tty"))]
    {
        let _ = ctx;
        futures::FutureExt::boxed(futures::future::ready(None))
    }
}

#[cfg(not(target_family = "wasm"))]
fn find_installed_clis(path_env: Option<String>) -> InstalledClis {
    InstalledClis {
        claude: find_cli(LocalHelperCli::Claude, path_env.as_deref()),
        codex: find_cli(LocalHelperCli::Codex, path_env.as_deref()),
        path_env,
    }
}

#[cfg(target_family = "wasm")]
fn find_installed_clis(path_env: Option<String>) -> InstalledClis {
    InstalledClis {
        path_env,
        ..Default::default()
    }
}

/// Looks on the interactive shell's `PATH`, then the app's own, then where installers put the
/// CLIs, since an app launched from the Dock has a minimal `PATH`.
#[cfg(not(target_family = "wasm"))]
fn find_cli(cli: LocalHelperCli, path_env: Option<&str>) -> Option<PathBuf> {
    use std::borrow::Cow;
    use std::ffi::OsStr;

    use warp_util::path::{
        file_exists_and_is_executable, resolve_executable, resolve_executable_in_path,
    };

    let name = cli.program_name();
    path_env
        .and_then(|path| resolve_executable_in_path(name, OsStr::new(path)))
        .or_else(|| resolve_executable(name))
        .map(Cow::into_owned)
        .or_else(|| {
            let home_install = dirs::home_dir().map(|home| home.join(".local/bin").join(name));
            home_install
                .into_iter()
                .chain(
                    ["/opt/homebrew/bin", "/usr/local/bin"]
                        .into_iter()
                        .map(|dir| Path::new(dir).join(name)),
                )
                .find(|candidate| file_exists_and_is_executable(candidate))
        })
}

#[cfg(not(target_family = "wasm"))]
async fn run_cli(
    cli: LocalHelperCli,
    program: &Path,
    path_env: Option<&str>,
    prompt: &str,
) -> Result<String, LocalHelperError> {
    use command::Stdio;
    use command::r#async::Command;
    use futures::AsyncWriteExt as _;

    let working_dir = std::env::temp_dir();
    let mut command = Command::new(program);
    command
        .args(cli.args(&working_dir))
        .current_dir(&working_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = path_env {
        command.env("PATH", path);
    }
    let mut child = command.spawn().map_err(|source| LocalHelperError::Spawn {
        program: program.display().to_string(),
        source,
    })?;
    let stdin = child.stdin.take();
    let write_prompt = async move {
        let Some(mut stdin) = stdin else {
            return Ok(());
        };
        stdin.write_all(prompt.as_bytes()).await?;
        stdin.close().await
    };
    // Written while the output is read, so a large prompt can't fill the pipe and stall both.
    let (written, output) = futures::join!(write_prompt, child.output());
    let output = output?;
    if !output.status.success() {
        return Err(LocalHelperError::Failed {
            status: output.status,
            stderr: stderr_tail(&output.stderr),
        });
    }
    // The CLI may exit before reading all of stdin; its exit status is what counts.
    if let Err(error) = written {
        log::debug!("Local AI helper could not write the whole prompt: {error}");
    }
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if text.is_empty() {
        return Err(LocalHelperError::EmptyOutput);
    }
    Ok(text)
}

#[cfg(target_family = "wasm")]
async fn run_cli(
    _cli: LocalHelperCli,
    _program: &Path,
    _path_env: Option<&str>,
    _prompt: &str,
) -> Result<String, LocalHelperError> {
    Err(LocalHelperError::Unsupported)
}

#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn stderr_tail(stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    lines[lines.len().saturating_sub(STDERR_TAIL_LINES)..].join("\n")
}

/// Registers the helper in builds without the Warp AI server.
pub fn init(app: &mut AppContext) {
    if FeatureFlag::LocalOnlyNoAccount.is_enabled() {
        app.add_singleton_model(LocalAIHelper::new);
    }
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
