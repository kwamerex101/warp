use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::*;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
}

#[test]
fn parses_cli_version_output() {
    let claude = parse_version_output("2.1.345 (Claude Code)\n").unwrap();
    assert_eq!(claude.to_string(), "2.1.345");
    assert_eq!(claude, version("2.1.345"));

    let codex = parse_version_output("codex-cli 0.176.0-alpha.10").unwrap();
    assert_eq!(codex.to_string(), "0.176.0-alpha.10");

    assert!(parse_version_output("claude: command not found").is_none());
    assert!(parse_version_output("").is_none());
}

#[test]
fn rejects_malformed_versions() {
    for text in [
        "1.2",
        "1.2.3.4",
        "1..3",
        "a.b.c",
        "1.2.3-",
        "1.2.3-alpha..1",
        " 1.2.3",
    ] {
        assert!(Version::parse(text).is_none(), "{text:?} should not parse");
    }
    assert_eq!(version("v1.2.3").to_string(), "1.2.3");
    assert_eq!(version("1.2.3+build.5"), version("1.2.3"));
}

#[test]
fn compares_by_semver_precedence() {
    assert!(version("2.1.345") > version("2.1.341"));
    assert!(version("2.1.10") > version("2.1.9"));
    assert!(version("0.117.0") > version("0.115.1"));
    assert!(version("1.0.0") > version("1.0.0-rc.1"));
    assert!(version("0.176.0-alpha.10") > version("0.176.0-alpha.9"));
    assert!(version("0.176.0-alpha.10") < version("0.176.0"));
    assert!(version("0.177.1") > version("0.176.0-alpha.10"));
    assert!(version("1.0.0-alpha") < version("1.0.0-alpha.1"));
    assert!(version("1.0.0-alpha.1") < version("1.0.0-alpha.beta"));
    assert!(version("1.0.0-beta.11") < version("1.0.0-rc.1"));
}

#[test]
fn detects_install_source_from_resolved_paths() {
    let cases = [
        (
            "/Users/me/.local/share/claude/versions/2.1.345",
            InstallSource::ClaudeNative,
        ),
        (
            "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
            InstallSource::ChatGptBundle,
        ),
        (
            "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js",
            InstallSource::Npm,
        ),
        (
            "/Users/me/.nvm/versions/node/v22.0.0/lib/node_modules/@anthropic-ai/claude-code/cli.js",
            InstallSource::Npm,
        ),
        (
            "/opt/homebrew/Caskroom/codex/0.177.1/codex-aarch64-apple-darwin",
            InstallSource::Homebrew,
        ),
        (
            "/usr/local/Cellar/codex/0.177.1/bin/codex",
            InstallSource::Homebrew,
        ),
        ("/usr/local/bin/codex", InstallSource::Other),
    ];
    for (path, expected) in cases {
        assert_eq!(detect_install_source(Path::new(path)), expected, "{path}");
    }
}

#[test]
fn reads_npm_global_list() {
    let json = r#"{
      "name": "lib",
      "dependencies": {
        "@agentclientprotocol/claude-agent-acp": { "version": "0.115.1", "overridden": false },
        "@zed-industries/codex-acp": { "version": "0.16.0", "overridden": false },
        "broken": {}
      }
    }"#;
    assert_eq!(
        npm_global_version(json, "@agentclientprotocol/claude-agent-acp").unwrap(),
        Some(version("0.115.1"))
    );
    assert_eq!(npm_global_version(json, "@openai/codex").unwrap(), None);
    assert_eq!(npm_global_version(json, "broken").unwrap(), None);
    assert_eq!(npm_global_version("{}", "anything").unwrap(), None);
    assert!(npm_global_version("npm ERR!", "anything").is_err());
}

