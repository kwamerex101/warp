//! Pure helpers for the installed-agents section: version parsing and comparison, install-source
//! detection, npm output parsing, process inspection and the Claude version cleanup rules.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

/// Program names that, run by this app or one of its shells, mean an agent session is open.
const AGENT_PROGRAM_NAMES: [&str; 4] = ["claude", "codex", "claude-agent-acp", "claude-code-acp"];

/// A semantic version, compared by semver precedence (build metadata ignored).
#[derive(Clone, Debug)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<PrereleaseIdentifier>,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PrereleaseIdentifier {
    Numeric(u64),
    Alphanumeric(String),
}

impl Version {
    /// Parses `MAJOR.MINOR.PATCH[-PRERELEASE][+BUILD]`, with an optional leading `v`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let without_build = text.split_once('+').map_or(text, |(version, _)| version);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((core, prerelease)) => (core, Some(prerelease)),
            None => (without_build, None),
        };
        let mut numbers = core.split('.').map(parse_numeric_identifier);
        let (Some(Some(major)), Some(Some(minor)), Some(Some(patch)), None) = (
            numbers.next(),
            numbers.next(),
            numbers.next(),
            numbers.next(),
        ) else {
            return None;
        };
        let prerelease = match prerelease {
            Some(prerelease) => prerelease
                .split('.')
                .map(|identifier| {
                    if identifier.is_empty()
                        || !identifier
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-')
                    {
                        None
                    } else if identifier.chars().all(|c| c.is_ascii_digit()) {
                        identifier.parse().ok().map(PrereleaseIdentifier::Numeric)
                    } else {
                        Some(PrereleaseIdentifier::Alphanumeric(identifier.to_owned()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
            None => Vec::new(),
        };
        Some(Self {
            major,
            minor,
            patch,
            prerelease,
            text: without_build.to_owned(),
        })
    }
}

fn parse_numeric_identifier(text: &str) -> Option<u64> {
    if text.is_empty() || !text.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(
                || match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => self.prerelease.cmp(&other.prerelease),
                },
            )
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Ord for PrereleaseIdentifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Alphanumeric(_)) => Ordering::Less,
            (Self::Alphanumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Alphanumeric(a), Self::Alphanumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdentifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

/// The first version in a CLI's `--version` output, e.g. `2.1.345 (Claude Code)` or
/// `codex-cli 0.176.0-alpha.10`.
pub fn parse_version_output(output: &str) -> Option<Version> {
    output.split_whitespace().find_map(Version::parse)
}

/// How a CLI was installed, which decides how it is updated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallSource {
    /// Claude Code's native installer, which keeps versions in `~/.local/share/claude/versions`.
    ClaudeNative,
    /// A global npm package.
    Npm,
    Homebrew,
    /// The Codex CLI bundled inside the ChatGPT app.
    ChatGptBundle,
    /// Anything else; Warp offers no update for it.
    Other,
}

/// Detects the install source from an executable's fully resolved path.
pub fn detect_install_source(resolved: &Path) -> InstallSource {
    let components: Vec<&str> = resolved
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .collect();
    let has_sequence = |sequence: &[&str]| {
        components
            .windows(sequence.len())
            .any(|window| window == sequence)
    };
    if has_sequence(&[".local", "share", "claude", "versions"]) {
        InstallSource::ClaudeNative
    } else if components.contains(&"ChatGPT.app") {
        InstallSource::ChatGptBundle
    } else if components.contains(&"node_modules") {
        InstallSource::Npm
    } else if components
        .iter()
        .any(|component| matches!(*component, "Cellar" | "Caskroom" | "homebrew" | "Homebrew"))
    {
        InstallSource::Homebrew
    } else {
        InstallSource::Other
    }
}

#[derive(Deserialize)]
struct NpmList {
    #[serde(default)]
    dependencies: HashMap<String, NpmPackage>,
}

#[derive(Deserialize)]
struct NpmPackage {
    version: Option<String>,
}

/// The version of `package` in `npm ls -g --depth=0 --json` output, or `None` when it is not
/// installed.
pub fn npm_global_version(json: &str, package: &str) -> Result<Option<Version>, serde_json::Error> {
    let list: NpmList = serde_json::from_str(json)?;
    Ok(list
        .dependencies
        .get(package)
        .and_then(|package| package.version.as_deref())
        .and_then(Version::parse))
}

#[derive(Deserialize)]
struct RegistryManifest {
    version: String,
}

/// The version in an npm registry `/<package>/latest` response.
pub fn registry_latest_version(json: &str) -> Result<Version, String> {
    let manifest: RegistryManifest = serde_json::from_str(json)
        .map_err(|error| format!("unexpected registry response: {error}"))?;
    Version::parse(&manifest.version).ok_or_else(|| {
        format!(
            "registry returned an invalid version {:?}",
            manifest.version
        )
    })
}

/// A native Claude Code release channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseChannel {
    Latest,
    Stable,
}

impl ReleaseChannel {
    /// The channel's file on Claude's release server.
    pub fn file_name(self) -> &'static str {
        match self {
            ReleaseChannel::Latest => "latest",
            ReleaseChannel::Stable => "stable",
        }
    }
}

