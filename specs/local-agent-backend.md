# Local agent backend (Claude Code and Codex, no Warp server)

Personal `local_only_no_account` build. The agent view's conversations run on the user's local `claude` and `codex` CLIs through their own subscriptions, with no Warp account and no Warp server.

## Verified facts (2026-12-08)

- `claude-agent-acp` 0.115.1 (npm `@agentclientprotocol/claude-agent-acp`, at `/opt/homebrew/bin`) completes an ACP turn with the user's Claude login. `authMethods` is empty.
- `codex-acp` 0.16.0 handshakes, but every model fails with `model_not_in_accessible_catalog` for ChatGPT accounts. It is not usable.
- `codex exec --json --skip-git-repo-check -s <sandbox> "<prompt>"` (codex-cli 0.174, symlinked at `~/.local/bin/codex`) works with the ChatGPT login. It emits JSONL: `thread.started {thread_id}`, `turn.started`, `item.started|item.completed {item: {type, text, ...}}`, `turn.completed`. Follow-ups use `codex exec resume <thread_id> --json "<prompt>"`.

## Design

The ACP harness in `app/src/ai/agent_sdk/driver/harness/acp/` already has a server-free core:
- `AcpConnection::new(reader, writer, handler, background)` speaks JSON-RPC over any async stream.
- `AcpTurnMapper` turns `session/update` into MAA `ClientAction`s.
- `TurnDriver` runs turns, follow-ups, cancels and steering, and only talks to the `TurnHost` and `TurnTelemetry` traits.
- `BlocklistAIController::begin_external_harness_turn` / `apply_external_harness_event` / the prompt and cancel sinks render a harness-driven conversation as normal agent blocks, minting a local ID when there is no server token.

Only the wrapper needs Warp's server: `oz agent run`, `bind_server_conversation`, the task ID, inbox, transcript and snapshot uploads. We bypass the wrapper and reuse the core.

### Pieces

1. **`acp/local.rs`, `LocalAcpSession`** (new, inside `acp` so `pub(super)` items are reachable):
   - Spawns the agent with `tokio::process::Command` (stdin and stdout piped, stderr to the log), or for Codex an in-process shim (piece 2) over `tokio::io::duplex`.
   - Runs `initialize`, then `open_session` with a new-session plan and the pane's cwd, with no MCP servers for now.
   - Builds `GuiTurnHost` (piece 3), calls `begin_turn`, installs the controller's prompt and cancel sinks, applies `mapper.initial_actions` for the first prompt, and spawns `TurnDriver::run` with no inbox, no attachments download, no boundary snapshot and no save requests.
   - Uses a no-op `TurnTelemetry`.
   - Answers permission and fs requests the same way as `agent_request_handler`, evaluating `PolicyRequest` against the pane's controller (`controller.terminal_surface_id`) through the controller spawner.
   - Closes the connection and kills the process when the turn driver stops, or when the controller or pane drops.
2. **`acp/codex_exec_shim.rs`**: an in-process ACP agent for Codex.
   - Answers `initialize` and `session/new`.
   - For each `session/prompt`, runs `codex exec --json` (first turn) or `codex exec resume <thread_id> --json` (later turns) in the session cwd.
   - Translates the JSONL into `session/update` notifications: `agent_message` becomes `agent_message_chunk`; command, file-change and MCP items become `tool_call` / `tool_call_update` with status; reasoning becomes `agent_thought_chunk`.
   - Answers the prompt with `stopReason: end_turn`, or `cancelled` after `session/cancel` (kill the child process).
   - Sandbox: `-s workspace-write`, never `--dangerously-bypass-approvals-and-sandbox`.
3. **`GuiTurnHost`**: a `TurnHost` over `ModelSpawner<BlocklistAIController>`, mirroring `DriverTurnHost`'s controller calls.
   - `on_prompt_submitted`: no-op.
   - `capture_snapshot`: `Ok(None)`.
   - `interrupt_terminal`: no-op (the agent is not a terminal block).
4. **Routing** in `BlocklistAIController::send_query` (`controller.rs` ~821), after slash-command handling, when `FeatureFlag::LocalOnlyNoAccount` is on and the local agent backend setting is Claude or Codex:
   - If a live external-harness prompt sink owns the target conversation, send an `ExternalHarnessPrompt` to it.
   - Otherwise bind a native prompt conversation and start a `LocalAcpSession` with the query as the opening prompt.
   - Cancel goes through the existing `cancel_via_external_harness`.
5. **Settings and AI gating** (flag on):
   - `AISettings::is_any_ai_enabled` ignores login and anonymity, keeping the stored toggle and the remote-session org policy.
   - Server-backed AI features are forced off: AI command search, prompt suggestions, next-command and AI autosuggestions, code indexing, voice, model pickers, credits UI. Each is found and gated at its getter.
   - A new setting, `local_agent_backend: Claude | Codex` (default Claude), is shown on the Third-party CLI agents settings page.

### Out of scope for the first version

- Persisting local conversations across restarts.
- MCP server forwarding.
- Image attachments.
- Warp's diff-accept UI for agent edits (they show as tool output).
- AI command search on local CLIs.

## Tasks

- A (opus): pieces 1 and 3, plus unit tests with a scripted agent (`testdata/fake_agent.mjs` exists).
- B (opus): piece 2, plus unit tests that feed recorded `codex exec` JSONL.
- C (sonnet): piece 5.
- D (opus, after A, B, C): piece 4, wiring, end-to-end check.
- Then: build, sign, install, and check in the app with real Claude and Codex.
