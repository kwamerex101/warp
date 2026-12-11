//! Sends the pane's agent prompts to a local CLI agent instead of Warp's server, in the
//! `LocalOnlyNoAccount` build.
//!
//! The agent ([`AISettings::local_agent_backend`]: Claude Code through its ACP adapter, or Codex
//! through the in-process `codex exec` shim) runs as a [`LocalAcpSession`] that owns the
//! controller's native prompt conversation and its external-harness prompt and cancel sinks.
//! A prompt for that conversation goes to the running agent, which steers or follows up as the
//! turn driver decides; any other prompt starts a new session, which ends the one before it.
//! Cancelling goes through the existing [`BlocklistAIController::cancel_via_external_harness`].
use std::path::PathBuf;

use ai::hooks::PromptProvenance;
use ai_types::AIConversationId;
use cloud_object_models::HarnessModelConfig;
use futures::FutureExt as _;
use warp_cli::agent::Harness;
use warpui::{AppContext, ModelContext, SingletonEntity};

use super::external_harness::ExternalHarnessPrompt;
use super::response_stream::ResponseStreamId;
use super::slash_command::SlashCommandRequest;
use super::{BlocklistAIController, BlocklistAIControllerEvent, active_base_model_id};
use crate::ai::agent::CancellationReason;
use crate::ai::agent::conversation::ConversationDriver;
use crate::ai::agent_sdk::driver::harness::acp::{
    CodexExecConfig, CodexSandbox, LocalAcpSession, LocalAgentLaunch, resolve_codex_program,
    run_codex_exec_agent,
};
use crate::ai::blocklist::{BlocklistAIHistoryModel, QueuedQueryId, QueuedQueryModel};
use crate::ai::local_agent_models::load_codex_catalog;
use crate::settings::{AISettings, LocalAgentBackend};
use crate::workspaces::user_workspaces::ResolvedTeamScope;

const CODEX_NOT_FOUND: &str =
    "Codex CLI not found. Install it or open the ChatGPT app once so its codex CLI is available.";

/// Where a prompt for a conversation goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LocalAgentRoute {
    /// To the session that owns the conversation, as a follow-up (or a steer mid-turn).
    FollowUp,
    /// To a new session started for the conversation, which ends any session before it.
    StartSession,
}

/// Picks the route for a prompt. `session_backend` is the backend of the session that owns the
/// prompt's conversation, if a live one does; `selected` is the backend the settings name now.
/// A backend change takes effect at the next prompt the owning session is idle for: a prompt
/// during a running turn still goes to the agent running it.
pub(super) fn local_agent_route(
    session_backend: Option<LocalAgentBackend>,
    selected: LocalAgentBackend,
    turn_running: bool,
) -> LocalAgentRoute {
    match session_backend {
        Some(backend) if backend == selected || turn_running => LocalAgentRoute::FollowUp,
        Some(_) | None => LocalAgentRoute::StartSession,
    }
}

impl BlocklistAIController {
    /// The text to hand a local agent for `query`, or `None` when the query keeps the
    /// usual path: a slash command handled by the query flow, or an empty query. A prompt an
    /// agent hook asked for is never read as a slash command, as in `send_query`.
    pub(super) fn local_agent_prompt(
        &self,
        query: &str,
        queued_query_id: Option<QueuedQueryId>,
        conversation_id: AIConversationId,
        ctx: &AppContext,
    ) -> Option<String> {
        if query.trim().is_empty() {
            return None;
        }
        let is_hook_follow_up = queued_query_id.is_some_and(|query_id| {
            QueuedQueryModel::as_ref(ctx).provenance_for(conversation_id, query_id)
                != PromptProvenance::User
        });
        if !is_hook_follow_up && SlashCommandRequest::from_query(query).is_some() {
            return None;
        }
        Some(query.to_owned())
    }

    /// Sends `prompt` for `conversation_id` to the local agent: to the running session when it
    /// owns the conversation, otherwise to a new session started for it.
    pub(super) fn send_query_to_local_agent(
        &mut self,
        prompt: String,
        conversation_id: AIConversationId,
        is_queued_prompt: bool,
        ctx: &mut ModelContext<Self>,
    ) {
        let selected = AISettings::as_ref(ctx).local_agent_backend();
        let turn_running = BlocklistAIHistoryModel::as_ref(ctx)
            .conversation(&conversation_id)
            .is_some_and(|conversation| conversation.status().is_in_progress());
        let session_backend = self
            .local_agent_owns_conversation(conversation_id, ctx)
            .then_some(self.local_agent_backend)
            .flatten();
        let mut route = local_agent_route(session_backend, selected, turn_running);
        if route == LocalAgentRoute::FollowUp {
            let participant_id = self.get_sharer_participant_id().unwrap_or_default();
            let follow_up = ExternalHarnessPrompt::local(prompt.clone(), participant_id);
            let sent = self
                .external_harness_prompt_sink
                .as_ref()
                .is_some_and(|sink| sink.try_send(follow_up).is_ok());
            if !sent {
                // The agent left between the check and the send.
                route = LocalAgentRoute::StartSession;
            }
        }
        if route == LocalAgentRoute::StartSession {
            self.start_local_agent_session(prompt, conversation_id, selected, ctx);
        }
        self.emit_local_agent_request_sent(is_queued_prompt, ctx);
    }

