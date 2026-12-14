//! Runs an agent switch in a pane: feeds `terminal::agent_handoff::switch` what happens in the
//! terminal and carries out the effects it returns.

use std::time::{Duration, SystemTime};

use warp_features::FeatureFlag;
use warpui::r#async::Timer;
use warpui::{SingletonEntity, ViewContext};

use super::TerminalView;
use crate::terminal::agent_handoff::switch::{SwitchEffect, SwitchInput};
use crate::terminal::agent_handoff::{
    self, AgentHandoffModel, AgentSwitchRequest, HandoffAgent, HistoryEntry, PrepareRequest,
    commands, prepare_handoff,
};
use crate::terminal::cli_agent_sessions::{
    CLIAgentInputEntrypoint, CLIAgentRichInputCloseReason, CLIAgentSessionsModel,
    CLIAgentSessionsModelEvent,
};
use crate::terminal::local_shell::LocalShellState;
use crate::view_components::DismissibleToast;
use crate::workspace::ToastStack;

/// Lets the exit command land as typed text before Enter, so neither agent treats the two as
/// one paste.
const EXIT_ENTER_DELAY: Duration = Duration::from_millis(300);
const CTRL_C_GAP: Duration = Duration::from_millis(300);
const CTRL_C: u8 = 0x03;

impl TerminalView {
    pub(super) fn register_agent_handoff_subscriptions(&mut self, ctx: &mut ViewContext<Self>) {
        if !agent_handoff::is_enabled() {
            return;
        }
        let view_id = self.view_id;
        let sessions = CLIAgentSessionsModel::handle(ctx);
        ctx.subscribe_to_model(&sessions, move |me, _, event, ctx| {
            if event.terminal_view_id() != view_id
                || !AgentHandoffModel::as_ref(ctx).is_switching(view_id)
            {
                return;
            }
            let input = match event {
                CLIAgentSessionsModelEvent::Ended { .. } => SwitchInput::AgentExited,
                CLIAgentSessionsModelEvent::Started { agent, .. } => {
                    match HandoffAgent::from_cli_agent(*agent) {
                        Some(agent) => SwitchInput::SessionStarted(agent),
                        None => return,
                    }
                }
                CLIAgentSessionsModelEvent::StatusChanged { .. }
                | CLIAgentSessionsModelEvent::InputSessionChanged { .. }
                | CLIAgentSessionsModelEvent::SessionUpdated { .. } => return,
            };
            me.feed_agent_switch(input, ctx);
        });
    }

    pub(in crate::terminal) fn handle_agent_switch_request(
        &mut self,
        request: AgentSwitchRequest,
        ctx: &mut ViewContext<Self>,
    ) {
        match request {
            AgentSwitchRequest::SwitchTo(target) => self.start_agent_switch(target, ctx),
            AgentSwitchRequest::ForceQuit => self.feed_agent_switch(SwitchInput::ForceQuit, ctx),
            AgentSwitchRequest::Dismiss => self.feed_agent_switch(SwitchInput::Dismiss, ctx),
        }
    }

    pub(super) fn switch_to_other_cli_agent(&mut self, ctx: &mut ViewContext<Self>) {
        let current = CLIAgentSessionsModel::as_ref(ctx)
            .session(self.view_id)
            .and_then(|session| HandoffAgent::from_cli_agent(session.agent));
        if let Some(current) = current {
            self.start_agent_switch(current.default_switch_target(), ctx);
        }
    }

