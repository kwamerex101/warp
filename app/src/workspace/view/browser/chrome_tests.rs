use super::*;

fn pid_file() -> PidFile {
    PidFile {
        pid: 4242,
        profile: PathBuf::from("/state/browser/profile"),
    }
}

#[test]
fn chrome_args_bind_loopback_and_profile() {
    let args = chrome_args(Path::new("/state/browser/profile"), "about:blank");
    for expected in [
        "--remote-debugging-address=127.0.0.1",
        "--remote-debugging-port=9339",
        "--user-data-dir=/state/browser/profile",
        "--headless=new",
    ] {
        assert!(args.iter().any(|arg| arg == expected), "missing {expected}");
    }
    assert_eq!(args.last().map(String::as_str), Some("about:blank"));
    assert!(
        !args
            .iter()
            .any(|arg| arg.starts_with("--remote-allow-origins"))
    );
}

#[test]
fn pid_file_round_trip_mode_0600() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("browser").join("chrome.pid");
    pid_file().write(&path).unwrap();
    assert_eq!(PidFile::read(&path), Some(pid_file()));
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn pid_file_read_ignores_garbage() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("chrome.pid");
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(PidFile::read(&path), None);
    assert_eq!(PidFile::read(&dir.path().join("missing")), None);
}

#[test]
fn decide_adopts_own_chrome() {
    assert_eq!(
        decide_start(true, Some(&pid_file()), true, true),
        StartDecision::Adopt
    );
}

#[test]
fn decide_port_in_use_for_foreign_process() {
    assert_eq!(
        decide_start(true, None, false, false),
        StartDecision::PortInUse
    );
}

#[test]
fn decide_port_in_use_when_pid_args_differ() {
    assert_eq!(
        decide_start(true, Some(&pid_file()), true, false),
        StartDecision::PortInUse
    );
}

#[test]
fn decide_kill_then_launch_when_pid_alive_but_port_silent() {
    assert_eq!(
        decide_start(false, Some(&pid_file()), true, true),
        StartDecision::KillThenLaunch(4242)
    );
}

#[test]
fn decide_launch_when_pid_was_reused_by_another_program() {
    assert_eq!(
        decide_start(false, Some(&pid_file()), true, false),
        StartDecision::Launch
    );
}

#[test]
fn decide_launch_when_nothing_running() {
    assert_eq!(
        decide_start(false, None, false, false),
        StartDecision::Launch
    );
    assert_eq!(
        decide_start(false, Some(&pid_file()), false, false),
        StartDecision::Launch
    );
}

#[test]
fn version_is_chrome_matches_chrome_browser_strings() {
    let chrome = serde_json::json!({"Browser": "HeadlessChrome/130.0.0.0"});
    let other = serde_json::json!({"Browser": "SomeServer/1"});
    assert!(version_is_chrome(&chrome));
    assert!(!version_is_chrome(&other));
    assert!(!version_is_chrome(&serde_json::json!({})));
}