    /// Whether a live local session owns `conversation_id`'s turns.
    fn local_agent_owns_conversation(
        &self,
        conversation_id: AIConversationId,
        ctx: &AppContext,
    ) -> bool {
        self.native_prompt_conversation_id == Some(conversation_id)
            && self
                .external_harness_prompt_sink
                .as_ref()
                .is_some_and(|sink| !sink.is_closed())
            && BlocklistAIHistoryModel::as_ref(ctx)
                .conversation(&conversation_id)
                .is_some_and(|conversation| {
                    conversation.driver() == ConversationDriver::ExternalHarness
                })
    }

    fn start_local_agent_session(
        &mut self,
        prompt: String,
        conversation_id: AIConversationId,
        backend: LocalAgentBackend,
        ctx: &mut ModelContext<Self>,
    ) {
        // As `send_query` does, a new prompt cuts short the conversation running in this pane.
        // When a local agent runs it, the agent is interrupted through its cancel sink.
        if let Some(active_conversation_id) =
            BlocklistAIHistoryModel::as_ref(ctx).active_conversation_id(self.terminal_surface_id)
        {
            let reason = CancellationReason::FollowUpSubmitted {
                is_for_same_conversation: active_conversation_id == conversation_id,
            };
            self.cancel_conversation_progress(active_conversation_id, reason, ctx);
        }
        // Dropping the sinks ends the earlier session once its turn is over, so it can never
        // answer into the conversation the new session opens a turn on.
        self.unbind_native_prompt_conversation(ctx);
        self.bind_native_prompt_conversation(Some(conversation_id), ctx);

        let (model, effort) = AISettings::as_ref(ctx).local_agent_model_and_effort(backend);
        let launch = local_agent_launch(
            backend,
            self.local_agent_cwd(ctx),
            model.to_owned(),
            effort.to_owned(),
        );
        match LocalAcpSession::start(launch, prompt, self, ctx) {
            Ok(_) => self.local_agent_backend = Some(backend),
            Err(error) => {
                log::error!("Could not start the local {backend:?} agent: {error:#}");
            }
        }
    }

    /// The pane's working directory when it is a local directory, else the home directory.
    fn local_agent_cwd(&self, ctx: &AppContext) -> PathBuf {
        self.active_session
            .as_ref(ctx)
            .current_working_directory()
            .map(PathBuf::from)
            .filter(|cwd| cwd.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Tells the input (which clears its buffer) and other subscribers that the prompt went out,
    /// as a request to Warp's agent would.
    fn emit_local_agent_request_sent(&self, is_queued_prompt: bool, ctx: &mut ModelContext<Self>) {
        let scope = ResolvedTeamScope::from_scope(&self.team_context(ctx));
        let model_id = active_base_model_id(&scope, self.terminal_surface_id, ctx);
        ctx.emit(BlocklistAIControllerEvent::SentRequest {
            contains_user_query: true,
            is_queued_prompt,
            model_id,
            stream_id: ResponseStreamId::unassigned(),
        });
    }
}

/// The launch for `backend` with the user's saved `model` and `effort` (empty for the agent's
/// default). A saved value the agent no longer offers falls back to its default.
fn local_agent_launch(
    backend: LocalAgentBackend,
    cwd: PathBuf,
    model: String,
    effort: String,
) -> LocalAgentLaunch {
    match backend {
        LocalAgentBackend::Claude => {
            LocalAgentLaunch::claude(cwd, claude_model_config(model, effort))
        }
        LocalAgentBackend::Codex => match resolve_codex_program() {
            Some(codex_program) => LocalAgentLaunch::in_process(
                Harness::Codex,
                cwd,
                Box::new(move |stream| {
                    async move {
                        // Read here, off the main thread, from Codex's own model cache.
                        let selection = load_codex_catalog().resolve(&model, &effort);
                        let config = CodexExecConfig {
                            codex_program,
                            sandbox: CodexSandbox::WorkspaceWrite,
                            model: selection.model,
                            reasoning_effort: selection.effort,
                        };
                        run_codex_exec_agent(stream, config).await
                    }
                    .boxed()
                }),
            ),
            None => LocalAgentLaunch::unavailable(Harness::Codex, cwd, CODEX_NOT_FOUND.to_owned()),
        },
    }
}

/// Claude's saved model and effort for its adapter, which checks them against what it offers.
fn claude_model_config(model: String, effort: String) -> Option<HarnessModelConfig> {
    if model.is_empty() && effort.is_empty() {
        return None;
    }
    Some(HarnessModelConfig {
        model_id: model,
        reasoning_level: Some(effort).filter(|effort| !effort.is_empty()),
    })
}

#[cfg(test)]
#[path = "local_agent_tests.rs"]
mod tests;
