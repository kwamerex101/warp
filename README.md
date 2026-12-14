<p align="center">
  <img width="960" alt="Lazy Terminal: an unofficial, no-account build of the open-source Warp terminal that uses your local Claude Code and Codex CLIs" src=".github/assets/lazy-terminal-hero.svg" />
</p>

> [!IMPORTANT]
> **Lazy Terminal is an unofficial, personal fork.** It is not made, endorsed or supported by Warp. It is built from the open-source [warpdotdev/warp](https://github.com/warpdotdev/warp) repository, and all credit for the terminal itself goes to the upstream project and its contributors. For the official product, see [warp.dev](https://www.warp.dev) and the [Warp docs](https://docs.warp.dev).

## What this is

Lazy Terminal runs the open-source Warp terminal without a Warp account. Instead of Warp's hosted AI, it drives the `claude` (Claude Code) and `codex` (Codex) command line tools that you already have installed and logged in on your Mac.

Everything specific to Lazy Terminal sits behind the `local_only_no_account` cargo feature (the `LocalOnlyNoAccount` feature flag), so the rest of the codebase stays close to upstream.

**Platform:** macOS on Apple Silicon only.

## Features

<p align="center">
  <img width="960" alt="Overview of Lazy Terminal features: local agents, agent switcher, session history, Linear panel, AI stats and iMirror, tab activity" src=".github/assets/lazy-terminal-features.svg" />
</p>

- **No sign-in.** Warp's cloud features that need an account are off.
- **Local agents.** Claude Code and Codex run in Warp's CLI agent mode, with the agent footer, Rich Input, per-agent model and effort pickers, and a Quick AI helper (a small, fast model) for quick questions.
- **Agent switcher with handoff.** Switch the same terminal between Claude Code, Codex and any other installed CLI agent (Gemini, Antigravity, Grok, OpenCode, Cursor and more), for example when one provider is down or rate limited.
- **Remote control chip.** For Claude it sends `/remote-control` to the current session. For Codex it shows and toggles the account-wide `codex remote-control` service.
- **Session history.** Every Claude Code and Codex session on the Mac, in one place.
- **Browser panel.** A Chrome page in the side panel that you and your agents share: connect Claude Code and Codex once, then watch them open, click through and reload your app while you can take over at any time. Needs Google Chrome.
- **Linear panel.** Your assigned Linear issues, inside the terminal.
- **AI stats panel.** Usage stats read from your local agent logs.
- **iMirror panel.** A live iPhone mirror from the separate iMirror macOS app, with a screenshot-to-chat button.
- **Tab activity indicator.** See which tabs have an agent or a long-running command working.
- **Runs page summary.** On wide windows, a side panel with totals, runs per day, status breakdown and top directories.
- **Next-command hints.** History-based next-command hints and local Rich Input prompt ghost text.

## How the local agents work

<p align="center">
  <img width="960" alt="Diagram: Lazy Terminal runs your locally installed claude and codex CLIs, with a switcher between them and no Warp account" src=".github/assets/lazy-terminal-agents.svg" />
</p>

Lazy Terminal does not proxy your prompts through a Warp account. It starts the `claude` or `codex` binary found on your `PATH` and uses that tool's own login, so both CLIs need to be installed and signed in before you use them here.

## Install

1. Download `LazyTerminal-<version>-macos-arm64.dmg` (or the `.zip`) from the [Releases](https://github.com/kwamerex101/warp/releases) page (tags look like `v0.2026.12.13.2-lazyterminal`).
2. Open the DMG and drag `LazyTerminal.app` onto the Applications shortcut (or unzip the `.zip` and move `LazyTerminal.app` to `/Applications`).
3. Open it. The app is self-signed and not notarized by Apple, so the first launch shows a Gatekeeper warning. Right-click the app and choose **Open**, or go to **System Settings > Privacy & Security** and click **Open Anyway**.

On first launch, settings and data from an earlier WarpOss install (`~/.warp-oss` and its Application Support folder) are copied over. The old folders are left in place.

**Requirements:**

- macOS on Apple Silicon
- `claude` and/or `codex` installed, logged in, and available on your `PATH`

## Build from source

```bash
./script/bootstrap
./script/bundle --channel oss --selfsign --arch aarch64 --features local_only_no_account
```

The app is written to `target/aarch64-apple-darwin/release-lto/bundle/osx/LazyTerminal.app`.

For development, pass the feature through the run script:

```bash
./script/run --features local_only_no_account
```

General build and contribution notes for the underlying codebase are in [CONTRIBUTING.md](CONTRIBUTING.md).

## Feature notes

### Agent switcher

Click the agent icon in the CLI agent footer and pick any installed agent, or run **Switch CLI agent** from the Command Palette (Claude Code to Codex, anything else to Claude Code). The outgoing session exits and a handoff note is written. The new agent starts and Rich Input is prefilled. Switching back resumes the original session with a catch-up of what happened in between, for agents whose resume flag and transcript format WarpOss knows (Claude Code and Codex today; Antigravity and Cursor resume only).

### Session history

Open it from the eye icon in the header toolbar. Sessions are grouped into **Working** and **Done**. From there you can:

- jump to the tab a session is running in
- resume it
- fork it, if it is running somewhere else
- archive or delete it

### Linear panel

Click **Connect Linear** to authorize through Linear's MCP server (OAuth). The panel lists your assigned issues with filters, search, created and updated dates, and sorting. Click an issue to insert its ID into the chat.

### AI stats and iMirror

The AI stats panel reads usage from local agent logs. The iMirror panel needs the separate iMirror macOS app. If it is not installed, the screenshot-to-chat button is greyed out.

### Tab activity indicator

Horizontal and vertical tabs show a spinner while an agent or a long-running command is working in them, and a dot when an agent needs input. Toggle it in **Settings > Appearance**.

## Credits and license

Lazy Terminal is a fork of [warpdotdev/warp](https://github.com/warpdotdev/warp). The terminal, the WarpUI framework and the original code are the work of the Warp team and contributors; their copyright notices are kept as they are.

Licensing follows upstream:

- The UI framework (the `warpui_core` and `warpui` crates) is under the [MIT license](LICENSE-MIT).
- The rest of the code, including the Lazy Terminal changes, is under the [AGPL v3](LICENSE-AGPL).

Warp's name and logo belong to Warp and are not used as Lazy Terminal branding.
