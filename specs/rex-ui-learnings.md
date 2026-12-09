# UI learnings from Rex (superlogical.com/rex)

Source: the Rex marketing page, read on 2026-12-08. Values below come from the page's computed CSS and its hero screenshot. Rex itself was not installed or tried, so behaviour claims are the vendor's.

## What Rex is

A terminal from the Ghostty team, built on libghostty. Its pitch is sessions across machines, with agents (Claude Code, Codex) as first-class tenants, and every action one keystroke away.

## What we measured

| Token | Rex value |
| --- | --- |
| UI font | Suisse Intl, falling back to system UI |
| Mono font | SF Mono (inline), JetBrains Mono 13px / 20.8px (blocks) |
| Headline | 34px, weight 400, letter-spacing -1.19px (about -0.035em) |
| Body | 19.7px, weight 300 to 400, letter-spacing -0.01em |
| Small UI text | 14px, weight 300, letter-spacing -0.07px |
| Text colour | #ECECEA (warm off-white, not pure white) |
| Secondary text | about 60% lightness grey (oklab 0.60) |
| Pane radius | 14px (`--pane-radius`) |
| Code block radius | 8px |
| Entrance motion | 0.6s, `cubic-bezier(.22, 1, .36, 1)`, 12px rise, 3px blur, 40ms stagger |

## Patterns worth taking

1. **Status lives where your eye already is.** Rex sorts sessions into "working", "waiting on you" and "done", and shows that on tabs and in the session picker. Warp already tracks this in `CLIAgentSessionStatus` (`app/src/terminal/cli_agent_sessions/mod.rs`). The gap is presentation: give `Blocked` (waiting on you) its own colour and sort order in vertical tabs, so a waiting agent rises to the top instead of hiding in a notification.

2. **One agent transcript, quiet chrome.** The hero shows Claude Code's own output in a pane with a thin title row (`Claude Code ~/code/storefront`), small pane controls on the right, and nothing else. Tool calls are a bold verb plus an argument (`Update(src/checkout/CheckoutSheet.tsx)`) with a dim one-line result under it. Warp's CLI-agent rich input and toolbar chip could follow the same rule: one line of chrome, dim metadata, bold only for the action.

3. **Tabs that name the program, not the shell.** Rex tabs read "Claude Code", "Allow pnpm", "Git Changes", each with a small coloured program icon. Tabs that show what a pane is doing (including the pending permission prompt as the tab title) beat `zsh` or a path. Warp's `CLIAgent` enum already carries brand colours, so it could drive tab icons and titles.

4. **Warm neutrals, low contrast chrome.** #ECECEA on near-black, with secondary text around 60% grey, reads softer than pure white on black. That's worth trying as a theme token for UI chrome (not terminal output, which belongs to the user's theme).

5. **Tight negative tracking on UI type.** Headlines at about -0.035em and body at -0.01em make the chrome feel denser and more native. Warp's UI text could take a small negative letter-spacing at larger sizes.

6. **Rounder panes.** 14px pane corners with 8px inner blocks give a clear two-level radius scale. Pick two radii and use them everywhere, rather than one per component.

7. **Keyboard-first session picker.** A single picker lists sessions grouped by machine. You type to filter, and the highlight steps through the list. Warp's command palette could carry a "sessions" mode that groups panes by host (local, SSH, remote server) and shows each agent's status.

8. **Program identity as icon capsules.** Rex gives Claude Code, Docker, Node, GitHub and others recognisable glyph icons in tabs and blocks. It's cheap to add and helps scanning a wall of panes.

9. **Calm, staggered entrance motion.** 0.6s with a fast-out ease, a 12px rise, a slight blur and a 40ms stagger. Use it for lists that appear (session picker, command palette results), never for terminal output.

## From the Rex app itself (walkthrough, 2026-12-08)

### Main window

- **Sidebar and content share one dark surface.** Sessions sit under small grey group labels ("Onboarding"). Each row is an icon, a bold program name, then the path in dim text. There are no borders between sidebar and content, only a slight tone change.
- **Toolbar in the title bar.** Sidebar toggle, a couple of mode icons and `+` sit next to the traffic lights. Nothing takes a separate row.
- **Pane header is one line.** `>_ zsh /path` on the left, with split, stack and close controls on the right in low-contrast grey. They brighten on hover rather than competing with output.
- **Bottom corners hold rarely used actions** (menu, remote hosts) as small icons, out of the way.

### Settings

- **macOS System Settings grammar.** Search field at the top of the sidebar, back and forward in a capsule, page title beside it. It feels native because it copies the platform, not a web form.
- **Coloured squircle icons per page,** grouped by spacing instead of dividers: General and Remote Hosts; Interface and Themes; Terminal, Shortcuts, Integrations and Notifications; Developer.
- **A live status card above the nav** ("Server: Running" with the app icon). Background state is visible without opening a page.
- **Inset grouped cards.** Bold section headers sit outside the card. Inside, each row has a title, an optional one-line description in dim text under it, and the control right-aligned. Rows are separated by hairlines inside the card only.
- **Every setting explains itself in one line** ("Releases for everyone.", "Let Rex and other clients perform actions in this app."). An `(i)` button carries the longer explanation, so the row stays short.
- **Update row as a status line:** name and version, "Last checked 31 minutes ago", and a pill "Check Now" button.
- **App icon picker with a dynamic set** (light, dark and tinted variants shown together as one choice) plus alternates. The selection is a blue ring, and each tile has a caption with "Default" in dim text.
- **Plain-language pickers:** "Show app icon: Dock and menu bar" instead of two checkboxes.

### What this means for Warp settings

Warp's settings live in `app/src/settings_view` (read the `gui-settings-ui` skill first). Worth trying:

1. Title plus a one-line description on every row, with the control right-aligned. Move long help into an info button.
2. Group rows into inset cards with section headers outside the card.
3. Coloured icons in the settings nav, grouped by spacing.
4. A small status card at the top of the nav for background state (signed-in account, AI credits, or the connected Claude Code and Codex CLIs).

## Not worth copying

- Marketing-site scale type (19.7px body). It doesn't belong inside a terminal.
- The glass and LED capsule art is brand flourish. Keep the idea (program icons) and skip the rendering cost.

## Suggested first steps in this repo

- Sort and colour vertical tabs by agent status, with "waiting on you" first. Read `gui-ui-guidelines` before touching `app/src/workspace/view`.
- Agent-aware tab titles and icons from `CLIAgent`, behind a feature flag (see the `add-feature-flag` skill).
- A sessions mode in the command palette, grouped by host.