#[test]
fn reads_registry_latest() {
    assert_eq!(
        registry_latest_version(r#"{"name":"@openai/codex","version":"0.177.1"}"#).unwrap(),
        version("0.177.1")
    );
    assert!(registry_latest_version(r#"{"version":"latest"}"#).is_err());
    assert!(registry_latest_version("<html>").is_err());
}

#[test]
fn keeps_the_last_lines() {
    assert_eq!(tail_lines("a\n\nb\nc\n", 2), "b\nc");
    assert_eq!(tail_lines("only", 5), "only");
    assert_eq!(tail_lines("", 3), "");
}

#[test]
fn formats_sizes_and_ages() {
    assert_eq!(format_bytes(920_000_000), "920 MB");
    assert_eq!(format_bytes(1_234_000_000), "1.2 GB");
    assert_eq!(format_bytes(4_096), "4 KB");
    assert_eq!(format_bytes(12), "12 bytes");
    assert_eq!(format_elapsed(Duration::from_secs(30)), "just now");
    assert_eq!(format_elapsed(Duration::from_secs(150)), "2 min ago");
    assert_eq!(format_elapsed(Duration::from_secs(3 * 60 * 60)), "3 h ago");
}

fn process(pid: u32, parent: u32, exe: &str, cmd: &[&str]) -> ProcessInfo {
    ProcessInfo {
        pid,
        parent: Some(parent),
        exe: Some(PathBuf::from(exe)),
        cmd: cmd.iter().map(|arg| (*arg).to_owned()).collect(),
    }
}

#[test]
fn finds_agent_sessions_among_descendants_only() {
    let versions = Path::new("/Users/me/.local/share/claude/versions");
    let app = 100;
    let shell = process(101, app, "/bin/zsh", &["-zsh"]);
    let unrelated_claude = process(
        300,
        1,
        "/Users/me/.local/share/claude/versions/2.1.341",
        &["claude", "bg-pty-host"],
    );
    let helper = process(102, app, "/usr/bin/git", &["git", "status"]);
    assert!(!has_agent_session(
        &[shell.clone(), unrelated_claude.clone(), helper.clone()],
        app,
        versions
    ));

    // Claude Code started from a terminal in the app: renamed process, version-named binary.
    let claude_in_shell = process(
        103,
        101,
        "/Users/me/.local/share/claude/versions/2.1.345",
        &["claude"],
    );
    assert!(has_agent_session(
        &[shell.clone(), claude_in_shell],
        app,
        versions
    ));

    // The adapter runs under node, so only its script names it.
    let adapter = process(
        104,
        app,
        "/opt/homebrew/Cellar/node/24.0.0/bin/node",
        &["node", "/opt/homebrew/bin/claude-agent-acp"],
    );
    assert!(has_agent_session(&[adapter], app, versions));

    let codex = process(
        105,
        app,
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex",
        &["codex", "exec"],
    );
    assert!(has_agent_session(&[codex], app, versions));

    // A parent cycle must not loop forever.
    let cyclic = vec![
        process(200, 201, "/bin/a", &[]),
        process(201, 200, "/bin/b", &[]),
    ];
    assert!(!has_agent_session(&cyclic, 200, versions));
}

struct VersionsDir {
    _root: tempfile::TempDir,
    dir: PathBuf,
}

impl VersionsDir {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("versions");
        fs::create_dir(&dir).unwrap();
        Self { _root: root, dir }
    }

    fn file(&self, name: &str, bytes: usize) -> PathBuf {
        let path = self.dir.join(name);
        fs::write(&path, vec![1u8; bytes]).unwrap();
        path
    }

    fn names(&self, protected: &ProtectedFiles) -> Vec<String> {
        scan_cleanup_candidates(&self.dir, protected)
            .unwrap()
            .into_iter()
            .map(|candidate| candidate.name)
            .collect()
    }
}

#[test]
fn selects_old_regular_version_files() {
    let versions = VersionsDir::new();
    versions.file("2.1.340", 8192);
    versions.file("2.1.339", 8192);
    let current = versions.file("2.1.345", 8192);
    versions.file("notes.txt", 10);
    versions.file("2.1.345.tmp", 10);
    fs::create_dir(versions.dir.join("2.1.100")).unwrap();
    let outside = versions._root.path().join("2.0.0");
    fs::write(&outside, b"outside").unwrap();
    symlink(&outside, versions.dir.join("2.0.1")).unwrap();

    let link = versions._root.path().join("claude");
    symlink(&current, &link).unwrap();
    let protected = ProtectedFiles::from_paths([link.as_path()]);

    assert_eq!(versions.names(&protected), ["2.1.339", "2.1.340"]);
    let candidates = scan_cleanup_candidates(&versions.dir, &protected).unwrap();
    assert!(candidates.iter().all(|candidate| !candidate.shared));
    assert!(
        candidates
            .iter()
            .all(|candidate| candidate.reclaimable_bytes >= 8192 && candidate.size_bytes == 8192)
    );
}

#[test]
fn excludes_versions_in_use() {
    let versions = VersionsDir::new();
    let in_use = versions.file("2.1.341", 64);
    versions.file("2.1.340", 64);
    let processes = [ProcessInfo {
        pid: 1,
        parent: None,
        exe: Some(in_use),
        cmd: Vec::new(),
    }];
    let protected = ProtectedFiles::from_paths(
        processes
            .iter()
            .filter_map(|process| process.exe.as_deref()),
    );
    assert_eq!(versions.names(&protected), ["2.1.340"]);
}

#[test]
fn hard_linked_versions_free_nothing() {
    let versions = VersionsDir::new();
    let shared = versions.file("2.1.341", 8192);
    fs::hard_link(&shared, versions._root.path().join("elsewhere")).unwrap();

    let candidates = scan_cleanup_candidates(&versions.dir, &ProtectedFiles::default()).unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].shared);
    assert_eq!(candidates[0].reclaimable_bytes, 0);
    assert_eq!(candidates[0].size_bytes, 8192);
}