    fn start_agent_switch(&mut self, target: HandoffAgent, ctx: &mut ViewContext<Self>) {
        let view_id = self.view_id;
        if !agent_handoff::is_enabled() || AgentHandoffModel::as_ref(ctx).is_switching(view_id) {
            return;
        }
        let Some(session) = CLIAgentSessionsModel::as_ref(ctx).session(view_id) else {
            return;
        };
        let Some(from) = HandoffAgent::from_cli_agent(session.agent) else {
            return;
        };
        if from == target {
            return;
        }
        let context = session.session_context.clone();
        let saved_draft = session.draft_text.clone();
        let unsent_text = if self.has_active_cli_agent_input_session(ctx) {
            Some(self.input.as_ref(ctx).buffer_text(ctx))
        } else {
            saved_draft
        };

        let (block_started_at, block_pwd) = {
            let model = self.model.lock();
            let block = model.block_list().active_block();
            (
                block.start_ts().map(|start| SystemTime::from(*start)),
                block.pwd().cloned(),
            )
        };
        let Some(cwd) = context.cwd.clone().or(block_pwd) else {
            self.show_agent_switch_error(
                "Couldn't tell which folder the agent is running in.",
                ctx,
            );
            return;
        };
        // Without a start time, any transcript in the folder may be the one.
        let agent_started_at = block_started_at.unwrap_or(SystemTime::UNIX_EPOCH);

        let handoff_model = AgentHandoffModel::as_ref(ctx);
        let resume_session = handoff_model
            .resume_session(view_id, target)
            .map(str::to_owned);
        let digest_since = handoff_model
            .was_resumed(view_id, from)
            .then_some(agent_started_at);
        let launch_command = commands::launch_command(target, resume_session.as_deref());

        let request = PrepareRequest {
            from,
            to: target,
            cwd,
            session_id: context.session_id,
            transcript_path: context.transcript_path.map(Into::into),
            agent_started_at,
            digest_since,
            home: dirs::home_dir(),
            handoffs_dir: agent_handoff::handoffs_dir(),
        };
        AgentHandoffModel::handle(ctx).update(ctx, |model, _| {
            model.begin(view_id, request, resume_session.is_some(), unsent_text);
        });
        self.feed_agent_switch(
            SwitchInput::Start {
                from,
                to: target,
                launch_command,
            },
            ctx,
        );
    }

    fn feed_agent_switch(&mut self, input: SwitchInput, ctx: &mut ViewContext<Self>) {
        let view_id = self.view_id;
        let effects = AgentHandoffModel::handle(ctx)
            .update(ctx, |model, ctx| model.apply(view_id, input, ctx));
        for effect in effects {
            self.run_agent_switch_effect(effect, ctx);
        }
    }

    fn run_agent_switch_effect(&mut self, effect: SwitchEffect, ctx: &mut ViewContext<Self>) {
        let view_id = self.view_id;
        match effect {
            SwitchEffect::PrepareHandoff => {
                let Some(request) = AgentHandoffModel::handle(ctx)
                    .update(ctx, |model, _| model.take_prepare_request(view_id))
                else {
                    return;
                };
                let from = request.from;
                let interactive_path = LocalShellState::interactive_path_env_var(ctx);
                ctx.spawn(
                    prepare_handoff(request, interactive_path),
                    move |me, result, ctx| {
                        let input = match result {
                            Ok(prepared) => {
                                AgentHandoffModel::handle(ctx).update(ctx, |model, _| {
                                    model.record_left_session(
                                        view_id,
                                        HistoryEntry {
                                            agent: from,
                                            session_id: prepared.session_id,
                                            transcript_path: prepared.transcript_path,
                                            last_handoff: prepared.handoff.clone(),
                                        },
                                    );
                                });
                                SwitchInput::Prepared(Ok(prepared.handoff))
                            }
                            Err(error) => SwitchInput::Prepared(Err(error)),
                        };
                        me.feed_agent_switch(input, ctx);
                    },
                );
            }
            SwitchEffect::SendExitCommand(command) => {
                self.close_cli_agent_rich_input(CLIAgentRichInputCloseReason::Other, ctx);
                self.write_user_bytes_to_pty(command.as_bytes().to_vec(), ctx);
                ctx.spawn(Timer::after(EXIT_ENTER_DELAY), |me, _, ctx| {
                    me.write_user_bytes_to_pty(b"\r".to_vec(), ctx);
                });
            }
            SwitchEffect::SendCtrlC => {
                self.close_cli_agent_rich_input(CLIAgentRichInputCloseReason::Other, ctx);
                self.write_user_bytes_to_pty(vec![CTRL_C], ctx);
                ctx.spawn(Timer::after(CTRL_C_GAP), |me, _, ctx| {
                    me.write_user_bytes_to_pty(vec![CTRL_C], ctx);
                });
            }
            SwitchEffect::StartTimer { token, after } => {
                ctx.spawn(Timer::after(after), move |me, _, ctx| {
                    me.feed_agent_switch(SwitchInput::Timeout { token }, ctx);
                });
            }
            SwitchEffect::Launch { command } => {
                AgentHandoffModel::handle(ctx).update(ctx, |model, _| model.mark_launched(view_id));
                self.execute_command_or_set_pending(&command, ctx);
            }
            SwitchEffect::PrefillRichInput { handoff } => {
                let unsent = AgentHandoffModel::handle(ctx)
                    .update(ctx, |model, _| model.take_unsent_text(view_id));
                let text = commands::rich_input_prefill(&handoff, unsent.as_deref());
                if !FeatureFlag::CLIAgentRichInput.is_enabled() {
                    self.show_agent_switch_error(
                        format!("The handoff is in {}.", handoff.display()),
                        ctx,
                    );
                } else if self.has_active_cli_agent_input_session(ctx) {
                    self.input.update(ctx, |input, ctx| {
                        input.insert_into_cli_agent_rich_input(&text, ctx);
                    });
                } else {
                    // Opening restores the saved draft into the editor.
                    CLIAgentSessionsModel::handle(ctx)
                        .update(ctx, |sessions, _| sessions.set_draft(view_id, text));
                    self.open_cli_agent_rich_input(CLIAgentInputEntrypoint::AgentHandoff, ctx);
                }
            }
            SwitchEffect::SendSigterm => {
                if let Err(message) = self.terminate_foreground_job() {
                    self.show_agent_switch_error(message, ctx);
                }
            }
            SwitchEffect::Fail(message) => self.show_agent_switch_error(message, ctx),
        }
    }

