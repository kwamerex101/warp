# Browser panel (WarpOss)

## Why

The user builds apps with Claude Code and Codex and wants to watch the app while an agent works
on it, in the same window as the terminal, the way the Claude desktop app's built-in browser
lets the user and the agent share one page. The user should see what the agent does (navigate,
click, reload) and be able to take over at any time.

## Goals

- A browser panel in the right panel, opened from a header toolbar button, like the iMirror,
  AI stats and Linear panels.
- The panel shows a Chrome page that WarpOss runs, with an address bar, back, forward, reload,
  and a "Screenshot to chat" button (same behaviour as iMirror's).
- The user can click, type, scroll and use common shortcuts in the page.
- Claude Code and Codex can drive the same Chrome through `chrome-devtools-mcp`, so the panel
  shows the agent's actions live.
- A one-time "Connect agents" action adds the browser tool to the user's Claude and Codex
  settings; "Disconnect agents" removes it.
- The last open URL is remembered across launches.

## Non-goals

- Tabs, bookmarks, downloads UI, extensions, devtools UI in the panel.
- Using the user's normal Chrome profile or their logins.
- Windows and Linux.
- Mobile device emulation presets (may come later).

## Anti-goals

- Changing the user's Claude or Codex settings without an explicit click.
- Chrome or the stream running when no browser panel is visible, beyond Chrome itself idling.
- Exposing the debugging port beyond 127.0.0.1.
- Touching the user's own Chrome profile, cookies or windows.

## Constraints

- Gated behind `FeatureFlag::LocalOnlyNoAccount` on macOS.
- Requires Google Chrome at `/Applications/Google Chrome.app` (or `~/Applications`); when missing,
  the toolbar button is greyed out with tooltip "Google Chrome is not installed", like iMirror.
- Rust deps already in the workspace: `async-tungstenite` (CDP WebSocket), `zune-jpeg` or `image`
  (frame decode), `base64`, `serde_json`. No new crates.
- `std::process::Command` and `std::time::Instant` are banned by clippy.
- Reuse the iMirror panel's surface, frame and input code where it fits
  (`app/src/workspace/view/imirror/`), and the right-panel mode pattern (`RightPanelMode`).

## Approaches

1. **Chrome streamed into the panel, shared with agents (chosen).** WarpOss runs its own
   headless Chrome with a fixed loopback debugging port, shows a CDP screencast, forwards input
   over CDP, and agents attach with `chrome-devtools-mcp --browser-url`.
2. **Native WKWebView overlay.** Smoothest input but Safari engine and no practical agent
   control. Rejected: does not serve "watch the agent work".
3. **Separate browsers for panel and agents.** The user cannot see the agent's actions.
   Rejected.

## Design

### Chrome process
- Launched lazily when a browser panel first becomes visible; kept running until WarpOss quits
  (killed on app exit).
- Arguments: `--headless=new --remote-debugging-address=127.0.0.1 --remote-debugging-port=9339
  --user-data-dir=<state_dir()>/browser/profile --no-first-run --no-default-browser-check
  --disable-features=Translate --hide-scrollbars=false`, plus the remembered URL (default
  `about:blank`).
- Port 9339 is fixed so agent settings can point at it. If the port is already taken by a
  process that is not WarpOss's Chrome (check `GET http://127.0.0.1:9339/json/version` returns a
  Chrome `Browser` string and that WarpOss launched it), show "Port 9339 is in use" in the panel
  instead of attaching.
- Discovery: poll `/json/version` until ready (timeout 10 s), then use `/json/list` to find the
  first `page` target; open the page's `webSocketDebuggerUrl`.

### Stream and input (CDP over WebSocket)
- `Page.startScreencast { format: "jpeg", quality: 70, maxWidth, maxHeight, everyNthFrame: 1 }`
  sized to the panel in device pixels; ack every `Page.screencastFrame` with
  `Page.screencastFrameAck`. Keep only the newest frame. Stop the screencast when no browser
  panel is visible; restart when shown.
- Viewport follows the panel: `Emulation.setDeviceMetricsOverride { width, height,
  deviceScaleFactor, mobile: false }` on resize (debounced ~150 ms).
