//! Runs the version probes, updates and cleanup against this machine. Everything here runs on a
//! background thread.

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use command::r#async::Command;
use futures::{FutureExt as _, select};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use warp_util::path::resolve_executable_in_path;
use warpui::r#async::Timer;

use super::probe::{
    InstallSource, ProcessInfo, ProtectedFiles, Version, delete_candidates, detect_install_source,
    has_agent_session, npm_global_version, parse_release_version, parse_version_output,
    registry_latest_version, release_channel, scan_cleanup_candidates, tail_lines,
};
use super::{
    CleanupCandidate, CleanupState, Component, ComponentState, ComponentStatus, Failure,
    UpdateCommand, resolve_status, update_command,
};

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const ERROR_DETAIL_LINES: usize = 20;
const NPM_REGISTRY: &str = "https://registry.npmjs.org";
/// Where Claude Code's native installer reads release versions, one file per channel.
const CLAUDE_RELEASES: &str = "https://downloads.claude.ai/claude-code-releases";

/// Where to look for the agents.
pub struct ProbeEnv {
    /// The `PATH` to resolve and run programs with.
    path: String,
    home: Option<PathBuf>,
}

impl ProbeEnv {
    /// Uses the interactive shell's `PATH` when there is one. A Dock-launched app's own `PATH`
    /// lacks the usual install folders, so the fallback adds them.
    pub fn new(interactive_path: Option<String>) -> Self {
        let home = dirs::home_dir();
        let path = interactive_path.unwrap_or_else(|| {
            let mut entries: Vec<String> = std::env::var("PATH")
                .ok()
                .map(|path| path.split(':').map(str::to_owned).collect())
                .unwrap_or_default();
            if let Some(home) = &home {
                entries.push(home.join(".local/bin").to_string_lossy().into_owned());
            }
            entries.extend(["/opt/homebrew/bin".to_owned(), "/usr/local/bin".to_owned()]);
            entries.join(":")
        });
        Self { path, home }
    }

    fn resolve(&self, program: &str) -> Option<PathBuf> {
        resolve_executable_in_path(program, OsStr::new(&self.path)).map(|path| path.into_owned())
    }

    fn claude_versions_dir(&self) -> Option<PathBuf> {
        self.home
            .as_ref()
            .map(|home| home.join(".local/share/claude/versions"))
    }

    fn claude_link(&self) -> Option<PathBuf> {
        self.home
            .as_ref()
            .map(|home| home.join(".local/bin/claude"))
    }
}

pub struct CheckReport {
    pub claude: ComponentState,
    pub adapter: ComponentState,
    pub codex: ComponentState,
    pub cleanup: CleanupState,
}

pub async fn check_all(env: ProbeEnv) -> CheckReport {
    let client = registry_client();
    let (claude, adapter, codex) = futures::join!(
        probe_cli(Component::Claude, &env, &client),
        probe_adapter(&env, &client),
        probe_cli(Component::Codex, &env, &client),
    );
    let cleanup = scan_old_versions(&env, &running_processes());
    CheckReport {
        claude,
        adapter,
        codex,
        cleanup,
    }
}

pub struct UpdateOutcome {
    pub state: ComponentState,
    pub agent_session_open: bool,
    /// A fresh cleanup scan, after a Claude Code update made the old version a candidate.
    pub cleanup: Option<CleanupState>,
}