    /// Sends SIGTERM to the pty's foreground process group, which must not be the shell.
    #[cfg(unix)]
    fn terminate_foreground_job(&self) -> Result<(), String> {
        const NOT_FOUND: &str = "Couldn't find the agent's process.";
        let (shell_pid, pty_fd) = {
            let model = self.model.lock();
            let info = model.shell_process_info().ok_or(NOT_FOUND)?;
            (info.pid, info.pty_leader_fd.ok_or(NOT_FOUND)?)
        };
        // SAFETY: `tcgetpgrp` only reads terminal state for `pty_fd`; a stale descriptor makes
        // it fail or name an unrelated group, which the ancestry check below rejects.
        let pgid = unsafe { libc::tcgetpgrp(pty_fd) };
        if pgid <= 0 || pgid as u32 == shell_pid || !is_descendant_of(pgid as u32, shell_pid) {
            return Err(NOT_FOUND.to_owned());
        }
        // SAFETY: signals the process group just validated to be the shell's foreground job.
        if unsafe { libc::kill(-pgid, libc::SIGTERM) } != 0 {
            return Err(format!(
                "Couldn't stop the agent: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[cfg(not(unix))]
    fn terminate_foreground_job(&self) -> Result<(), String> {
        Err("Force quit isn't supported on this platform.".to_owned())
    }

    fn show_agent_switch_error(&self, message: impl Into<String>, ctx: &mut ViewContext<Self>) {
        let window_id = ctx.window_id();
        let message = message.into();
        ToastStack::handle(ctx).update(ctx, |toast_stack, ctx| {
            toast_stack.add_ephemeral_toast(DismissibleToast::error(message), window_id, ctx);
        });
    }
}

#[cfg(unix)]
fn is_descendant_of(pid: u32, ancestor: u32) -> bool {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let mut current = Pid::from_u32(pid);
    // Bounded in case of a parent cycle from pid reuse.
    for _ in 0..64 {
        let Some(parent) = system.process(current).and_then(|process| process.parent()) else {
            return false;
        };
        if parent.as_u32() == ancestor {
            return true;
        }
        current = parent;
    }
    false
}
