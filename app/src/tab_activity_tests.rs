use instant::Instant;

use super::*;
use crate::terminal::cli_agent_sessions::BlockedSource;

const WORKING_NOW: TabActivity = TabActivity::Working { visible_from: None };

fn signals<'a>(
    cli_agent: CliAgentSignal<'a>,
    warp_agent_status: Option<&'a ConversationStatus>,
    command_started_at: Option<Instant>,
) -> PaneSignals<'a> {
    PaneSignals {
        cli_agent,
        warp_agent_status,
        command_started_at,
    }
}

fn tracked(status: &CLIAgentSessionStatus) -> CliAgentSignal<'_> {
    CliAgentSignal::Tracked {
        status,
        turn_started: true,
    }
}

#[test]
fn freshly_started_cli_agent_is_idle_until_its_first_prompt() {
    let status = CLIAgentSessionStatus::InProgress;
    let before_first_prompt = CliAgentSignal::Tracked {
        status: &status,
        turn_started: false,
    };
    assert_eq!(
        pane_activity(signals(before_first_prompt, None, Some(Instant::now()))),
        TabActivity::Idle
    );
    assert_eq!(
        pane_activity(signals(tracked(&status), None, None)),
        WORKING_NOW
    );
}

#[test]
fn cli_agent_blocked_before_first_prompt_still_needs_attention() {
    let status = CLIAgentSessionStatus::Blocked {
        message: None,
        source: BlockedSource::PermissionRequest,
    };
    let signal = CliAgentSignal::Tracked {
        status: &status,
        turn_started: false,
    };
    assert_eq!(
        pane_activity(signals(signal, None, None)),
        TabActivity::NeedsAttention
    );
}

#[test]
fn cli_agent_statuses_map_to_activity() {
    let cases = [
        (CLIAgentSessionStatus::InProgress, WORKING_NOW),
        (
            CLIAgentSessionStatus::Blocked {
                message: None,
                source: BlockedSource::PermissionRequest,
            },
            TabActivity::NeedsAttention,
        ),
        (
            CLIAgentSessionStatus::Blocked {
                message: Some("Which file?".to_owned()),
                source: BlockedSource::QuestionAsked,
            },
            TabActivity::NeedsAttention,
        ),
        (CLIAgentSessionStatus::Success, TabActivity::Idle),
        (
            CLIAgentSessionStatus::Failed {
                error_type: None,
                message: None,
            },
            TabActivity::Idle,
        ),
        (CLIAgentSessionStatus::Cancelled, TabActivity::Idle),
    ];
    for (status, expected) in cases {
        let activity = pane_activity(signals(tracked(&status), None, None));
        assert_eq!(activity, expected, "{status:?}");
    }
}

#[test]
fn cli_agent_pane_ignores_its_long_running_command() {
    let started = Some(Instant::now());
    let idle_agent = CLIAgentSessionStatus::Success;
    assert_eq!(
        pane_activity(signals(tracked(&idle_agent), None, started)),
        TabActivity::Idle
    );
    assert_eq!(
        pane_activity(signals(CliAgentSignal::Untracked, None, started)),
        TabActivity::Idle
    );
}

#[test]
fn warp_agent_statuses_map_to_activity() {
    let cases = [
        (ConversationStatus::InProgress, WORKING_NOW),
        (ConversationStatus::TransientError, WORKING_NOW),
        (
            ConversationStatus::Blocked {
                blocked_action: "rm -rf build".to_owned(),
            },
            TabActivity::NeedsAttention,
        ),
        (ConversationStatus::Success, TabActivity::Idle),
        (ConversationStatus::Error, TabActivity::Idle),
        (ConversationStatus::Cancelled, TabActivity::Idle),
        (ConversationStatus::WaitingForEvents, TabActivity::Idle),
    ];
    for (status, expected) in cases {
        let activity = pane_activity(signals(CliAgentSignal::None, Some(&status), None));
        assert_eq!(activity, expected, "{status:?}");
    }
}

#[test]
fn running_command_is_revealed_after_delay() {
    let started = Instant::now();
    assert_eq!(
        pane_activity(signals(CliAgentSignal::None, None, Some(started))),
        TabActivity::Working {
            visible_from: Some(started + COMMAND_REVEAL_DELAY)
        }
    );
    assert_eq!(
        pane_activity(signals(CliAgentSignal::None, None, None)),
        TabActivity::Idle
    );
}

#[test]
fn needs_attention_wins_across_panes() {
    let started = Instant::now();
    let panes = [
        TabActivity::Working {
            visible_from: Some(started),
        },
        TabActivity::NeedsAttention,
        TabActivity::Idle,
    ];
    assert_eq!(tab_activity(true, true, panes), TabActivity::NeedsAttention);
}

#[test]
fn earliest_reveal_wins_across_working_panes() {
    let started = Instant::now();
    let later = started + COMMAND_REVEAL_DELAY;
    let delayed = |at| TabActivity::Working {
        visible_from: Some(at),
    };
    assert_eq!(
        tab_activity(true, true, [delayed(later), delayed(started)]),
        delayed(started)
    );
    assert_eq!(
        tab_activity(true, true, [delayed(later), WORKING_NOW]),
        WORKING_NOW
    );
    assert_eq!(tab_activity(true, true, []), TabActivity::Idle);
}

#[test]
fn setting_off_hides_indicator() {
    assert_eq!(
        tab_activity(true, false, [WORKING_NOW, TabActivity::NeedsAttention]),
        TabActivity::Idle
    );
}

#[test]
fn flag_off_hides_indicator() {
    assert_eq!(
        tab_activity(false, true, [WORKING_NOW, TabActivity::NeedsAttention]),
        TabActivity::Idle
    );
}
