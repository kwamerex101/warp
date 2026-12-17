//! Adds and removes an MCP server in Claude Code's and Codex's settings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use command::r#async::Command;
use futures::{FutureExt as _, select};
use toml_edit::{DocumentMut, Item, Table, value};
use warpui::r#async::Timer;

use crate::settings_view::cli_agent_versions::resolve_program;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
const CLAUDE_NAME: &str = "Claude Code";
const CODEX_NAME: &str = "Codex";
const BACKUP_FILE_NAME: &str = "config.toml.bak-warposs";

/// An MCP server to register: the command an agent runs to start it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerSpec {
    pub name: &'static str,
    pub command: String,
    pub args: Vec<String>,
}

pub fn browser_spec() -> McpServerSpec {
    McpServerSpec {
        name: "warposs-browser",
        command: "npx".to_owned(),
        args: mcp_args(),
    }
}

pub fn mcp_args() -> Vec<String> {
    vec![
        "-y".to_owned(),
        "chrome-devtools-mcp@1.16.0".to_owned(),
        "--browser-url=http://127.0.0.1:9339".to_owned(),
    ]
}

/// `None` means the agent's CLI is not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentStatus {
    pub claude: Option<bool>,
    pub codex: Option<bool>,
}

fn parse_config(existing: &str) -> Result<DocumentMut, String> {
    existing
        .parse::<DocumentMut>()
        .map_err(|error| format!("Couldn't parse Codex config: {error}"))
}

/// Adds or updates `[mcp_servers.<name>]`, leaving the rest of the file as written.
pub fn codex_config_with_server(existing: &str, spec: &McpServerSpec) -> Result<String, String> {
    let mut doc = parse_config(existing)?;
    let servers = match doc
        .entry("mcp_servers")
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        })
        .as_table_mut()
    {
        Some(servers) => servers,
        None => return Err("Codex config has an mcp_servers entry that isn't a table".to_owned()),
    };
    let server = match servers
        .entry(spec.name)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_mut()
    {
        Some(server) => server,
        None => {
            return Err(format!(
                "Codex config has a {} entry that isn't a table",
                spec.name
            ));
        }
    };
    server["command"] = value(spec.command.as_str());
    server["args"] = value(
        spec.args
            .iter()
            .map(String::as_str)
            .collect::<toml_edit::Array>(),
    );
    Ok(doc.to_string())
}

/// Removes only `[mcp_servers.<name>]`.
pub fn codex_config_without_server(existing: &str, spec: &McpServerSpec) -> Result<String, String> {
    let mut doc = parse_config(existing)?;
    let removed = doc
        .get_mut("mcp_servers")
        .and_then(Item::as_table_like_mut)
        .and_then(|servers| servers.remove(spec.name))
        .is_some();
    if removed {
        Ok(doc.to_string())
    } else {
        Ok(existing.to_owned())
    }
}

pub fn codex_has_server(existing: &str, spec: &McpServerSpec) -> bool {
    existing.parse::<DocumentMut>().is_ok_and(|doc| {
        doc.get("mcp_servers")
            .and_then(Item::as_table_like)
            .is_some_and(|servers| servers.contains_key(spec.name))
    })
}

fn codex_config_path() -> Option<PathBuf> {
    let codex_home = std::env::var_os("CODEX_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".codex")))?;
    Some(codex_home.join("config.toml"))
}

/// Applies `edit` to the config at `path`, backing up an existing file first and replacing it
/// through a temp file in the same directory so a crash never leaves a half-written config.
fn write_codex_config(
    path: &Path,
    edit: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    let existing = match std::fs::read_to_string(path) {
        Ok(contents) => Some(contents),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("Couldn't read Codex config: {error}")),
    };
    let updated = edit(existing.as_deref().unwrap_or_default())?;
    if existing.as_deref() == Some(updated.as_str()) {
        return Ok(());
    }
    let dir = path
        .parent()
        .ok_or_else(|| "Codex config path has no parent directory".to_owned())?;
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("Couldn't create Codex config directory: {error}"))?;
    if let Some(existing) = &existing {
        std::fs::write(dir.join(BACKUP_FILE_NAME), existing)
            .map_err(|error| format!("Couldn't back up Codex config: {error}"))?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|error| format!("Couldn't write Codex config: {error}"))?;
    std::io::Write::write_all(&mut temp, updated.as_bytes())
        .map_err(|error| format!("Couldn't write Codex config: {error}"))?;
    if let Ok(metadata) = std::fs::metadata(path) {
        std::fs::set_permissions(temp.path(), metadata.permissions())
            .map_err(|error| format!("Couldn't write Codex config: {error}"))?;
    }
    temp.persist(path)
        .map_err(|error| format!("Couldn't write Codex config: {}", error.error))?;
    Ok(())
}