- Mouse: `Input.dispatchMouseEvent` (mousePressed / mouseReleased / mouseMoved with button and
  clickCount; mouseWheel with deltaX/deltaY for scroll). Coordinates map from panel to page CSS
  pixels using the current frame's metadata.
- Keyboard: `Input.dispatchKeyEvent` for keys (keyDown/keyUp with `key`, `code`,
  `windowsVirtualKeyCode`, modifiers) and `Input.insertText` for typed text. Cmd+C / Cmd+V /
  Cmd+A / Cmd+Z go to the page as editing commands (`commands` field) so copy and paste work.
- Navigation: `Page.navigate`, `Page.reload`, history via
  `Page.getNavigationHistory` + `Page.navigateToHistoryEntry`. The address bar updates from
  `Page.frameNavigated` and `Page.navigatedWithinDocument` (main frame only), including when an
  agent navigates.
- Address bar input without a scheme: loopback hosts get `http://`; a dotted host, bracketed IPv6,
  a host with a port or a host followed by `/` gets `https://`; anything else (including anything
  with a space) is a DuckDuckGo search, because it only asks the user to solve a puzzle, where other engines block headless Chrome or serve it junk.
  An address entered before a page is attached is sent once it is, starting Chrome if needed.
- Screenshot to chat: `Page.captureScreenshot { format: "png" }`, then the same insert path the
  iMirror screenshot uses.

### Agent connection
- "Connect agents" button in the panel header menu registers both the browser tool below and the
  app's notes tool; an agent counts as connected only when it has both:
  - Claude: `claude mcp add --scope user warposs-browser -- npx -y chrome-devtools-mcp@latest
    --browser-url=http://127.0.0.1:9339`
  - Codex: add to `$CODEX_HOME/config.toml`:
    `[mcp_servers.warposs-browser]` `command = "npx"`
    `args = ["-y", "chrome-devtools-mcp@latest", "--browser-url=http://127.0.0.1:9339"]`,
    written with a TOML-preserving edit (keep the user's formatting and comments; back up the file
    to `config.toml.bak-warposs` first).
  - Each agent is only touched if its CLI is installed. Show a toast with the result per agent.
- "Disconnect agents": `claude mcp remove --scope user warposs-browser` and remove the
  `[mcp_servers.warposs-browser]` table from Codex's config, then the same for the notes tool.
- State shown in the menu ("Agents connected" / "Connect agents") by checking
  `claude mcp get warposs-browser` (exit code) and the presence of the Codex table.
- Agents already running must restart to pick up the tool; the success toast says so.