/// Runs `command`, then probes `component` again. The update counts only if the installed version
/// changed.
pub async fn run_update(
    component: Component,
    command: UpdateCommand,
    previous: Option<Version>,
    env: &ProbeEnv,
) -> UpdateOutcome {
    let failed = |failure| UpdateOutcome {
        state: ComponentState {
            status: ComponentStatus::Error(failure),
            installed: previous.clone(),
            ..ComponentState::checking()
        },
        agent_session_open: false,
        cleanup: None,
    };
    let Some(program) = env.resolve(command.program) else {
        return failed(Failure::new(
            format!("{} not found on PATH", command.program),
            env.path.clone(),
        ));
    };
    let args: Vec<&str> = command.args.iter().map(String::as_str).collect();
    let display = format!("{} {}", command.program, args.join(" "));
    let output = match run(&program, &args, env, UPDATE_TIMEOUT).await {
        Ok(output) => output,
        Err(failure) => return failed(failure),
    };
    if let Err(failure) = require_success(&display, &output) {
        return failed(failure);
    }

    let client = registry_client();
    let mut state = match component {
        Component::Claude | Component::Codex => probe_cli(component, env, &client).await,
        Component::ClaudeAdapter => probe_adapter(env, &client).await,
    };
    match (&state.installed, &previous) {
        (Some(installed), Some(previous)) if installed > previous => {
            state.status = ComponentStatus::Updated {
                version: installed.clone(),
            };
        }
        (Some(installed), None) => {
            state.status = ComponentStatus::Updated {
                version: installed.clone(),
            };
        }
        (Some(installed), Some(_)) => {
            state.status = ComponentStatus::Error(Failure::new(
                format!("{display} finished, but {installed} is still installed"),
                tail_lines(&String::from_utf8_lossy(&output.stdout), ERROR_DETAIL_LINES),
            ));
        }
        (None, _) => {}
    }
    let processes = running_processes();
    let agent_session_open = env
        .claude_versions_dir()
        .is_some_and(|dir| has_agent_session(&processes, std::process::id(), &dir));
    let cleanup =
        matches!(component, Component::Claude).then(|| scan_old_versions(env, &processes));
    UpdateOutcome {
        state,
        agent_session_open,
        cleanup,
    }
}

/// Deletes `candidates` after re-checking each against the current version and the running
/// processes, then scans again.
pub fn delete_old_versions(candidates: &[CleanupCandidate], env: &ProbeEnv) -> CleanupState {
    let Some(dir) = env.claude_versions_dir() else {
        return CleanupState::Failed("No home folder".to_owned());
    };
    let processes = running_processes();
    let report = delete_candidates(&dir, candidates, &protected_versions(env, &processes));
    for skipped in &report.skipped {
        log::info!("Kept old Claude Code version {skipped}");
    }
    CleanupState::Finished(report)
}

/// Opens a macOS app by bundle id.
/// Opens the app at `bundle` when given, otherwise the app with `bundle_id`.
pub async fn open_app(bundle: Option<PathBuf>, bundle_id: &'static str) -> Result<(), Failure> {
    let mut command = Command::new("/usr/bin/open");
    match &bundle {
        Some(bundle) => command.arg(bundle),
        None => command.args(["-b", bundle_id]),
    };
    let output = command
        .output()
        .await
        .map_err(|error| Failure::new("Couldn't open ChatGPT", error.to_string()))?;
    require_success("open ChatGPT", &output).map(|_| ())
}

fn scan_old_versions(env: &ProbeEnv, processes: &[ProcessInfo]) -> CleanupState {
    let Some(dir) = env.claude_versions_dir() else {
        return CleanupState::Idle(Vec::new());
    };
    match scan_cleanup_candidates(&dir, &protected_versions(env, processes)) {
        Ok(candidates) => CleanupState::Idle(candidates),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            CleanupState::Idle(Vec::new())
        }
        Err(error) => CleanupState::Failed(format!("Couldn't read {}: {error}", dir.display())),
    }
}

/// The current Claude Code version (through the `~/.local/bin` link and `PATH`) and every
/// version-named executable a process is running.
fn protected_versions(env: &ProbeEnv, processes: &[ProcessInfo]) -> ProtectedFiles {
    let current = [env.claude_link(), env.resolve("claude")];
    let running = processes
        .iter()
        .filter_map(|process| process.exe.as_deref())
        .filter(|exe| {
            exe.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| Version::parse(name).is_some())
        });
    ProtectedFiles::from_paths(
        current
            .iter()
            .flatten()
            .map(PathBuf::as_path)
            .chain(running),
    )
}