/// The channel set by `autoUpdatesChannel` in the first of `configs` (Claude settings JSON, most
/// specific first) that sets a known one; `Latest` otherwise.
pub fn release_channel<'a>(configs: impl IntoIterator<Item = &'a str>) -> ReleaseChannel {
    configs
        .into_iter()
        .filter_map(|config| serde_json::from_str::<serde_json::Value>(config).ok())
        .find_map(|config| match config.get("autoUpdatesChannel")?.as_str()? {
            "stable" => Some(ReleaseChannel::Stable),
            "latest" => Some(ReleaseChannel::Latest),
            _ => None,
        })
        .unwrap_or(ReleaseChannel::Latest)
}

/// The version in a release channel file, which holds only a version string.
pub fn parse_release_version(body: &str) -> Result<Version, String> {
    let body = body.trim();
    Version::parse(body).ok_or_else(|| {
        let preview: String = body.chars().take(40).collect();
        format!("expected a version, got {preview:?}")
    })
}

/// The last `count` non-empty lines of `text`, joined with newlines.
pub fn tail_lines(text: &str, count: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    lines[lines.len().saturating_sub(count)..].join("\n")
}

/// A byte count for display, in decimal units like Finder.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.;
    const MB: f64 = 1_000_000.;
    const GB: f64 = 1_000_000_000.;
    let value = bytes as f64;
    if value >= GB {
        format!("{:.1} GB", value / GB)
    } else if value >= MB {
        format!("{:.0} MB", value / MB)
    } else if value >= KB {
        format!("{:.0} KB", value / KB)
    } else {
        format!("{bytes} bytes")
    }
}

/// How long ago something happened, e.g. "just now" or "2 min ago".
pub fn format_elapsed(elapsed: Duration) -> String {
    let minutes = elapsed.as_secs() / 60;
    match minutes {
        0 => "just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        _ => format!("{} h ago", minutes / 60),
    }
}

/// One running process, as needed to find agent sessions and executables in use.
#[derive(Clone, Debug)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent: Option<u32>,
    /// The fully resolved executable path.
    pub exe: Option<PathBuf>,
    pub cmd: Vec<String>,
}

/// Whether a descendant of `root_pid` is an agent CLI or adapter: Claude Code (by name or by
/// running from `claude_versions_dir`), Codex, or the Claude ACP adapter.
pub fn has_agent_session(
    processes: &[ProcessInfo],
    root_pid: u32,
    claude_versions_dir: &Path,
) -> bool {
    let mut children: HashMap<u32, Vec<&ProcessInfo>> = HashMap::new();
    for process in processes {
        if let Some(parent) = process.parent {
            children.entry(parent).or_default().push(process);
        }
    }
    let mut visited = HashSet::from([root_pid]);
    let mut queue = VecDeque::from([root_pid]);
    while let Some(pid) = queue.pop_front() {
        for child in children.get(&pid).into_iter().flatten() {
            if !visited.insert(child.pid) {
                continue;
            }
            if is_agent_process(child, claude_versions_dir) {
                return true;
            }
            queue.push_back(child.pid);
        }
    }
    false
}

fn is_agent_process(process: &ProcessInfo, claude_versions_dir: &Path) -> bool {
    if process
        .exe
        .as_deref()
        .is_some_and(|exe| exe.parent() == Some(claude_versions_dir))
    {
        return true;
    }
    let is_agent_name = |path: &Path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| AGENT_PROGRAM_NAMES.contains(&name))
    };
    // An adapter runs as `node <script>`, so its name is in the first argument.
    process.exe.as_deref().is_some_and(is_agent_name)
        || process
            .cmd
            .iter()
            .take(2)
            .any(|arg| is_agent_name(Path::new(arg)))
}

/// A file's identity, which survives renames and is shared by hard links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    device: u64,
    inode: u64,
}

