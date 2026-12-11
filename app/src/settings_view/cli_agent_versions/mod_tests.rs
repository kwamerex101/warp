use super::*;

fn version(text: &str) -> Version {
    Version::parse(text).unwrap()
}

fn state(
    installed: Option<&str>,
    source: InstallSource,
    status: ComponentStatus,
) -> ComponentState {
    ComponentState {
        installed: installed.map(version),
        source,
        location: None,
        status,
    }
}

fn label(text: &str, tone: StatusTone) -> StatusLabel {
    StatusLabel::new(text, tone)
}

#[test]
fn maps_statuses_to_labels() {
    let native = InstallSource::ClaudeNative;
    let cases = [
        (
            state(None, native, ComponentStatus::Checking),
            label("Checking…", StatusTone::Muted),
        ),
        (
            state(Some("2.1.345"), native, ComponentStatus::UpToDate),
            label("Up to date", StatusTone::Positive),
        ),
        (
            state(
                Some("0.115.1"),
                InstallSource::Npm,
                ComponentStatus::UpdateAvailable {
                    latest: version("0.117.0"),
                },
            ),
            label("0.115.1 → 0.117.0", StatusTone::Accent),
        ),
        (
            state(
                Some("0.115.1"),
                InstallSource::Npm,
                ComponentStatus::Updating,
            ),
            label("Updating…", StatusTone::Muted),
        ),
        (
            state(
                Some("0.117.0"),
                InstallSource::Npm,
                ComponentStatus::Updated {
                    version: version("0.117.0"),
                },
            ),
            label("Updated to 0.117.0", StatusTone::Positive),
        ),
        (
            state(None, InstallSource::Other, ComponentStatus::NotInstalled),
            label("Not installed", StatusTone::Muted),
        ),
        (
            state(
                Some("0.176.0-alpha.10"),
                InstallSource::ChatGptBundle,
                ComponentStatus::ExternallyManaged,
            ),
            label("Bundled with ChatGPT", StatusTone::Muted),
        ),
        (
            state(
                Some("2.1.345"),
                native,
                ComponentStatus::Error(Failure::new("claude update failed (exit 1)", "boom")),
            ),
            label("claude update failed (exit 1)", StatusTone::Error),
        ),
    ];
    for (state, expected) in cases {
        assert_eq!(status_label(&state), expected, "{state:?}");
    }
}

#[test]
fn offers_an_update_only_when_the_registry_is_newer() {
    assert_eq!(
        resolve_status(&version("0.115.1"), Ok(version("0.117.0"))),
        ComponentStatus::UpdateAvailable {
            latest: version("0.117.0")
        }
    );
    // The native channel can be ahead of npm's `latest` tag.
    assert_eq!(
        resolve_status(&version("2.1.345"), Ok(version("2.1.341"))),
        ComponentStatus::UpToDate
    );
    let ComponentStatus::Error(failure) =
        resolve_status(&version("1.0.0"), Err(Failure::new("offline", "dns")))
    else {
        panic!("a failed registry check is an error");
    };
    assert_eq!(failure.message, "Couldn't check for updates: offline");
    assert_eq!(failure.detail, "dns");
}

#[test]
fn picks_update_commands_by_install_source() {
    let argv = |command: Option<UpdateCommand>| {
        command.map(|command| {
            std::iter::once(command.program.to_owned())
                .chain(command.args)
                .collect::<Vec<_>>()
                .join(" ")
        })
    };
    assert_eq!(
        argv(update_command(
            Component::Claude,
            InstallSource::ClaudeNative
        ))
        .as_deref(),
        Some("claude update")
    );
    assert_eq!(
        argv(update_command(Component::ClaudeAdapter, InstallSource::Npm)).as_deref(),
        Some("npm i -g @agentclientprotocol/claude-agent-acp@latest")
    );
    assert_eq!(
        argv(update_command(Component::Codex, InstallSource::Npm)).as_deref(),
        Some("npm i -g @openai/codex@latest")
    );
    assert_eq!(
        argv(update_command(Component::Codex, InstallSource::Homebrew)).as_deref(),
        Some("brew upgrade codex")
    );
    assert_eq!(
        update_command(Component::Codex, InstallSource::ChatGptBundle),
        None
    );
    assert_eq!(
        update_command(Component::Claude, InstallSource::Other),
        None
    );
}
