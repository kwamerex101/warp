# Agent handoff

WarpOss (`FeatureFlag::LocalOnlyNoAccount`, macOS) lets the user swap the CLI agent running in
a terminal pane between Claude Code and Codex without losing their place. The user started
`claude` in a project folder; when Claude is down they switch to Codex in the same pane and
cwd, keep going, and later switch back. Codex → Claude works the same way. Default builds
don't change.

## UI

- The agent icon on the left of the CLI agent footer becomes a button. Clicking it opens a
  small menu with "Claude Code" and "Codex", each with its logo.
  - The running agent has a check mark.
  - An agent whose program isn't on the interactive shell's `PATH` is disabled. The check
    reuses `settings_view/cli_agent_versions`' `PATH` fallback and resolution and runs each
    time the menu opens.
- Picking the other agent starts the switch. While it runs, the footer shows "Handing off to
  Codex…" next to the icon.
- If the agent won't exit, the footer shows "Claude Code didn't exit" with a "Force quit"
  button and a dismiss button.
- The menu always lists Claude Code and Codex, plus every other supported CLI agent found on
  the shell's `PATH` (Gemini, Antigravity, Grok, OpenCode, Cursor, Copilot, Amp, Droid, Goose,
  Kiro, Auggie, Pi, oh-my-pi, Muse Code). Agents without a known exit command are stopped with
  Ctrl-C; agents without a known transcript format hand off git state only.
- The Command Palette has "Switch CLI agent" while a supported agent is running in the pane.
  From Claude Code it switches to Codex; from any other agent, to Claude Code.
- Every failure ends the switch with an error toast. The terminal stays usable: if the
  handoff can't be written or the target isn't installed, the current agent keeps running.

## Switch flow

Everything happens in the same pane, shell and cwd.

### 1. Capture

- The running agent, from `CLIAgentSessionsModel`.
- Its session id and transcript path:
  - Claude: the `warp@claude-code-warp` hook events carry `session_id`, `transcript_path` and
    `cwd`. `CLIAgentSessionContext` already kept `session_id` and `cwd`; it now keeps
    `transcript_path` too. Fallback: the newest `~/.claude/projects/<encoded cwd>/*.jsonl`
    modified after the agent's block started. The directory name is the cwd with every
    character other than ASCII letters and digits replaced by `-`
    (`/Volumes/Agent Storage/x.y` → `-Volumes-Agent-Storage-x-y`).
  - Codex: a known session id (from a hook event or this pane's history) finds
    `~/.codex/sessions/**/rollout-*-<id>.jsonl`. Otherwise, the newest rollout under the
    day folders since the block started whose first-line `session_meta` has the same `cwd`
    and a `timestamp` no earlier than the block start (minus 5 s). Its id comes from
    `session_meta.payload.id`.
- The cwd: the hook's cwd, else the agent block's pwd.
- Unsent text: the Rich Input buffer if it's open, else the saved Rich Input draft.

### 2. Handoff file

Written with no model call, since the other provider may be down, to
`state_dir()/handoffs/<YYYYMMDD-HHMMSS>-<from>-to-<to>.md`:

- project path and branch (`git rev-parse --abbrev-ref HEAD`);
- `git status --short`, at most 40 lines;
- the last 5 user prompts, verbatim, each capped at 1,500 characters, skipping tool results,
  slash-command echoes and injected context (`<system-reminder>`, `<environment_context>`, …);
- the last assistant text reply, capped at 3,000 characters;
- files the agent edited or wrote (Claude `Edit`/`Write`/`MultiEdit`/`NotebookEdit`; Codex
  `apply_patch` headers) and its last 10 shell commands;
- the transcript path, which the new agent may read for detail.

Tool outputs, file contents and environment values never go in. Commands, prompts and the
reply go through the telemetry secret redaction (`redact_secrets_in_string`), and commands
also get `NAME=value` assignments for secret-looking names, `--token value` style flags and
`Authorization:` headers masked.

Transcripts can be huge, so they're read backwards in 64 KiB chunks, at most 8 MiB; a line
over 2 MiB is skipped. Reading stops at that budget, at the file start, or at the first
entry older than the cutoff (below).

When the source agent was resumed by an earlier switch in this pane, the cutoff is when that
resume started, so the file covers only what it did since.

### 3. Exit the current agent

- Close the Rich Input, type `/exit` (Claude) or `/quit` (Codex; `/exit` is an alias), and
  press Enter 300 ms later so neither agent's paste detection swallows it.
- The agent has exited when its command block completes, which is when
  `CLIAgentSessionsModel` ends the pane's session. No polling.
- After 5 s: Ctrl-C, then Ctrl-C again 300 ms later.
- After another 5 s: stop and offer "Force quit", which sends SIGTERM to the pty's foreground
  process group (never the shell's). Only on that click.

### 4. Launch the target

The command runs through the terminal's pending-command path once the prompt is back.

- The pane already used the target in this switch history and its session id is known →
  `claude --resume <id>` or `codex resume <id>` (both checked with `--help`). Ids that aren't
  `[A-Za-z0-9_-]+` aren't used.
- Otherwise plain `claude` / `codex`.

The per-pane history is `(agent, session id, transcript, last handoff)`, in memory only.

### 5. Wait for the user

When the target's CLI agent session registers for the pane, wait 1.5 s for its UI to draw,
then open the Rich Input with:

```
Continue from the handoff in <path>: read it, then pick up where the previous agent stopped.

<unsent text>
```

Nothing is submitted. If no session registers within 20 s, the switch ends with a toast
naming the handoff file.

## State machine

`terminal/agent_handoff/switch.rs` is pure: it takes inputs (start, handoff written, agent
exited, timeout, session started, force quit, dismiss) and returns effects for
`terminal/view/agent_handoff.rs` to run. Timeouts carry a token so stale timers do nothing.

```
Idle → Preparing → Exiting(exit command) → Exiting(Ctrl-C) → Stuck
                         ↓                        ↓              ↓ (force quit)
                     Launching ←──────────────────┴──────────────┘
                         ↓ session registered
                     Settling → Idle (Rich Input prefilled)
```

## Tests

- Claude and Codex digests from synthetic fixtures: prompts vs tool noise, last assistant
  text, edited files, commands, caps, secret masking, the time cutoff and reading backwards
  across chunk boundaries.
- Handoff markdown.
- Fresh and resume commands for both agents, and the prefill text.
- Session file choice by cwd and start time, and the Claude directory encoding.
- The state machine: clean exit, the Ctrl-C fallback, stuck → force quit, a missing target.