fn running_processes() -> Vec<ProcessInfo> {
    let mut system = System::new();
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .without_tasks()
            .with_exe(UpdateKind::Always)
            .with_cmd(UpdateKind::Always),
    );
    system
        .processes()
        .values()
        .map(|process| ProcessInfo {
            pid: process.pid().as_u32(),
            parent: process.parent().map(|parent| parent.as_u32()),
            exe: process.exe().map(Path::to_path_buf),
            cmd: process
                .cmd()
                .iter()
                .take(2)
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect(),
        })
        .collect()
}

async fn probe_cli(
    component: Component,
    env: &ProbeEnv,
    client: &Result<http_client::Client, Failure>,
) -> ComponentState {
    let Some(program) = env.resolve(component.program()) else {
        return ComponentState::not_installed();
    };
    let location = fs::canonicalize(&program).unwrap_or_else(|_| program.clone());
    let source = detect_install_source(&location);
    let base = ComponentState {
        installed: None,
        source,
        location: Some(location),
        status: ComponentStatus::Checking,
    };
    let display = format!("{} --version", component.program());
    let version = match run(&program, &["--version"], env, PROBE_TIMEOUT).await {
        Ok(output) => require_success(&display, &output).and_then(|stdout| {
            parse_version_output(&stdout)
                .ok_or_else(|| Failure::new(format!("Unexpected {display} output"), stdout.clone()))
        }),
        Err(failure) => Err(failure),
    };
    let installed = match version {
        Ok(version) => version,
        Err(failure) => {
            return ComponentState {
                status: ComponentStatus::Error(failure),
                ..base
            };
        }
    };
    let status = if update_command(component, source).is_some() {
        let latest = match (component, source) {
            (Component::Claude, InstallSource::ClaudeNative) => {
                fetch_claude_release(client, env).await
            }
            _ => fetch_latest(client, component.npm_package()).await,
        };
        resolve_status(&installed, latest)
    } else {
        ComponentStatus::ExternallyManaged
    };
    ComponentState {
        installed: Some(installed),
        status,
        ..base
    }
}

async fn probe_adapter(
    env: &ProbeEnv,
    client: &Result<http_client::Client, Failure>,
) -> ComponentState {
    let component = Component::ClaudeAdapter;
    let location = env
        .resolve(component.program())
        .map(|program| fs::canonicalize(&program).unwrap_or(program));
    let Some(npm) = env.resolve("npm") else {
        return match location {
            Some(location) => ComponentState {
                location: Some(location),
                status: ComponentStatus::Error(Failure::new(
                    "npm not found on PATH",
                    env.path.clone(),
                )),
                ..ComponentState::checking()
            },
            None => ComponentState::not_installed(),
        };
    };
    let base = ComponentState {
        location,
        source: InstallSource::Npm,
        ..ComponentState::checking()
    };
    let args = ["ls", "-g", "--depth=0", "--json"];
    // `npm ls` exits non-zero for unrelated problems in the global tree but still prints the list.
    let installed = match run(&npm, &args, env, PROBE_TIMEOUT).await {
        Ok(output) => npm_global_version(
            &String::from_utf8_lossy(&output.stdout),
            component.npm_package(),
        )
        .map_err(|error| {
            Failure::new(
                "Couldn't read npm's package list",
                format!(
                    "{error}\n{}",
                    tail_lines(&String::from_utf8_lossy(&output.stderr), ERROR_DETAIL_LINES)
                ),
            )
        }),
        Err(failure) => Err(failure),
    };
    let installed = match installed {
        Ok(Some(installed)) => installed,
        Ok(None) => return ComponentState::not_installed(),
        Err(failure) => {
            return ComponentState {
                status: ComponentStatus::Error(failure),
                ..base
            };
        }
    };
    let status = resolve_status(
        &installed,
        fetch_latest(client, component.npm_package()).await,
    );
    ComponentState {
        installed: Some(installed),
        status,
        ..base
    }
}

