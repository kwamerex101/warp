//! Launching, adopting and probing the headless Chrome that backs the browser panel.

use std::io::{self, Write as _};
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_compat::Compat;
use command::r#async::Command;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::CDP_PORT;

const CHROME_RELATIVE_PATH: &str = "Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(200);

pub fn find_chrome() -> Option<PathBuf> {
    let system = Path::new("/").join(CHROME_RELATIVE_PATH);
    if system.is_file() {
        return Some(system);
    }
    let user = dirs::home_dir()?.join(CHROME_RELATIVE_PATH);
    user.is_file().then_some(user)
}

pub fn chrome_args(profile: &Path, url: &str) -> Vec<String> {
    vec![
        "--headless=new".to_owned(),
        "--remote-debugging-address=127.0.0.1".to_owned(),
        format!("--remote-debugging-port={CDP_PORT}"),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-features=Translate".to_owned(),
        "--hide-scrollbars=false".to_owned(),
        url.to_owned(),
    ]
}

/// Identifies the Chrome WarpOss launched, so a later run can tell it apart from a stranger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PidFile {
    pub pid: u32,
    pub profile: PathBuf,
}

impl PidFile {
    pub fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(path).ok()?).ok()
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?;
        // `mode` only applies to a newly created file.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(&serde_json::to_vec(self).map_err(io::Error::other)?)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartDecision {
    Adopt,
    Launch,
    KillThenLaunch(u32),
    PortInUse,
}

/// A process counts as ours only when the pid file names it and its arguments carry our profile
/// directory; a recycled pid never does.
pub fn decide_start(
    port_answers: bool,
    pid_file: Option<&PidFile>,
    pid_alive: bool,
    pid_args_contain_profile: bool,
) -> StartDecision {
    let ours = pid_file.filter(|_| pid_alive && pid_args_contain_profile);
    match (port_answers, ours) {
        (true, Some(_)) => StartDecision::Adopt,
        (true, None) => StartDecision::PortInUse,
        (false, Some(file)) => StartDecision::KillThenLaunch(file.pid),
        (false, None) => StartDecision::Launch,
    }
}

pub async fn process_args_contain(pid: u32, needle: &str) -> bool {
    let output = Command::new("/bin/ps")
        .args(["-o", "args=", "-p", &pid.to_string()])
        .output()
        .await;
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout).contains(needle),
        Err(err) => {
            log::warn!("Failed to inspect process {pid}: {err}");
            false
        }
    }
}

/// Spawns Chrome in its own session so it is not tied to WarpOss's process group or terminal,
/// and is not reaped or killed when the child handle drops.
pub async fn launch_chrome(chrome: &Path, args: &[String]) -> Result<u32, String> {
    let child = Command::new_with_session(chrome)
        .args(args)
        .reap_on_drop(false)
        .kill_on_drop(false)
        .spawn()
        .map_err(|err| format!("Failed to start Chrome: {err}"))?;
    Ok(child.id())
}

fn http_client() -> Result<reqwest::Client, String> {
    // Loopback only: never route through a system or environment proxy.
    reqwest::Client::builder()
        .no_proxy()
        .timeout(REQUEST_TIMEOUT)
        .connect_timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|err| err.to_string())
}

/// `GET /json/version` on the fixed debugging port.
pub async fn fetch_version() -> Result<Value, String> {
    let client = http_client()?;
    Compat::new(async {
        client
            .get(format!("http://127.0.0.1:{CDP_PORT}/json/version"))
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(|err| err.to_string())?
            .json::<Value>()
            .await
            .map_err(|err| err.to_string())
    })
    .await
}

fn version_is_chrome(version: &Value) -> bool {
    version
        .get("Browser")
        .and_then(Value::as_str)
        .is_some_and(|browser| browser.contains("Chrome"))
}

/// Whether a Chrome answers on the debugging port. Says nothing about who launched it.
pub async fn port_answers() -> bool {
    fetch_version()
        .await
        .is_ok_and(|version| version_is_chrome(&version))
}

pub async fn wait_until_ready(timeout: Duration) -> Result<(), String> {
    let attempts = (timeout.as_millis() / READY_POLL_INTERVAL.as_millis()).max(1);
    for _ in 0..attempts {
        if port_answers().await {
            return Ok(());
        }
        async_io::Timer::after(READY_POLL_INTERVAL).await;
    }
    Err(format!("Chrome did not answer on port {CDP_PORT} in time"))
}

#[cfg(test)]
#[path = "chrome_tests.rs"]
mod tests;
