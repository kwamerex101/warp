# Browser Panel Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A right-panel browser in WarpOss that streams a WarpOss-owned headless Chrome, takes the user's input, and is shared with Claude Code and Codex through `chrome-devtools-mcp`.

**Architecture:** Pure CDP, key, coordinate, URL and target-following logic in `app/src/workspace/view/browser/` with unit tests; a Chrome process + CDP WebSocket session layer; a singleton `BrowserModel` that owns Chrome and the connection and serves every visible panel (iMirror's model is the template); a `BrowserPanelView` wired into the right panel and header toolbar like iMirror.

**Tech Stack:** Rust, WarpUI, `async-tungstenite` (direct dependency, same version as `crates/websocket`, no TLS features), `zune-jpeg`/`image`, `base64`, `serde_json`, `toml_edit`, `command::r#async::Command`.

**Spec:** `specs/browser-panel.md` (its "Resolved details" section is binding).

## Global Constraints

- Gate on `FeatureFlag::LocalOnlyNoAccount` and macOS; flag off = no change.
- Debugging port `9339`, address `127.0.0.1`; never pass `--remote-allow-origins`.
- Chrome profile `<state_dir()>/browser/profile`; pid file `<state_dir()>/browser/chrome.pid`.
- MCP server name `warposs-browser`; command `npx -y chrome-devtools-mcp@1.16.0 --browser-url=http://127.0.0.1:9339`.
- Codex config backup path `config.toml.bak-warposs` next to the config.
- `std::process::Command` and `std::time::Instant` are banned by clippy.
- AGENTS.md style: `ctx` last, no wildcard `_` matches where an exhaustive form exists, inline format args, "why"-only comments, tests in `*_tests.rs` via `#[cfg(test)] #[path = "..."] mod tests;`.
- No em dashes in code, comments or UI strings. Never read Codex/Claude auth, token or Keychain files.
- Do not commit; the coordinator commits.

## Review Focus

- A user typing `localhost:5173/path?x=1` or `127.0.0.1:8000` in the address bar: opens over http. Pinned in Task 1.
- A Codex `config.toml` with comments, other `[mcp_servers.*]` tables and an existing `warposs-browser` table: connect is idempotent, disconnect removes only our table, comments survive. Pinned in Task 3.
- A port 9339 answered by some other app: never adopted. Pinned in Task 2.
- Agent opens a second tab then closes it: panel follows to the new tab and back to the remaining one. Pinned in Task 1.
- Clicks during a panel resize: dropped, not misplaced. Pinned in Task 1.

---

### Task 1: Pure protocol helpers

**Files:**
- Create: `app/src/workspace/view/browser/mod.rs`, `cdp.rs`, `cdp_tests.rs`, `keys.rs`, `keys_tests.rs`, `geometry.rs`, `geometry_tests.rs`, `targets.rs`, `targets_tests.rs`, `url.rs`, `url_tests.rs`
- Modify: `app/src/workspace/view.rs` (declare `#[cfg(target_os = "macos")] pub(crate) mod browser;` next to `imirror`)

**Interfaces:**
- Produces:
  - `cdp.rs`: `pub struct CdpRequest { pub id: u64, pub method: &'static str, pub params: serde_json::Value, pub session_id: Option<String> }` with `pub fn to_json(&self) -> String`; `pub enum CdpIncoming { Response { id: u64, result: Result<serde_json::Value, String> }, Event(CdpEvent) }`; `pub fn parse_incoming(text: &str) -> Option<CdpIncoming>`; `pub enum CdpEvent { ScreencastFrame { session_id: Option<String>, data_b64: String, frame_ack_id: u64, meta: FrameMeta }, FrameNavigated { session_id: Option<String>, url: String, is_main: bool }, NavigatedWithinDocument { session_id: Option<String>, url: String }, TargetCreated(TargetInfo), TargetInfoChanged(TargetInfo), TargetDestroyed { target_id: String }, JavascriptDialogOpening { session_id: Option<String>, kind: DialogKind, message: String, default_prompt: String }, FileChooserOpened { session_id: Option<String> }, Other }`; `pub struct TargetInfo { pub target_id: String, pub kind: String, pub url: String, pub attached: bool, pub opener_id: Option<String> }`; `pub enum DialogKind { Alert, Confirm, Prompt, BeforeUnload }`; `pub struct FrameMeta { pub device_width: f32, pub device_height: f32, pub offset_top: f32, pub page_scale_factor: f32 }`.
  - `keys.rs`: `pub enum KeyInput { InsertText(String), Key(CdpKey), PanelCommand(PanelCommand), PassToApp }`; `pub struct CdpKey { pub key: String, pub code: String, pub windows_virtual_key_code: u32, pub modifiers: u32, pub text: Option<String>, pub commands: Vec<&'static str> }`; `pub enum PanelCommand { Copy, Cut, Paste, FocusAddressBar, Reload, Back, Forward }`; `pub fn map_keystroke(keystroke: &warpui::keymap::Keystroke) -> KeyInput` (find the real `Keystroke` type used by `app/src/workspace/view/imirror/surface.rs`). Coverage and Cmd mapping exactly as the spec's "Keyboard" resolved detail; Cmd+A sends `commands: ["selectAll"]`, Cmd+Z `["undo"]`, Cmd+Shift+Z `["redo"]`; CDP modifier bits Alt=1, Ctrl=2, Meta=4, Shift=8.
  - `geometry.rs`: `pub fn map_point(panel_point: Vector2F, image_rect: RectF, meta: &FrameMeta) -> Option<Vector2F>` (None outside the image) and `pub fn input_allowed(meta: &FrameMeta, requested: (u32, u32)) -> bool` (sizes equal within 1 px).
  - `targets.rs`: `pub struct TargetFollower` with `pub fn new() -> Self`, `pub fn on_created(&mut self, info: &TargetInfo) -> Option<String>`, `pub fn on_changed(&mut self, info: &TargetInfo) -> Option<String>`, `pub fn on_destroyed(&mut self, target_id: &str) -> FollowChange`, `pub fn current(&self) -> Option<&str>`; `pub enum FollowChange { Unchanged, Switch(String), NeedBlank }`. Returns the target id to switch to; only `kind == "page"` counts; a newly created page wins; on destroy of the current target, fall back to the most recently seen remaining page.
  - `url.rs`: `pub fn normalize_address(input: &str) -> Option<String>` (trim; empty = None; has scheme = as is; `localhost`, `127.0.0.1`, `[::1]`, `0.0.0.0` hosts with optional port/path get `http://`; anything else gets `https://`; text containing a space and no dot becomes None).
  - `mod.rs`: `pub const CDP_PORT: u16 = 9339;` and module declarations. Add `#![allow(dead_code)]` with comment `// Consumers land in later tasks of specs/browser-panel-plan.md.` (the last task removes it).

- [ ] **Step 1: Failing tests:** `request_serializes_with_session_id`, `parses_response_ok_and_error`, `parses_screencast_frame_with_meta`, `parses_target_events`, `parses_dialog_opening`, `unknown_event_is_other`; `cmd_c_is_copy_panel_command`, `cmd_l_focuses_address_bar`, `cmd_a_sends_select_all`, `arrow_left_maps_key_code_37`, `shift_tab_has_shift_modifier`, `plain_char_inserts_text`, `cmd_t_passes_to_app`; `maps_center_point_with_scale`, `outside_image_is_none`, `input_blocked_while_sizes_differ`; `follows_new_page`, `ignores_non_page_targets`, `falls_back_after_current_closes`, `needs_blank_when_last_page_closes`; `localhost_with_port_and_path_gets_http`, `loopback_ip_gets_http`, `bare_domain_gets_https`, `scheme_is_kept`, `empty_is_none`.
- [ ] **Step 2:** `cargo test -q -p warp --lib --features local_only_no_account -- browser` and confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Re-run; expect all pass. Run both clippy commands from Task 5 Step 4.

### Task 2: Chrome process and CDP session

**Files:**
- Create: `browser/chrome.rs`, `chrome_tests.rs`, `browser/session.rs`
- Modify: `app/Cargo.toml` (add `async-tungstenite` with the version used by `crates/websocket/Cargo.toml` and only the tokio runtime feature it needs; no TLS)

**Interfaces:**
- Consumes: Task 1 `cdp` types, `CDP_PORT`.
- Produces:
  - `pub fn find_chrome() -> Option<PathBuf>` (`/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`, then `~/Applications/...`).
  - `pub fn chrome_args(profile: &Path, url: &str) -> Vec<String>` (exact args from the spec's "Chrome process" section).
  - `pub struct PidFile { pub pid: u32, pub profile: PathBuf }` with `pub fn read(path: &Path) -> Option<Self>` and `pub fn write(&self, path: &Path) -> io::Result<()>` (JSON, mode 0600).
  - `pub enum StartDecision { Adopt, Launch, KillThenLaunch(u32), PortInUse }` and `pub fn decide_start(port_answers: bool, pid_file: Option<&PidFile>, pid_alive: bool, pid_args_contain_profile: bool) -> StartDecision` (rules from the spec's "Orphaned Chrome" detail).
  - `pub fn process_args_contain(pid: u32, needle: &str) -> bool` (use `ps -o args= -p <pid>` via the async command wrapper or `libc::sysctl` KERN_PROCARGS2; async is fine).
  - `pub async fn launch_chrome(chrome: &Path, args: &[String]) -> Result<u32, String>` (spawn detached, return pid).
  - `pub async fn wait_until_ready(timeout: Duration) -> Result<(), String>` (poll `GET http://127.0.0.1:9339/json/version` until it answers; use the HTTP client `imirror/client.rs` uses, with loopback and no proxy).
  - `session.rs`: `pub struct CdpSession` with `pub async fn connect_browser() -> Result<Self, String>` (browser WebSocket URL from `/json/version` `webSocketDebuggerUrl`), `pub async fn send(&self, method: &'static str, params: serde_json::Value, session_id: Option<String>) -> Result<serde_json::Value, String>` (id correlation, 10 s timeout), `pub fn events(&self) -> async_channel::Receiver<CdpEvent>` (or the channel type already used in the app), `pub async fn attach_to_target(&self, target_id: &str) -> Result<String, String>` (`Target.attachToTarget` with `flatten: true`, returns sessionId). One browser-level WebSocket with flattened sessions, so following tabs never needs reconnecting.

- [ ] **Step 1: Failing tests:** `chrome_args_bind_loopback_and_profile` (contains `--remote-debugging-address=127.0.0.1`, `--remote-debugging-port=9339`, `--user-data-dir=<profile>`, `--headless=new`, and never `--remote-allow-origins`), `pid_file_round_trip_mode_0600`, `decide_adopts_own_chrome`, `decide_port_in_use_for_foreign_process` (port answers, no pid file), `decide_port_in_use_when_pid_args_differ`, `decide_kill_then_launch_when_pid_alive_but_port_silent`, `decide_launch_when_nothing_running`.
- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement. `CdpSession` has no unit test (needs Chrome); keep its logic thin over Task 1's parsing.
- [ ] **Step 4:** Re-run; expect pass.

### Task 3: Agent connection

**Files:**
- Create: `browser/agents.rs`, `agents_tests.rs`

**Interfaces:**
- Consumes: `settings_view::cli_agent_versions::resolve_program`, `LocalShellState::interactive_path_env_var` (see `app/src/terminal/agent_handoff/remote_control.rs` for the exact pattern), `toml_edit`.
- Produces:
  - `pub const MCP_NAME: &str = "warposs-browser";`
  - `pub fn mcp_args() -> Vec<String>` = `["-y", "chrome-devtools-mcp@1.16.0", "--browser-url=http://127.0.0.1:9339"]`.
  - `pub fn codex_config_with_server(existing: &str) -> Result<String, String>` (adds or replaces `[mcp_servers.warposs-browser]` with `command = "npx"` and `args = mcp_args()`, preserving everything else).
  - `pub fn codex_config_without_server(existing: &str) -> Result<String, String>`.
  - `pub fn codex_has_server(existing: &str) -> bool`.
  - `pub struct AgentStatus { pub claude: Option<bool>, pub codex: Option<bool> }` (None = CLI not installed).
  - `pub async fn agent_status(interactive_path: Option<String>) -> AgentStatus` (Claude: exit code of `claude mcp get warposs-browser`; Codex: `codex_has_server` on `$CODEX_HOME/config.toml`, default `~/.codex`).
  - `pub async fn connect_agents(interactive_path: Option<String>) -> Vec<Result<&'static str, String>>` and `pub async fn disconnect_agents(interactive_path: Option<String>) -> Vec<Result<&'static str, String>>` (Claude: `claude mcp add --scope user warposs-browser -- npx <mcp_args>` / `claude mcp remove --scope user warposs-browser`; Codex: back up to `config.toml.bak-warposs`, then write atomically with temp + rename keeping the file mode). Each Ok carries the agent name ("Claude Code" / "Codex"); skip agents whose CLI is not installed. 60 s timeout per command; errors are the last non-empty stderr line.

- [ ] **Step 1: Failing tests:** `adds_server_to_empty_config`, `adds_server_preserving_comments_and_other_servers`, `connect_is_idempotent` (adding twice yields one table), `replaces_stale_args`, `remove_drops_only_our_table`, `remove_when_absent_is_unchanged`, `has_server_detects_table`, `malformed_toml_is_error`.
- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement. Never run the real `claude mcp` or touch the real Codex config in tests.
- [ ] **Step 4:** Re-run; expect pass.

### Task 4: BrowserModel

**Files:**
- Create: `browser/model.rs`, `model_tests.rs`
- Modify: `app/src/lib.rs` (register the singleton next to iMirror's model, same gate), settings for the remembered URL (follow how WarpOss stores small per-user values, e.g. `tab_settings.rs` booleans; a string setting `browser.last_url`, `SyncToCloud::Never`).

**Interfaces:**
- Consumes: Tasks 1-3; the iMirror model's surface registration and frame asset pattern (`app/src/workspace/view/imirror/model.rs`, `surface.rs`, `client.rs` `decode_frame`).
- Produces:
  - `pub enum BrowserStatus { Idle, Starting, Live, PortInUse, ChromeMissing, Error(String) }`
  - `pub struct BrowserModel` (singleton) with: `pub fn status(&self) -> &BrowserStatus`, `pub fn url(&self) -> &str`, `pub fn current_frame_asset(&self) -> Option<...>` (same type iMirror's panel renders), `pub fn register_surface(&mut self, panel_id: EntityId, surface: SurfaceHandle, ctx)`, `pub fn unregister_surface(&mut self, panel_id: EntityId, ctx)`, `pub fn navigate(&mut self, input: &str, ctx)` (uses `normalize_address`), `pub fn reload(&mut self, ctx)`, `pub fn back(&mut self, ctx)`, `pub fn forward(&mut self, ctx)`, `pub fn send_mouse(&mut self, event: MouseInput, ctx)`, `pub fn send_key(&mut self, input: KeyInput, ctx)`, `pub fn answer_dialog(&mut self, accept: bool, prompt_text: Option<String>, ctx)`, `pub fn pending_dialog(&self) -> Option<&PendingDialog>`, `pub fn capture_screenshot(&mut self, ctx)` (emits `BrowserEvent::Screenshot(Result<ImageData, String>)`), `pub fn stop_browser(&mut self, ctx)`, `pub fn retry(&mut self, ctx)`, `pub fn agent_status(&self) -> Option<AgentStatus>`, `pub fn connect_agents(&mut self, ctx)`, `pub fn disconnect_agents(&mut self, ctx)`. Events: `BrowserEvent::{Changed, Screenshot(..), Toast(String)}`.
  - `pub enum MouseInput { Down { point: Vector2F, image_rect: RectF, click_count: u32 }, Up { point: Vector2F, image_rect: RectF }, Move { point: Vector2F, image_rect: RectF }, Wheel { point: Vector2F, image_rect: RectF, dx: f32, dy: f32 } }`
  - Behaviour per spec: start Chrome on the first `register_surface` of a launch (`decide_start`), write the pid file, `Target.setDiscoverTargets`, follow pages with `TargetFollower`, enable `Page` + `Runtime` on the followed session, `Page.setInterceptFileChooserDialog`, deny permissions via `Browser.setPermission`/`Browser.resetPermissions` defaults; screencast only while at least one surface is registered (stop on last unregister); widest-surface viewport via `Emulation.setDeviceMetricsOverride` debounced 150 ms with `Timer::after`; one `Page.captureScreenshot` after (re)start and after resize; decode frames off the main thread and keep only the newest; ack every frame; drop mouse input when `input_allowed` is false; clipboard bridge per spec; relaunch once on Chrome exit then `Error` with Retry; kill Chrome on app exit (`on_will_terminate`, see how other code hooks it); persist `url` on main-frame navigation.

- [ ] **Step 1: Failing tests** for the pure parts you factor out: `viewport_uses_widest_surface`, `screencast_runs_only_with_surfaces` (state transitions on register/unregister), `relaunch_once_then_error`, `dialog_state_round_trip`.
- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Re-run; expect pass.

### Task 5: Panel view and wiring

**Files:**
- Create: `browser/panel.rs`
- Modify: `app/src/workspace/view/right_panel.rs` (`RightPanelMode::Browser`), `app/src/workspace/header_toolbar_item.rs` (+ tests), `app/src/workspace/view.rs`, `app/src/workspace/action.rs`, `app/src/workspace/util.rs`, `app/src/workspace/mod.rs` (palette/bindings), and generalize iMirror's screenshot-to-chat path (`send_imirror_screenshot_to_chat` in `app/src/workspace/view.rs`, `RightPanelEvent::IMirrorScreenshot`) so the browser panel reuses it.

**Interfaces:**
- Consumes: Task 4's `BrowserModel` API; Task 1's `map_keystroke`.
- Produces:
  - `HeaderToolbarItemKind::Browser` (label `"Browser"`; pick a globe or browser icon from `Icon`, else add an SVG), `pub fn is_browser_supported() -> bool` (same gate as iMirror), in WarpOss defaults after Linear; greyed out with tooltip `"Google Chrome is not installed"` when `find_chrome()` is None (reuse `render_unavailable_panel_button` in `app/src/workspace/view.rs`).
  - `WorkspaceAction::ToggleBrowserPanel`, binding `workspace:toggle_browser_panel` (no default key), palette entries "Toggle browser panel", "Browser: Connect agents", "Browser: Disconnect agents", "Browser: Stop browser".
  - `BrowserPanelView`: header with back, forward, reload buttons, an address editor (Enter navigates; shows `BrowserModel::url` when not being edited), status dot (green Live, grey Starting/Idle, red otherwise), `•••` menu (Connect agents or Disconnect agents depending on `agent_status`, Screenshot to chat, Open in Chrome via `open <url>`, Stop browser), close button. Body: frame aspect-fit like iMirror's panel, with states "Google Chrome is not installed", "Starting Chrome…", "Port 9339 is in use by another program", error text with a Retry button. Dialog bar at the top of the body when `pending_dialog` is set (message, OK, Cancel, text field for prompts). Connect success toast: "Browser tool added for <agents>. Restart running agents to use it."
  - Key handling: while the page has focus, keystrokes go through `map_keystroke` before workspace keybindings; `PassToApp` falls through. Follow how the terminal/editor views claim keys first.
  - When done, remove `#![allow(dead_code)]` from `browser/mod.rs` and delete anything clippy reports as unused.

- [ ] **Step 1: Failing tests** in `header_toolbar_item_tests.rs`: `browser_follows_local_only_flag_on_macos`, `saved_configs_without_browser_still_deserialize`.
- [ ] **Step 2:** Run; confirm failure.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run all checks:
  - `cargo test -q -p warp --lib --features local_only_no_account -- browser header_toolbar imirror`
  - `cargo clippy -q -p warp --all-targets --tests --features local_only_no_account -- -D warnings`
  - `cargo clippy -q -p warp --all-targets --tests -- -D warnings`
  - then `rustfmt --edition 2024` on changed files only.