impl FileIdentity {
    fn of(metadata: &fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

/// Files cleanup must never delete: the current version and any version a process runs.
#[derive(Debug, Default)]
pub struct ProtectedFiles {
    identities: HashSet<FileIdentity>,
}

impl ProtectedFiles {
    /// Protects each path's final target. Paths that cannot be read are skipped, since they
    /// cannot name a file in the versions folder.
    pub fn from_paths<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Self {
        Self {
            identities: paths
                .into_iter()
                .filter_map(|path| fs::metadata(path).ok())
                .map(|metadata| FileIdentity::of(&metadata))
                .collect(),
        }
    }

    fn contains(&self, identity: FileIdentity) -> bool {
        self.identities.contains(&identity)
    }
}

/// An older Claude Code version that cleanup may delete.
#[derive(Clone, Debug, PartialEq)]
pub struct CleanupCandidate {
    pub name: String,
    pub path: PathBuf,
    pub version: Version,
    pub size_bytes: u64,
    /// The bytes deleting it frees: 0 when another hard link keeps the data.
    pub reclaimable_bytes: u64,
    /// Whether another hard link shares the data.
    pub shared: bool,
    identity: FileIdentity,
}

/// The regular files directly inside `dir` whose names parse as versions and that are not
/// protected, oldest first. Symlinks are never followed.
pub fn scan_cleanup_candidates(
    dir: &Path,
    protected: &ProtectedFiles,
) -> io::Result<Vec<CleanupCandidate>> {
    let mut candidates = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(version) = Version::parse(&name) else {
            continue;
        };
        let path = dir.join(&name);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !metadata.file_type().is_file() {
            continue;
        }
        let identity = FileIdentity::of(&metadata);
        if protected.contains(identity) {
            continue;
        }
        candidates.push(CleanupCandidate {
            name,
            path,
            version,
            size_bytes: metadata.len(),
            reclaimable_bytes: reclaimable_bytes(&metadata),
            shared: metadata.nlink() > 1,
            identity,
        });
    }
    candidates.sort_by(|a, b| a.version.cmp(&b.version));
    Ok(candidates)
}

fn reclaimable_bytes(metadata: &fs::Metadata) -> u64 {
    if metadata.nlink() > 1 {
        0
    } else {
        // `st_blocks` is always in 512-byte units.
        metadata.blocks() * 512
    }
}

/// What a cleanup did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CleanupReport {
    pub deleted: usize,
    pub freed_bytes: u64,
    /// One line per candidate left in place, with the reason.
    pub skipped: Vec<String>,
}

/// Deletes `candidates` from `dir`, re-checking each one first: it must still be the same regular
/// file, directly inside `dir`, with a version name, and not protected.
pub fn delete_candidates(
    dir: &Path,
    candidates: &[CleanupCandidate],
    protected: &ProtectedFiles,
) -> CleanupReport {
    let mut report = CleanupReport::default();
    for candidate in candidates {
        match revalidate(dir, candidate, protected) {
            Ok(freed) => match fs::remove_file(&candidate.path) {
                Ok(()) => {
                    report.deleted += 1;
                    report.freed_bytes += freed;
                }
                Err(error) => report.skipped.push(format!("{}: {error}", candidate.name)),
            },
            Err(reason) => report.skipped.push(format!("{}: {reason}", candidate.name)),
        }
    }
    report
}

/// The bytes deleting `candidate` would free now, or why it must not be deleted.
fn revalidate(
    dir: &Path,
    candidate: &CleanupCandidate,
    protected: &ProtectedFiles,
) -> Result<u64, &'static str> {
    if candidate.path.parent() != Some(dir)
        || candidate.path.file_name().and_then(|name| name.to_str()) != Some(&candidate.name)
        || Version::parse(&candidate.name).is_none()
    {
        return Err("not a version in the versions folder");
    }
    let metadata = fs::symlink_metadata(&candidate.path).map_err(|_| "no longer exists")?;
    if !metadata.file_type().is_file() {
        return Err("no longer a regular file");
    }
    let identity = FileIdentity::of(&metadata);
    if identity != candidate.identity {
        return Err("replaced since the scan");
    }
    if protected.contains(identity) {
        return Err("in use");
    }
    Ok(reclaimable_bytes(&metadata))
}

/// The outermost `.app` bundle containing `path`, e.g. `/Applications/ChatGPT.app` for a CLI
/// shipped inside it.
pub fn outermost_app_bundle(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .filter(|ancestor| ancestor.extension().is_some_and(|ext| ext == "app"))
        .last()
        .map(Path::to_path_buf)
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
