# Local AI helper for small AI features

WarpOss (`FeatureFlag::LocalOnlyNoAccount`) has no Warp AI server. Several small "active AI"
features are therefore off. Their gate is `AISettings::is_active_ai_enabled`, which returns
false when `is_warp_ai_server_unavailable()` holds.

This spec routes those features to the user's local agent CLI, using the smallest and
cheapest model. It is a one-shot text completion: no tools, no session saved.

## Model choice

The model follows Settings → Third-party CLI agents → **Agent backend**
(`LocalAgentBackend` in `app/src/settings/ai.rs`).

| backend | command | model |
|---|---|---|
| Claude | `claude -p --model claude-haiku-5-5 --tools "" --no-session-persistence --output-format text --setting-sources user` (prompt on stdin) | Claude Haiku 5.5 |
| Codex | `codex exec -m gpt-6-luna --sandbox read-only --skip-git-repo-check --ephemeral -` (prompt on stdin; read the final message) | GPT-6-Luna, which `~/.codex/models_cache.json` describes as "Fast and affordable model for easier tasks" |

- **Fallback:** if the chosen CLI isn't installed, use the other one.
- **Verify flags:** check each flag with `claude --help` and `codex exec --help` before
  relying on it.
  - **Claude:** `--bare` may also help, since it skips hooks. Confirm what it does to auth
    first.
  - **Codex:** look at `app/src/ai/agent_sdk/driver/harness/acp/codex_exec_shim.rs`, which
    already drives `codex exec`. If `--ephemeral` doesn't exist, use whatever keeps the run
    out of the session history, or accept that it shows there.
- **Environment:** use the interactive-shell PATH helper
  (`LocalShellState::interactive_path_env_var`), the async `command::r#async::Command`,
  `kill_on_drop`, and a timeout (15 s for completions). The working directory is a temp
  dir, or the session's `cwd` when context needs it, but never with tools.
- **Concurrency:** at most 2 in flight. A newer request for the same feature cancels the
  older one, by dropping its future.

## Features to route (local-only builds only)

1. **Next-command fallback** (`app/src/ai/predict/next_command_model.rs`).
   - History-only already landed: see the `history_only` branches, which currently return
     an empty response when history has nothing.
   - Replace those empty returns with a local-helper call. Build the prompt from the same
     `GenerateAIInputSuggestionsRequest` context: recent commands, cwd, last block exit
     code, and the prefix if any.
   - Ask for exactly one shell command line and nothing else. Validate it with
     `is_command_valid` and the prefix check.
   - Set `is_from_ai = true`.
   - Zero-state only, at most once per completed block. Debounce the prefix (partial)
     variant by ≥400 ms, or skip it entirely if latency makes it useless. Measure, then
     decide.
2. **AI command search**: natural language → shell commands
   (`generate_commands_from_natural_language`). Find its call sites and UI gate
   (`is_ai_command_search_enabled`). Return up to 3 commands, each with a one-line
   description, as JSON. Parse it strictly.
3. **Code review generation** (`generate_code_review_content`): commit message and PR
   description from a diff. Check what it is used for, and only route the commit-message /
   description path. Truncate diffs to about 60 KB with a note.
4. **Command metadata** (`generate_metadata_for_command`, workflow title and description)
   if it is reachable in WarpOss.
5. **Prompt suggestions** (`predict_am_queries`) and anything else gated by
   `is_active_ai_enabled`: list them in the report with a recommendation. Don't route these
   unless the call is trivial.

## Gating

Add `AISettings::is_local_ai_helper_available(app)`: true when `LocalOnlyNoAccount` is on,
a local CLI was found (cached), and the user's existing toggle for that feature is on.

- Each routed feature's UI gate becomes "server AI available OR local helper available",
  keyed to that feature's own setting.
- Don't flip `is_active_ai_enabled` globally: that would also turn on features we didn't
  route.

## Settings UI

On the Third-party CLI agents page, add a card for the small helper, in the same card
style:

- Title "Quick AI helper". Body: "Powers next-command hints, command search and commit
  messages with Claude Haiku 5.5" (or GPT-6-Luna, following the backend).
- One toggle that turns the helper on or off. Default **on**.
- A line saying "Runs on your Claude/Codex subscription; context like recent commands is
  sent to Anthropic/OpenAI."

## Privacy and safety

- No tools, no session persistence, and the prompt goes on stdin, never argv.
- Strip env-var values that look like secrets from command context: the existing
  secret-redaction helpers apply.
- Never send file contents except the diff the user asked to summarise.
- Timeouts and errors fail quietly: no suggestion, logged at debug.

## Tests

Unit-test:
- prompt building;
- response parsing (a single command line, JSON for command search, stripping code fences
  and quotes);
- model and CLI selection by backend with fallback;
- the gate logic with the flag on and off.

There is no network or CLI in unit tests. Keep an `#[ignore]` smoke test that calls the
real CLI and reports its latency.