#[test]
fn deletes_only_revalidated_candidates() {
    let versions = VersionsDir::new();
    versions.file("2.1.339", 4096);
    let became_current = versions.file("2.1.340", 4096);
    let replaced = versions.file("2.1.341", 4096);
    let vanished = versions.file("2.1.342", 4096);
    let candidates = scan_cleanup_candidates(&versions.dir, &ProtectedFiles::default()).unwrap();
    assert_eq!(candidates.len(), 4);

    let replacement = versions._root.path().join("replacement");
    fs::write(&replacement, b"new").unwrap();
    fs::rename(&replacement, &replaced).unwrap();
    fs::remove_file(&vanished).unwrap();
    let protected = ProtectedFiles::from_paths([became_current.as_path()]);

    let report = delete_candidates(&versions.dir, &candidates, &protected);
    assert_eq!(report.deleted, 1);
    assert!(report.freed_bytes >= 4096);
    assert_eq!(report.skipped.len(), 3);
    assert!(!versions.dir.join("2.1.339").exists());
    assert!(became_current.exists());
    assert!(replaced.exists());
}

#[test]
fn never_deletes_outside_the_folder() {
    let versions = VersionsDir::new();
    let other = VersionsDir::new();
    other.file("2.1.339", 16);
    let candidates = scan_cleanup_candidates(&other.dir, &ProtectedFiles::default()).unwrap();

    let report = delete_candidates(&versions.dir, &candidates, &ProtectedFiles::default());
    assert_eq!(report.deleted, 0);
    assert!(other.dir.join("2.1.339").exists());
}

#[test]
fn missing_folder_is_an_error() {
    let versions = VersionsDir::new();
    let missing = versions.dir.join("missing");
    let error = scan_cleanup_candidates(&missing, &ProtectedFiles::default()).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
}

#[test]
fn reads_release_channel_files() {
    assert_eq!(
        parse_release_version("2.1.345\n").unwrap(),
        version("2.1.345")
    );
    assert_eq!(
        parse_release_version("  2.1.332 ").unwrap(),
        version("2.1.332")
    );
    for body in [
        "",
        "latest",
        "2.1.345 2.1.346",
        "<html>404</html>",
        "{\"version\":\"2.1.345\"}",
    ] {
        assert!(parse_release_version(body).is_err(), "{body:?}");
    }
}

#[test]
fn selects_the_release_channel() {
    assert_eq!(release_channel([]), ReleaseChannel::Latest);
    assert_eq!(
        release_channel([r#"{"installMethod":"native","autoUpdates":false}"#]),
        ReleaseChannel::Latest
    );
    assert_eq!(
        release_channel([r#"{"autoUpdatesChannel":"stable"}"#]),
        ReleaseChannel::Stable
    );
    // The more specific file wins; unreadable or unknown values are skipped.
    assert_eq!(
        release_channel([
            "not json",
            r#"{"autoUpdatesChannel":"nightly"}"#,
            r#"{"autoUpdatesChannel":"latest"}"#,
            r#"{"autoUpdatesChannel":"stable"}"#,
        ]),
        ReleaseChannel::Latest
    );
    assert_eq!(ReleaseChannel::Stable.file_name(), "stable");
    assert_eq!(ReleaseChannel::Latest.file_name(), "latest");
}

#[test]
fn outermost_app_bundle_finds_the_enclosing_app() {
    let nested = Path::new(
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex",
    );
    assert_eq!(
        outermost_app_bundle(nested),
        Some(PathBuf::from("/Applications/ChatGPT.app"))
    );
    assert_eq!(
        outermost_app_bundle(Path::new("/usr/local/bin/codex")),
        None
    );
}
