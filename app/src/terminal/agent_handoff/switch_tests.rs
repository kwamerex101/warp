use std::path::PathBuf;

use super::*;

const HANDOFF: &str = "/state/handoffs/h.md";

fn started() -> AgentSwitch {
    let mut switch = AgentSwitch::default();
    let effects = switch.handle(SwitchInput::Start {
        from: HandoffAgent::Claude,
        to: HandoffAgent::Codex,
        launch_command: "codex".to_owned(),
    });
    assert_eq!(effects, vec![SwitchEffect::PrepareHandoff]);
    switch
}

fn timer_token(effects: &[SwitchEffect], expected: Duration) -> u64 {
    effects
        .iter()
        .find_map(|effect| match effect {
            SwitchEffect::StartTimer { token, after } if *after == expected => Some(*token),
            _ => None,
        })
        .expect("timer effect")
}

/// Started, prepared and the exit command sent; returns the exit timer's token.
fn exiting() -> (AgentSwitch, u64) {
    let mut switch = started();
    let effects = switch.handle(SwitchInput::Prepared(Ok(PathBuf::from(HANDOFF))));
    assert_eq!(effects[0], SwitchEffect::SendExitCommand("/exit"));
    let token = timer_token(&effects, EXIT_GRACE);
    (switch, token)
}

fn assert_launches(effects: &[SwitchEffect]) -> u64 {
    assert_eq!(
        effects[0],
        SwitchEffect::Launch {
            command: "codex".to_owned()
        }
    );
    timer_token(effects, LAUNCH_TIMEOUT)
}

#[test]
fn clean_exit_launches_and_prefills() {
    let (mut switch, _) = exiting();
    let launch_token = assert_launches(&switch.handle(SwitchInput::AgentExited));

    // Another agent registering doesn't count.
    assert!(
        switch
            .handle(SwitchInput::SessionStarted(HandoffAgent::Claude))
            .is_empty()
    );
    let effects = switch.handle(SwitchInput::SessionStarted(HandoffAgent::Codex));
    let settle_token = timer_token(&effects, SETTLE_DELAY);
    // The launch timeout no longer applies.
    assert!(
        switch
            .handle(SwitchInput::Timeout {
                token: launch_token
            })
            .is_empty()
    );
    assert_eq!(
        switch.handle(SwitchInput::Timeout {
            token: settle_token
        }),
        vec![SwitchEffect::PrefillRichInput {
            handoff: PathBuf::from(HANDOFF)
        }]
    );
    assert_eq!(switch.phase(), &SwitchPhase::Idle);
}

#[test]
fn ctrl_c_fallback_then_exit() {
    let (mut switch, exit_token) = exiting();
    let effects = switch.handle(SwitchInput::Timeout { token: exit_token });
    assert_eq!(effects[0], SwitchEffect::SendCtrlC);
    timer_token(&effects, EXIT_GRACE);
    assert!(matches!(
        switch.phase(),
        SwitchPhase::Exiting {
            stage: ExitStage::CtrlC,
            ..
        }
    ));
    // The first timer firing again is stale.
    assert!(
        switch
            .handle(SwitchInput::Timeout { token: exit_token })
            .is_empty()
    );
    assert_launches(&switch.handle(SwitchInput::AgentExited));
}

#[test]
fn stuck_agent_offers_force_quit() {
    let (mut switch, exit_token) = exiting();
    let effects = switch.handle(SwitchInput::Timeout { token: exit_token });
    let ctrl_c_token = timer_token(&effects, EXIT_GRACE);
    assert!(
        switch
            .handle(SwitchInput::Timeout {
                token: ctrl_c_token
            })
            .is_empty()
    );
    assert!(matches!(
        switch.phase(),
        SwitchPhase::Stuck {
            force_quit_sent: false,
            ..
        }
    ));

    assert_eq!(
        switch.handle(SwitchInput::ForceQuit),
        vec![SwitchEffect::SendSigterm]
    );
    assert!(matches!(
        switch.phase(),
        SwitchPhase::Stuck {
            force_quit_sent: true,
            ..
        }
    ));
    assert_launches(&switch.handle(SwitchInput::AgentExited));
}

