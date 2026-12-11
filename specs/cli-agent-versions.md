# CLI agent versions in Settings → Third-party CLI agents

WarpOss (`FeatureFlag::LocalOnlyNoAccount`, macOS) runs agent conversations on the user's
local Claude Code and Codex. This section of the settings page shows the installed versions,
offers updates, applies them, and frees disk space taken by old versions.

## What is installed on this Mac (observed 2026-12-11)

### Claude Code CLI

- **Native install** (`~/.claude.json` has `"installMethod": "native"`). `autoUpdates` is
  false.
- `~/.local/bin/claude` is a symlink to `~/.local/share/claude/versions/<ver>`.
- Each version is a single binary of about 300 MB. Four versions were present (1.2 GB):
  2.1.339, 2.1.340, 2.1.341 and the current 2.1.345.
- 2.1.341 has a link count of 2, so deleting it frees less space than its size.
- **Version:** `claude --version` prints `2.1.345 (Claude Code)`.
- **Update:** `claude update`. It downloads the new version and repoints the symlink.
- **Latest version:** `GET https://registry.npmjs.org/@anthropic-ai/claude-code/latest`,
  field `.version`.

### Claude ACP adapter

WarpOss's local backend runs Claude through this adapter, not `claude` directly; see
`app/src/ai/agent_sdk/driver/harness/acp/local.rs`.

- It is the npm global `@agentclientprotocol/claude-agent-acp`. The installed version is
  0.115.1; the latest is 0.117.0.
- **Installed version:** `npm ls -g --depth=0 --json`.
- **Update:** `npm i -g @agentclientprotocol/claude-agent-acp@latest`.
- **Latest version:** the npm registry, as above.

### Codex CLI

- `~/.local/bin/codex` is a symlink into
  `/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin/codex`.
- **Version:** `codex --version` prints `codex-cli 0.176.0-alpha.10`.
- **Updates:** it updates only with the ChatGPT app, so Warp cannot update it directly. The
  CTA opens ChatGPT (the `.app` that contains the codex binary, falling back to `open -b com.openai.codex`); the user updates there.
- **Detect the install source** by resolving the symlink:
  - inside `ChatGPT.app` → "Bundled with ChatGPT";
  - an npm global `@openai/codex` → offer `npm i -g @openai/codex@latest`;
  - a Homebrew path → `brew upgrade codex`.
- **Latest version** is shown only for npm or brew installs. The ChatGPT build is often a
  newer alpha than npm's stable release, so for a bundled install show no "latest" and no
  update button.

Note: `@zed-industries/codex-acp` is installed globally but WarpOss doesn't use it (Codex
runs through `codex_exec_shim`). Ignore it.

## Commands run from a GUI app

Run every command with the PATH the local backend already resolves from the interactive
shell (see the PATH handling in `local.rs`). A Dock-launched app's PATH lacks
`~/.local/bin` and Homebrew's npm and node.

- No shell strings: use argv only.
- Timeout: 15 s for version probes and 5 min for updates.
- Capture the last lines of stderr for error messages.
- Registry checks go through the app's HTTP client, send no user data, and ignore proxies.

## UI

The section is an "Installed agents" group at the top of the page, above "Agent backend".
It uses the same card language as `settings_view/visual_options.rs`: rounded 8px cards,
`fg_overlay` fills, 1px borders, and the brand logos already used by the backend cards.

There is one card per agent: Claude Code, with its adapter as a sub-row, and Codex.

```
┌─────────────────────────────────────────────────────────────────────────┐
│ [logo] Claude Code                     2.1.345   ● Up to date            │
│        Native install · ~/.local/share/claude                            │
│        ACP adapter  claude-agent-acp 0.115.1  →  0.117.0   [ Update ]    │
│ ─────────────────────────────────────────────────────────────────────── │
│        3 older versions · 920 MB                        [ Clean up ]     │
└─────────────────────────────────────────────────────────────────────────┘
┌─────────────────────────────────────────────────────────────────────────┐
│ [logo] Codex                  0.176.0-alpha.10   Bundled with ChatGPT    │
│        Updates arrive with the ChatGPT app            [ Open ChatGPT ]   │
└─────────────────────────────────────────────────────────────────────────┘
                                   Last checked 2 min ago · [Check now]
```

### Status per component

| state | shows |
|---|---|
| checking | muted "Checking…" |
| up to date | green dot + "Up to date" |
| update available | `current → latest` + a primary accent **Update** button |
| updating | spinner text "Updating…", button disabled |
| updated | green "Updated to X" + the restart banner (below) |
| not installed | muted "Not installed" + install command as copyable text |
| error | red one-line message, full stderr in a tooltip, **Retry** |

### Restart banner

Shown after any update succeeds.

- New agent sessions already pick up the new binary, because the symlink or npm global
  changed.
- Sessions that are already open keep the old version, so the banner reads "Restart WarpOss
  so open agent sessions use the new version" with a **Restart now** button. The button
  relaunches the app with the existing autoupdate relaunch path (`autoupdate/mac.rs`
  `relaunch`), or an equivalent quit-and-reopen.
- Show the banner only when an agent session is open (a running Claude, Claude adapter or
  Codex child process started by this app, or an active CLI-agent session). Otherwise say
  "New sessions will use X".

### Clean up

Scope: only Claude native versions in `~/.local/share/claude/versions/`.

- **Candidates:** files whose name parses as a version, that are not the current symlink
  target, and that no running process uses (check `ps -axo comm=` for paths in that
  directory). Never follow symlinks out of the folder.
- **Size:** reclaimable size is summed from blocks actually freed. A file whose link count
  is above 1 frees 0; still list it, marked "shared".
- **Confirmation:** an inline confirm row ("Delete 3 older versions (920 MB)? This can't be
  undone. [Cancel] [Delete]") rather than a modal.
- **Delete:** delete by full path, after re-checking each candidate at delete time. Report
  the bytes freed. Hide the row when nothing is reclaimable.

### When it checks

- When the page opens, at most every 6 h. The result is cached in memory per app run.
- The **Check now** link forces a check.
- Checks never block rendering: show cached or "Checking…" in the meantime.
