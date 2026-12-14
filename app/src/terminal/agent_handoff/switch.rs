//! The agent switch as a pure state machine: inputs in, effects out. The terminal view runs the
//! effects and feeds back what happened.

use std::path::PathBuf;
use std::time::Duration;

use super::HandoffAgent;
use super::commands::exit_command;

/// How long the agent gets to exit after the exit command, and again after Ctrl-C.
pub const EXIT_GRACE: Duration = Duration::from_secs(5);
/// How long the target gets to register its CLI agent session after launch.
pub const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Lets the target finish drawing its UI before the Rich Input opens over it.
pub const SETTLE_DELAY: Duration = Duration::from_millis(1_500);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStage {
    ExitCommand,
    CtrlC,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SwitchPhase {
    #[default]
    Idle,
    /// Writing the handoff file and checking the target is installed.
    Preparing {
        from: HandoffAgent,
        to: HandoffAgent,
        launch_command: String,
        /// The agent quit on its own while the handoff was being written.
        agent_exited: bool,
    },
    Exiting {
        from: HandoffAgent,
        to: HandoffAgent,
        launch_command: String,
        handoff: PathBuf,
        stage: ExitStage,
    },
    /// The agent ignored the exit command and Ctrl-C; the user may force quit it.
    Stuck {
        from: HandoffAgent,
        to: HandoffAgent,
        launch_command: String,
        handoff: PathBuf,
        force_quit_sent: bool,
    },
    Launching {
        to: HandoffAgent,
        handoff: PathBuf,
    },
    /// The target registered; waiting [`SETTLE_DELAY`] before opening the Rich Input.
    Settling {
        to: HandoffAgent,
        handoff: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareError {
    TargetNotInstalled,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchInput {
    Start {
        from: HandoffAgent,
        to: HandoffAgent,
        launch_command: String,
    },
    Prepared(Result<PathBuf, PrepareError>),
    /// The agent's command block finished.
    AgentExited,
    Timeout {
        token: u64,
    },
    /// A CLI agent session registered for the pane.
    SessionStarted(HandoffAgent),
    ForceQuit,
    Dismiss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchEffect {
    PrepareHandoff,
    /// Types the agent's exit command, then Enter.
    SendExitCommand(&'static str),
    /// Ctrl-C twice, a moment apart.
    SendCtrlC,
    StartTimer {
        token: u64,
        after: Duration,
    },
    Launch {
        command: String,
    },
    PrefillRichInput {
        handoff: PathBuf,
    },
    /// SIGTERM to the pane's foreground process group.
    SendSigterm,
    /// Ends the switch with an error the user sees.
    Fail(String),
}

#[derive(Debug, Default)]
pub struct AgentSwitch {
    phase: SwitchPhase,
    next_token: u64,
    /// Only the most recent timer counts; older ones fire into nothing.
    armed_token: Option<u64>,
}

impl AgentSwitch {
    pub fn phase(&self) -> &SwitchPhase {
        &self.phase
    }

    pub fn is_active(&self) -> bool {
        self.phase != SwitchPhase::Idle
    }

    pub fn handle(&mut self, input: SwitchInput) -> Vec<SwitchEffect> {
        let phase = std::mem::take(&mut self.phase);
        let (phase, effects) = self.transition(phase, input);
        self.phase = phase;
        if self.phase == SwitchPhase::Idle {
            self.armed_token = None;
        }
        effects
    }

    fn timer(&mut self, after: Duration) -> SwitchEffect {
        let token = self.next_token;
        self.next_token += 1;
        self.armed_token = Some(token);
        SwitchEffect::StartTimer { token, after }
    }

    fn is_armed(&self, token: u64) -> bool {
        self.armed_token == Some(token)
    }

    fn transition(
        &mut self,
        phase: SwitchPhase,
        input: SwitchInput,
    ) -> (SwitchPhase, Vec<SwitchEffect>) {
        match (phase, input) {
            (
                SwitchPhase::Idle,
                SwitchInput::Start {
                    from,
                    to,
                    launch_command,
                },
            ) if from != to => (
                SwitchPhase::Preparing {
                    from,
                    to,
                    launch_command,
                    agent_exited: false,
                },
                vec![SwitchEffect::PrepareHandoff],
            ),
            (
                SwitchPhase::Preparing {
                    from,
                    to,
                    launch_command,
                    ..
                },
                SwitchInput::AgentExited,
            ) => (
                SwitchPhase::Preparing {
                    from,
                    to,
                    launch_command,
                    agent_exited: true,
                },
                Vec::new(),
            ),
            (
                SwitchPhase::Preparing {
                    from,
                    to,
                    launch_command,
                    agent_exited,
                },
                SwitchInput::Prepared(result),
            ) => match result {
                Ok(handoff) if agent_exited => self.launch(to, launch_command, handoff),
                Ok(handoff) => {
                    let timer = self.timer(EXIT_GRACE);
                    let (stage, exit) = match exit_command(from) {
                        Some(command) => (
                            ExitStage::ExitCommand,
                            SwitchEffect::SendExitCommand(command),
                        ),
                        None => (ExitStage::CtrlC, SwitchEffect::SendCtrlC),
                    };
                    (
                        SwitchPhase::Exiting {
                            from,
                            to,
                            launch_command,
                            handoff,
                            stage,
                        },
                        vec![exit, timer],
                    )
                }
                Err(PrepareError::TargetNotInstalled) => (
                    SwitchPhase::Idle,
                    vec![SwitchEffect::Fail(format!(
                        "{} isn't installed, or isn't on your shell's PATH.",
                        to.display_name()
                    ))],
                ),
                Err(PrepareError::Failed(message)) => (
                    SwitchPhase::Idle,
                    vec![SwitchEffect::Fail(format!(
                        "Couldn't write the handoff: {message}"
                    ))],
                ),
            },
            (
                SwitchPhase::Exiting {
                    to,
                    launch_command,
                    handoff,
                    ..
                }
                | SwitchPhase::Stuck {
                    to,
                    launch_command,
                    handoff,
                    ..
                },
                SwitchInput::AgentExited,
            ) => self.launch(to, launch_command, handoff),
            (
                SwitchPhase::Exiting {
                    from,
                    to,
                    launch_command,
                    handoff,
                    stage,
                },
                SwitchInput::Timeout { token },
            ) if self.is_armed(token) => match stage {
                ExitStage::ExitCommand => {
                    let timer = self.timer(EXIT_GRACE);
                    (
                        SwitchPhase::Exiting {
                            from,
                            to,
                            launch_command,
                            handoff,
                            stage: ExitStage::CtrlC,
                        },
                        vec![SwitchEffect::SendCtrlC, timer],
                    )
                }
                ExitStage::CtrlC => {
                    self.armed_token = None;
                    (
                        SwitchPhase::Stuck {
                            from,
                            to,
                            launch_command,
                            handoff,
                            force_quit_sent: false,
                        },
                        Vec::new(),
                    )
                }
            },
            (
                SwitchPhase::Stuck {
                    from,
                    to,
                    launch_command,
                    handoff,
                    ..
                },
                SwitchInput::ForceQuit,
            ) => (
                SwitchPhase::Stuck {
                    from,
                    to,
                    launch_command,
                    handoff,
                    force_quit_sent: true,
                },
                vec![SwitchEffect::SendSigterm],
            ),
            (SwitchPhase::Stuck { .. }, SwitchInput::Dismiss) => (SwitchPhase::Idle, Vec::new()),
            (SwitchPhase::Launching { to, handoff }, SwitchInput::SessionStarted(agent))
                if agent == to =>
            {
                let timer = self.timer(SETTLE_DELAY);
                (SwitchPhase::Settling { to, handoff }, vec![timer])
            }
            (SwitchPhase::Launching { to, handoff }, SwitchInput::Timeout { token })
                if self.is_armed(token) =>
            {
                (
                    SwitchPhase::Idle,
                    vec![SwitchEffect::Fail(format!(
                        "{} didn't start. The handoff is in {}.",
                        to.display_name(),
                        handoff.display()
                    ))],
                )
            }
            (SwitchPhase::Settling { handoff, .. }, SwitchInput::Timeout { token })
                if self.is_armed(token) =>
            {
                (
                    SwitchPhase::Idle,
                    vec![SwitchEffect::PrefillRichInput { handoff }],
                )
            }
            (SwitchPhase::Settling { to, handoff }, SwitchInput::AgentExited) => (
                SwitchPhase::Idle,
                vec![SwitchEffect::Fail(format!(
                    "{} exited right after starting. The handoff is in {}.",
                    to.display_name(),
                    handoff.display()
                ))],
            ),
            (phase, _) => (phase, Vec::new()),
        }
    }

    fn launch(
        &mut self,
        to: HandoffAgent,
        command: String,
        handoff: PathBuf,
    ) -> (SwitchPhase, Vec<SwitchEffect>) {
        let timer = self.timer(LAUNCH_TIMEOUT);
        (
            SwitchPhase::Launching { to, handoff },
            vec![SwitchEffect::Launch { command }, timer],
        )
    }
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;