#[test]
fn stuck_agent_can_be_left_running() {
    let (mut switch, exit_token) = exiting();
    let effects = switch.handle(SwitchInput::Timeout { token: exit_token });
    switch.handle(SwitchInput::Timeout {
        token: timer_token(&effects, EXIT_GRACE),
    });
    assert!(switch.handle(SwitchInput::Dismiss).is_empty());
    assert_eq!(switch.phase(), &SwitchPhase::Idle);
}

#[test]
fn force_quit_is_only_sent_when_stuck() {
    let (mut switch, _) = exiting();
    assert!(switch.handle(SwitchInput::ForceQuit).is_empty());
}

#[test]
fn missing_target_fails_without_exiting() {
    let mut switch = started();
    let effects = switch.handle(SwitchInput::Prepared(Err(PrepareError::TargetNotInstalled)));
    assert_eq!(
        effects,
        vec![SwitchEffect::Fail(
            "Codex isn't installed, or isn't on your shell's PATH.".to_owned()
        )]
    );
    assert_eq!(switch.phase(), &SwitchPhase::Idle);
}

#[test]
fn write_failure_fails_without_exiting() {
    let mut switch = started();
    let effects = switch.handle(SwitchInput::Prepared(Err(PrepareError::Failed(
        "disk full".to_owned(),
    ))));
    assert_eq!(
        effects,
        vec![SwitchEffect::Fail(
            "Couldn't write the handoff: disk full".to_owned()
        )]
    );
}

#[test]
fn agent_quitting_while_preparing_skips_the_exit() {
    let mut switch = started();
    assert!(switch.handle(SwitchInput::AgentExited).is_empty());
    assert_launches(&switch.handle(SwitchInput::Prepared(Ok(PathBuf::from(HANDOFF)))));
}

#[test]
fn launch_timeout_names_the_handoff() {
    let (mut switch, _) = exiting();
    let token = assert_launches(&switch.handle(SwitchInput::AgentExited));
    assert_eq!(
        switch.handle(SwitchInput::Timeout { token }),
        vec![SwitchEffect::Fail(format!(
            "Codex didn't start. The handoff is in {HANDOFF}."
        ))]
    );
}

#[test]
fn ignores_a_second_start_and_switching_to_the_same_agent() {
    let mut switch = started();
    assert!(
        switch
            .handle(SwitchInput::Start {
                from: HandoffAgent::Claude,
                to: HandoffAgent::Codex,
                launch_command: "codex".to_owned(),
            })
            .is_empty()
    );

    let mut idle = AgentSwitch::default();
    assert!(
        idle.handle(SwitchInput::Start {
            from: HandoffAgent::Codex,
            to: HandoffAgent::Codex,
            launch_command: "codex".to_owned(),
        })
        .is_empty()
    );
    assert!(!idle.is_active());
}

#[test]
fn agent_without_exit_command_goes_straight_to_ctrl_c() {
    let mut switch = AgentSwitch::default();
    switch.handle(SwitchInput::Start {
        from: HandoffAgent::Antigravity,
        to: HandoffAgent::Claude,
        launch_command: "claude".to_owned(),
    });
    let effects = switch.handle(SwitchInput::Prepared(Ok(PathBuf::from(HANDOFF))));
    assert_eq!(effects[0], SwitchEffect::SendCtrlC);
    let token = timer_token(&effects, EXIT_GRACE);
    // The Ctrl-C stage timing out leaves the switch stuck for a force quit.
    assert!(switch.handle(SwitchInput::Timeout { token }).is_empty());
    assert!(matches!(
        switch.phase(),
        SwitchPhase::Stuck {
            force_quit_sent: false,
            ..
        }
    ));
}