/// A client for the public npm registry. It sends no Warp headers to other origins and ignores
/// proxies.
fn registry_client() -> Result<http_client::Client, Failure> {
    http_client::Client::from_client_builder(
        reqwest::Client::builder().no_proxy().timeout(PROBE_TIMEOUT),
    )
    .map_err(|error| Failure::new("Couldn't create an HTTP client", error.to_string()))
}

async fn fetch_latest(
    client: &Result<http_client::Client, Failure>,
    package: &str,
) -> Result<Version, Failure> {
    let body = fetch_text(
        client,
        &format!("{NPM_REGISTRY}/{package}/latest"),
        "the npm registry",
    )
    .await?;
    registry_latest_version(&body)
        .map_err(|error| Failure::new("the npm registry answered oddly", error))
}

/// The newest native Claude Code release on the channel the user's Claude settings select.
async fn fetch_claude_release(
    client: &Result<http_client::Client, Failure>,
    env: &ProbeEnv,
) -> Result<Version, Failure> {
    let configs: Vec<String> = env
        .home
        .as_ref()
        .map(|home| {
            [
                home.join(".claude/settings.json"),
                home.join(".claude.json"),
            ]
            .iter()
            .filter_map(|path| fs::read_to_string(path).ok())
            .collect()
        })
        .unwrap_or_default();
    let channel = release_channel(configs.iter().map(String::as_str));
    let url = format!("{CLAUDE_RELEASES}/{}", channel.file_name());
    let body = fetch_text(client, &url, "Claude's release server").await?;
    parse_release_version(&body)
        .map_err(|error| Failure::new("Claude's release server answered oddly", error))
}

async fn fetch_text(
    client: &Result<http_client::Client, Failure>,
    url: &str,
    server: &str,
) -> Result<String, Failure> {
    let client = client.as_ref().map_err(Clone::clone)?;
    let request_failed = |error: &dyn std::fmt::Display| {
        Failure::new(format!("{server} is unreachable"), error.to_string())
    };
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|error| request_failed(&error))?
        .error_for_status()
        .map_err(|error| request_failed(&error))?;
    response
        .text()
        .await
        .map_err(|error| request_failed(&error))
}

/// Runs `program` with `args` and the probe `PATH`, killing it after `timeout`.
async fn run(
    program: &Path,
    args: &[&str],
    env: &ProbeEnv,
    timeout: Duration,
) -> Result<Output, Failure> {
    let name = program
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut command = Command::new(program);
    command
        .args(args)
        .env("PATH", &env.path)
        .stdin(command::Stdio::null())
        .stdout(command::Stdio::piped())
        .stderr(command::Stdio::piped())
        .kill_on_drop(true);
    let output = command.output().fuse();
    let timer = Timer::after(timeout).fuse();
    futures::pin_mut!(output, timer);
    select! {
        output = output => output.map_err(|error| {
            Failure::new(format!("Couldn't run {name}"), error.to_string())
        }),
        _ = timer => Err(Failure::new(
            format!("{name} {} timed out", args.join(" ")),
            format!("No result after {} s", timeout.as_secs()),
        )),
    }
}

/// The command's stdout, or a failure with the end of its stderr.
fn require_success(display: &str, output: &Output) -> Result<String, Failure> {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    if output.status.success() {
        return Ok(stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let detail = tail_lines(
        if stderr.trim().is_empty() {
            &stdout
        } else {
            &stderr
        },
        ERROR_DETAIL_LINES,
    );
    let last_line = detail.lines().last().unwrap_or_default();
    let status = output
        .status
        .code()
        .map_or_else(|| "a signal".to_owned(), |code| format!("exit {code}"));
    let message = if last_line.is_empty() {
        format!("{display} failed ({status})")
    } else {
        format!("{display} failed ({status}): {last_line}")
    };
    Err(Failure::new(message, detail))
}