fn last_message_line(stderr: &[u8], stdout: &[u8]) -> Option<String> {
    let stderr = String::from_utf8_lossy(stderr);
    let stdout = String::from_utf8_lossy(stdout);
    let source = if stderr.trim().is_empty() {
        &stdout
    } else {
        &stderr
    };
    source
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_owned())
}

struct CommandResult {
    success: bool,
    message: Option<String>,
}

async fn run_command(
    program: PathBuf,
    args: &[String],
    interactive_path: Option<String>,
) -> Result<CommandResult, String> {
    let mut command = Command::new(&program);
    command
        .args(args)
        .stdin(command::Stdio::null())
        .stdout(command::Stdio::piped())
        .stderr(command::Stdio::piped())
        .kill_on_drop(true);
    if let Some(path) = interactive_path {
        command.env("PATH", path);
    }
    let output = command.output().fuse();
    let timer = Timer::after(COMMAND_TIMEOUT).fuse();
    futures::pin_mut!(output, timer);
    let output = select! {
        output = output => output.map_err(|error| format!("Couldn't run {}: {error}", program.display()))?,
        _ = timer => return Err(format!("{} timed out", program.display())),
    };
    Ok(CommandResult {
        success: output.status.success(),
        message: last_message_line(&output.stderr, &output.stdout),
    })
}

fn claude_args(subcommand: &[&str], name: &str, trailing: &[String]) -> Vec<String> {
    let mut args = vec!["mcp".to_owned()];
    args.extend(subcommand.iter().map(|arg| (*arg).to_owned()));
    args.extend(["--scope".to_owned(), "user".to_owned(), name.to_owned()]);
    args.extend(trailing.iter().cloned());
    args
}

async fn run_claude(
    program: PathBuf,
    args: Vec<String>,
    interactive_path: Option<String>,
) -> Result<&'static str, String> {
    let result = run_command(program, &args, interactive_path).await?;
    if result.success {
        Ok(CLAUDE_NAME)
    } else {
        Err(result
            .message
            .unwrap_or_else(|| "claude mcp failed".to_owned()))
    }
}

pub async fn agent_status(spec: &McpServerSpec, interactive_path: Option<String>) -> AgentStatus {
    let claude = match resolve_program("claude", interactive_path.clone()) {
        Some(program) => {
            let args = ["mcp", "get", spec.name].map(str::to_owned);
            Some(
                run_command(program, &args, interactive_path.clone())
                    .await
                    .is_ok_and(|result| result.success),
            )
        }
        None => None,
    };
    let codex = resolve_program("codex", interactive_path).map(|_| {
        codex_config_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .is_some_and(|contents| codex_has_server(&contents, spec))
    });
    AgentStatus { claude, codex }
}

pub async fn connect_agents(
    spec: &McpServerSpec,
    interactive_path: Option<String>,
) -> Vec<Result<&'static str, String>> {
    let mut results = Vec::new();
    if let Some(program) = resolve_program("claude", interactive_path.clone()) {
        // An existing entry is kept as is: removing it first would lose it if `add` then failed.
        let get = ["mcp", "get", spec.name].map(str::to_owned);
        let already_added = run_command(program.clone(), &get, interactive_path.clone())
            .await
            .is_ok_and(|result| result.success);
        if already_added {
            results.push(Ok(CLAUDE_NAME));
        } else {
            let mut trailing = vec!["--".to_owned(), spec.command.clone()];
            trailing.extend(spec.args.iter().cloned());
            let add = claude_args(&["add"], spec.name, &trailing);
            results.push(run_claude(program, add, interactive_path.clone()).await);
        }
    }
    if resolve_program("codex", interactive_path).is_some() {
        results.push(update_codex(|existing| {
            codex_config_with_server(existing, spec)
        }));
    }
    results
}

pub async fn disconnect_agents(
    spec: &McpServerSpec,
    interactive_path: Option<String>,
) -> Vec<Result<&'static str, String>> {
    let mut results = Vec::new();
    if let Some(program) = resolve_program("claude", interactive_path.clone()) {
        let remove = claude_args(&["remove"], spec.name, &[]);
        results.push(run_claude(program, remove, interactive_path.clone()).await);
    }
    if resolve_program("codex", interactive_path).is_some() {
        results.push(update_codex(|existing| {
            codex_config_without_server(existing, spec)
        }));
    }
    results
}

fn update_codex(edit: impl FnOnce(&str) -> Result<String, String>) -> Result<&'static str, String> {
    let path =
        codex_config_path().ok_or_else(|| "Couldn't find the Codex config folder".to_owned())?;
    write_codex_config(&path, edit).map(|()| CODEX_NAME)
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