### UI
- Header toolbar item `HeaderToolbarItemKind::Browser` (label "Browser", a globe-like icon).
- `RightPanelMode::Browser`.
- Panel header: back, forward, reload buttons, address field, a status dot (green live, grey
  starting, red error), and a `•••` menu (Connect or Disconnect agents, Screenshot to chat, Open
  in Chrome, which opens the current URL in the user's default browser).
- Body states: Chrome not installed, starting, port in use, error with Retry, live.
- Focus: the panel takes keyboard focus on click inside the page; Escape returns focus to the
  terminal only when the page did not consume it (send Escape to the page first).

## Resolved details (from the builder check)

- **Which page the panel shows.** Use `Target.setDiscoverTargets` and follow the most recently
  created or activated `page` target (`Target.targetCreated`, `Target.targetInfoChanged` with
  `attached`/focus, and agent `select_page` which brings a target to front). On a switch, stop the
  screencast on the old target and start it on the new one. If the followed target closes, fall
  back to the newest remaining page, or open `about:blank`. The CDP layer is a small state
  machine, not one fixed session.
- **One Chrome, shared across windows.** A singleton model owns Chrome and the CDP connection, like
  iMirror's model owns its connection; each visible Browser panel registers a surface. The
  viewport follows the widest visible panel (iMirror's `quantize_max_width` rule). The panel
  re-applies its metrics only when its size changes, so an agent's own emulation stays until the
  next panel resize.
- **Keyboard.** Map Keystrokes to CDP for: printable text (`Input.insertText`), Enter, Tab,
  Shift+Tab, Backspace, Delete, Escape, arrows, Home, End, PageUp, PageDown, with `key`, `code`,
  `windowsVirtualKeyCode` and modifiers. Cmd shortcuts handled by the panel while the page has
  focus: Cmd+C/X/V/A/Z/Shift+Z go to the page (with the clipboard bridge below), Cmd+L focuses the
  address bar, Cmd+R reloads, Cmd+[ / Cmd+] go back and forward. The builder must make the focused
  page view handle these before workspace keybindings (check how the terminal/editor views claim
  keys) and leave all other Cmd shortcuts to the app. IME and dead keys are out of scope for now.
- **Clipboard bridge.** Headless Chrome is not connected to the macOS pasteboard. Copy/Cut: read
  `window.getSelection().toString()` (or the focused input's selection) via `Runtime.evaluate`,
  write it to the system clipboard, then send the editing command. Paste: read the system
  clipboard and send `Input.insertText`.
- **Orphaned Chrome.** On launch write `<state_dir()>/browser/chrome.pid` (pid plus the profile
  path). On start, if port 9339 answers and the pid file's process is alive and its arguments
  contain our `--user-data-dir`, adopt it. If it answers otherwise, show "Port 9339 is in use by
  another program". If the pid is alive but the port does not answer, kill it and relaunch. If
  Chrome exits mid-session, relaunch once automatically; after a second failure show the error
  state with Retry.
- **Port exposure.** No auth exists on CDP. Keep `--remote-debugging-address=127.0.0.1`, never set
  `--remote-allow-origins` (Chrome's default rejects WebSocket connections from web pages), and
  start Chrome only after the user first opens the Browser panel in a launch. It then keeps running
  so agents can use it with the panel closed, until WarpOss quits or the user picks "Stop browser"
  in the `•••` menu.
- **Running the CLIs from the GUI.** Resolve `claude`, `codex` and `npx` with the same interactive
  PATH and `resolve_program` helper the remote-control code uses
  (`app/src/terminal/agent_handoff/remote_control.rs`). Pin the tool:
  `npx -y chrome-devtools-mcp@1.16.0 --browser-url=http://127.0.0.1:9339`. The first agent start
  needs network for npx; later starts use the npx cache. Codex edits use `toml_edit` (already a
  workspace dependency).
- **Frames.** Decode JPEG off the main thread; keep only the newest decoded frame and drop older
  ones when behind. After starting the screencast (and after each resize), take one
  `Page.captureScreenshot` so a static page still shows immediately. On HiDPI screens the
  screencast delivers only 1x frames, so another still replaces the picture once frames have been
  quiet for 250 ms. A still older than the latest screencast frame is dropped, as is a screencast
  frame whose metadata reports viewport times scale (a by-product of capturing) instead of CSS
  pixels. Display through the same custom image asset path iMirror uses. Transport: `async-tungstenite` directly to
  `ws://127.0.0.1:9339/...` (no proxy layer), run the way `imirror/client.rs` runs async work.
- **Coordinates during resize.** Drop mouse input while the latest frame's metadata size differs
  from the requested viewport (it settles within the debounce); otherwise map panel points to page
  CSS pixels with the frame metadata's `offsetTop`, `pageScaleFactor` and device size. Page zoom
  and pinch are out of scope. `deviceScaleFactor` = the window's backing scale.
- **Escape.** Always sent to the page. Focus leaves the page only by clicking outside it.
- **Open in Chrome** opens the current URL in the user's default browser (`open <url>`).
- **Screenshot to chat.** Generalize iMirror's screenshot-to-chat path to accept PNG bytes from
  either panel (rename only where it reads clearly; do not duplicate the insertion code).
- **Blocking dialogs.** JS `alert/confirm/prompt`: show a bar in the panel with the message and
  OK/Cancel (and a text field for prompt), answered with `Page.handleJavaScriptDialog`.
  `window.open` and target=_blank: open in the same followed page. File choosers: enable
  `Page.setInterceptFileChooserDialog` and show a toast "File upload isn't supported in the panel
  yet". Permission prompts (camera, location, notifications): denied.

## Calls made by Claude (user can override)

- Headless Chrome (no extra Chrome window) and port 9339.
- `npx -y chrome-devtools-mcp@latest` as the tool command (needs network on first use).
- Profile in WarpOss's state dir, separate from the user's Chrome.
- Address bar scheme rules above.

## Left to the builder

- Exact frame decode path (reuse iMirror's custom image format if possible).
- Debounce and frame-rate tuning.
- Icon asset choice.
