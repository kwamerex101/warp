# Phone control Phase 1 (thin `phone_run`) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An agent in Lazy Terminal runs a whole typed phone check in one MCP call, `phone_run`, against an already-running WebDriverAgent, and gets back a step log, a status, and a small JPEG of the final screen.

**Architecture:** A new crate `crates/phone_mcp` (modelled on `crates/computer_use_mcp`) holds a WDA client behind a transport trait, the typed step model, the guards, the run loop, and an `rmcp` stdio server. The Lazy Terminal binary serves it as a hidden worker command, `lazy-terminal phone-mcp`, gated by `FeatureFlag::NativePhone`. Phase 1 talks to WDA directly over HTTP; app-side WDA ownership and the app IPC/token arrive in Phase 2. Registration in Claude Code and Codex reuses the browser panel's code, generalized to take a server spec.

**Tech Stack:** Rust 2024, `rmcp` 3.5 (workspace), `reqwest` 0.13, `tokio`, `serde`/`serde_json`, `schemars`, `image` 0.25 (jpeg/png), `clap` (warp_cli).

**Spec:** `docs/superpowers/specs/2026-12-17-native-phone-control-design.md` (Phase 1 of "Phases").

## Global Constraints

- New behaviour behind `FeatureFlag::NativePhone`; cargo feature `native_phone`, implied by `local_only_no_account` so the user's build gets it.
- AGENTS.md: `ctx` last; no `_`-prefixed unused params; inline format args; exhaustive matches (no `_` arms on our enums); tests in `${file}_tests.rs` included with `#[cfg(test)] #[path = "..."] mod tests;`; why-only comments.
- Stdout is the MCP protocol channel: log to stderr only (as `run_computer_use_mcp` does).
- Defaults from the spec: `max_steps` 30, `timeout_s` 120, stop after the same step fails twice.
- WDA settings applied once per session: `waitForIdleTimeout` 0, `animationCoolOffTimeout` 0.
- Join WDA's active session (from `GET /status` `sessionId`) before creating one; re-create only on `invalid session id`, once per request.
- The loop never stores or types a passcode; a locked phone ends the run with `needs_setup`.
- Final screenshot returned as JPEG, long edge at most 1024 px, quality 70. Full PNG only on failure or when asked.
- No Manina code. Validation order from AGENTS.md: targeted nextest while editing, then clippy, then `./script/format` once at the end.

## Decisions this plan makes (not in the spec)

- Phase 1 talks to WDA at `--wda-url` (default `http://127.0.0.1:8101`, the go-ios forward), not through the app. The per-launch token and loopback IPC are Phase 2.
- `open` by app name is left out (WDA cannot launch by name); Phase 1 has `launch`/`terminate` by bundle id and `open_url`.
- The spec's settle-and-frame-change check, the `moving` state, and the A-B-A-B bounce guard need the MJPEG stream and screen identity, so they move to Phase 3. Phase 1 settles with a fixed `settle_ms` (default 300) and relies on finds polling for their target.
- Visible text of the final screen needs the 3.2 s tree read, so it is opt-in (`include_text: true`) in Phase 1; OCR replaces it in Phase 3.

## Review Focus

1. **A label that matches several elements** (a list of "Delete" buttons): `tap` must tap nothing and fail listing the candidates; matches that all share one label (a row and its text) count as one target. Owned by Task 2.
2. **WDA unreachable or session lost mid-run** (the iMirror app restarting WDA): the step fails with a clear `failed` status and message naming WDA, never a panic or a hang past `timeout_s`. Owned by Task 5.
3. **Irreversible target without `confirm`** (`{"tap": "Send"}`, `{"tap": "Delete account"}`): the run stops with `needs_confirmation` before tapping. Owned by Task 4 and Task 5.
4. **Malformed steps** (unknown action, missing field, a step that is a string): rejected before anything touches the phone, naming the step index. Owned by Task 3.
5. **Phone locked at start**: `needs_setup` with "unlock the phone", no actions sent. Owned by Task 5.

---

### Task 1: Feature flag, crate skeleton, and `phone-mcp` worker command

**Files:**
- Modify: `crates/warp_features/src/lib.rs` (add `NativePhone` to `FeatureFlag`)
- Modify: `app/src/features.rs` (map `#[cfg(feature = "native_phone")] FeatureFlag::NativePhone`)
- Modify: `app/Cargo.toml` (feature `native_phone = []`; `local_only_no_account = ["native_phone"]`; dependency `phone_mcp.workspace = true`)
- Modify: `Cargo.toml` (workspace member and `phone_mcp = { path = "crates/phone_mcp" }`)
- Create: `crates/phone_mcp/Cargo.toml`, `crates/phone_mcp/src/lib.rs`, `crates/phone_mcp/src/stdio.rs`
- Create: `crates/warp_cli/src/phone_mcp.rs`; Modify: `crates/warp_cli/src/lib.rs` (`WorkerCommand::PhoneMcp(phone_mcp::PhoneMcpArgs)`, `#[clap(hide = true)]`, `#[cfg(not(target_family = "wasm"))]`)
- Modify: `app/src/lib.rs` (dispatch next to `ComputerUseMcp`)
- Test: `crates/warp_cli/src/lib_tests.rs`

**Interfaces:**
- Produces: `pub struct PhoneMcpArgs { pub wda_url: String /* default "http://127.0.0.1:8101" */, pub settle_ms: u64 /* default 300 */, pub runs_dir: Option<PathBuf> }`
- Produces: `pub struct PhoneMcpConfig { pub wda_url: String, pub settle: Duration, pub runs_dir: PathBuf }` and `pub fn run_stdio(config: PhoneMcpConfig) -> anyhow::Result<()>` in `phone_mcp`; `pub const SERVER_NAME: &str = "lazy-terminal-phone";`
- Produces: `fn run_phone_mcp(args: &warp_cli::phone_mcp::PhoneMcpArgs) -> Result<()>` in `app/src/lib.rs`: errors with "The phone MCP server is not enabled in this build" when the flag is off; logs to stderr; `runs_dir` defaults to `std::env::temp_dir().join("lazy-terminal-phone-runs")`.

- [ ] **Step 1: Write the failing CLI test** in `crates/warp_cli/src/lib_tests.rs`:

```rust
#[test]
fn parses_phone_mcp_worker() {
    assert!(is_worker_invocation("phone-mcp"));
    let args = Args::try_parse_from(["warp", "phone-mcp", "--wda-url", "http://127.0.0.1:9999"]).unwrap();
    let Some(Command::Worker(WorkerCommand::PhoneMcp(args))) = args.command() else {
        panic!("expected the phone-mcp worker, got {:?}", args.command());
    };
    assert_eq!(args.wda_url, "http://127.0.0.1:9999");
    assert_eq!(args.settle_ms, 300);
}
```

- [ ] **Step 2: Run it, expect FAIL** (`PhoneMcp` not defined): `cargo nextest run -p warp_cli parses_phone_mcp_worker`
- [ ] **Step 3: Implement** the args, the worker variant, the flag, the crate with an empty `rmcp` server (`ServerHandler` with `get_info` naming `SERVER_NAME`, no tools yet), `run_stdio` modelled on `crates/computer_use_mcp/src/stdio.rs` (current-thread runtime, stdin/stdout, shutdown signal), and the app dispatch.
- [ ] **Step 4: Run** `cargo nextest run -p warp_cli parses_phone_mcp_worker` (PASS) and `cargo check -p warp --features local_only_no_account` (builds).
- [ ] **Step 5: Commit** `git commit -m "Add phone-mcp worker command behind NativePhone"`

---

### Task 2: WDA client behind a transport trait

**Files:**
- Create: `crates/phone_mcp/src/wda.rs`, `crates/phone_mcp/src/wda_tests.rs`, `crates/phone_mcp/src/test_util.rs` (scripted transport)

**Interfaces:**
- Produces:
  - `pub(crate) trait Transport: Send + Sync { async fn request(&self, method: Method, path: &str, body: Option<serde_json::Value>) -> Result<(u16, serde_json::Value), WdaError>; }` (use `async-trait` or native async-in-trait with `Box<dyn>` avoided by generics, implementer's choice)
  - `pub(crate) struct HttpTransport { base: String, client: reqwest::Client }` (timeouts: 15 s per request)
  - `pub(crate) enum WdaError { Unreachable(String), Http { status: u16, body: String }, SessionLost }`
  - `pub(crate) struct Wda<T: Transport>` with:
    - `async fn status(&self) -> Result<WdaStatus, WdaError>` (`WdaStatus { ready: bool, session_id: Option<String> }`)
    - `async fn locked(&self) -> Result<bool, WdaError>` (`GET /wda/locked`)
    - `async fn find(&self, text: &str) -> Result<Find, WdaError>` where `pub(crate) enum Find { One(String), None, Ambiguous(Vec<String>) }`
    - `async fn click(&self, element: &str)`, `async fn tap(&self, x: f64, y: f64)`, `async fn type_text(&self, text: &str)`, `async fn press(&self, button: Button)` (`enum Button { Home }`), `async fn swipe(&self, dir: Direction)`, `async fn back(&self)` (left-edge swipe), `async fn open_url(&self, url: &str)`, `async fn launch(&self, bundle_id: &str)`, `async fn terminate(&self, bundle_id: &str)`, `async fn screenshot_png(&self) -> Result<Vec<u8>, WdaError>`, `async fn source_text(&self) -> Result<String, WdaError>` (labels of visible StaticText/Button nodes from `/source`, one per line)
    - all returning `Result<(), WdaError>` unless stated
- Session rule: reuse the session id from `status()`; create (`POST /session`) only if none; apply the two idle settings once per session; on a 404 whose `value.error == "invalid session id"`, drop the id and retry that request once.
- Find rule: exact predicate `label == X OR name == X OR value == X` (POST `/session/{id}/element`); on "no such element", contains predicate `label CONTAINS[c] X OR name CONTAINS[c] X` on `/elements`; one id → `One`; more than one: fetch `label` of up to 5; all equal (case-insensitive) and at most 5 → `One(first)`; else `Ambiguous(distinct labels)`. Escape `\` then `'` in X.

- [ ] **Step 1: Write the failing tests** in `wda_tests.rs` with the scripted transport:

```rust
#[tokio::test] async fn joins_active_session_before_creating_one()  // /status has sessionId "s1": no POST /session; next call uses /session/s1/...
#[tokio::test] async fn applies_idle_settings_once_per_session()      // two finds: exactly one POST /session/s1/appium/settings with waitForIdleTimeout 0 and animationCoolOffTimeout 0
#[tokio::test] async fn recreates_session_once_on_invalid_session_id() // first find 404 invalid session id, then POST /session -> "s2", retry succeeds; a second invalid -> Err(SessionLost)
#[tokio::test] async fn exact_match_skips_contains()                   // no POST .../elements
#[tokio::test] async fn contains_one_match_is_used()
#[tokio::test] async fn contains_same_label_matches_are_one_target()   // ids a,b both "General" -> One("a")
#[tokio::test] async fn contains_distinct_labels_are_ambiguous()       // "Delete 1","Delete 2" -> Ambiguous(vec!["Delete 1","Delete 2"])
#[tokio::test] async fn escapes_quotes_in_predicate()                  // text "it's" -> predicate contains "it\\'s"
#[tokio::test] async fn connection_refused_is_unreachable()            // HttpTransport to 127.0.0.1:1 -> Err(Unreachable(_))
```

- [ ] **Step 2: Run** `cargo nextest run -p phone_mcp wda` (FAIL: module missing)
- [ ] **Step 3: Implement** `wda.rs` to the interface above.
- [ ] **Step 4: Run** `cargo nextest run -p phone_mcp wda` (PASS)
- [ ] **Step 5: Commit** `git commit -m "Add WDA client with session joining and safe text matching"`

---

### Task 3: Typed steps

**Files:**
- Create: `crates/phone_mcp/src/steps.rs`, `crates/phone_mcp/src/steps_tests.rs`

**Interfaces:**
- Produces: `pub(crate) enum Step { OpenUrl(String), Launch(String), Terminate(String), Tap { target: String, confirm: bool }, Type(String), Key(Key), Home, Back, Swipe(Direction), WaitFor { text: String, timeout: Duration }, Screenshot }`, `pub(crate) enum Key { Return, Delete }`, `pub(crate) enum Direction { Up, Down, Left, Right }`
- Produces: `pub(crate) fn parse_steps(steps: &[serde_json::Value]) -> Result<Vec<Step>, String>`; wire forms exactly as the spec: `{"open_url": "..."}`, `{"launch": "bundle"}`, `{"terminate": "bundle"}`, `{"tap": "Log in", "confirm": true?}`, `{"type": "hello"}`, `{"key": "return"|"delete"}`, `{"home": true}`, `{"back": true}`, `{"swipe": "up"|...}`, `{"wait_for": "Welcome", "timeout_s": 10?}` (default 10 s), `{"screenshot": true}`. Errors read `step 3: unknown action "open"` / `step 2: "tap" needs a string` / `step 1: expected an object`.

- [ ] **Step 1: Write the failing tests:** `parses_every_action`, `tap_confirm_defaults_false`, `wait_for_timeout_defaults_to_10s`, `rejects_unknown_action_naming_index` (`parse_steps(&[json!({"tap":"A"}), json!({"open":"Settings"})])` → `Err("step 2: unknown action \"open\"")`), `rejects_non_object_step`, `rejects_wrong_value_type`, `rejects_two_actions_in_one_step`, `rejects_empty_list`.
- [ ] **Step 2: Run** `cargo nextest run -p phone_mcp steps` (FAIL)
- [ ] **Step 3: Implement** `parse_steps` (1-based indexes in messages).
- [ ] **Step 4: Run** (PASS)
- [ ] **Step 5: Commit** `git commit -m "Add typed phone steps"`

---

### Task 4: Guards and the irreversible-action check

**Files:**
- Create: `crates/phone_mcp/src/guards.rs`, `crates/phone_mcp/src/guards_tests.rs`

**Interfaces:**
- Produces: `pub(crate) fn is_irreversible(label: &str) -> bool`: true when a whole word (case-insensitive) is one of `send, pay, transfer, confirm, delete, remove, withdraw, submit, buy, purchase` or the phrase `sign out` / `log out`.
- Produces: `pub(crate) struct Progress` with `fn new() -> Self`, `fn step_failed(&mut self, index: usize) -> Option<StuckReason>` (second failure of the same step index), `fn tapped(&mut self, x: f64, y: f64) -> Option<StuckReason>` (third tap within 10 pt of the same point in a row); `pub(crate) enum StuckReason { SameStepFailedTwice, SamePlaceTappedThrice }` with a `Display` naming the reason.

- [ ] **Step 1: Write the failing tests:** `send_and_delete_are_irreversible` (`"Send"`, `"Delete account"`, `"Sign out"` → true), `words_inside_other_words_are_not` (`"Sender name"`, `"Payment history"`, `"Confirmed"` → false), `second_failure_of_same_step_is_stuck`, `failures_of_different_steps_are_not`, `third_tap_near_same_place_is_stuck`, `taps_far_apart_reset_the_count`.
- [ ] **Step 2: Run** `cargo nextest run -p phone_mcp guards` (FAIL)
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** (PASS)
- [ ] **Step 5: Commit** `git commit -m "Add run guards and irreversible-action check"`

---

### Task 5: The run loop

**Files:**
- Create: `crates/phone_mcp/src/run.rs`, `crates/phone_mcp/src/run_tests.rs`

**Interfaces:**
- Consumes: `Wda<T>` (Task 2), `Step` (Task 3), `is_irreversible`, `Progress` (Task 4).
- Produces: `pub(crate) struct RunRequest { pub goal: String, pub steps: Vec<Step>, pub max_steps: usize /* 30 */, pub timeout: Duration /* 120 s */, pub include_text: bool, pub full_screenshot: bool }`
- Produces: `pub(crate) enum RunStatus { Done, Stuck(StuckReason), Failed(String), NeedsSetup(String), NeedsConfirmation(String) }` (serialized as `"done" | "stuck" | "failed" | "needs_setup" | "needs_confirmation"` plus `reason`)
- Produces: `pub(crate) struct StepLog { pub index: usize, pub step: String, pub way: &'static str /* "rule" | "find" */, pub ms: u64, pub ok: bool, pub detail: String }`
- Produces: `pub(crate) struct RunResult { pub status: RunStatus, pub steps: Vec<StepLog>, pub final_jpeg: Option<Vec<u8>>, pub final_png: Option<Vec<u8>>, pub screenshots: Vec<PathBuf>, pub text: Option<String> }`
- Produces: `pub(crate) async fn run<T: Transport>(wda: &Wda<T>, req: RunRequest, settle: Duration, runs_dir: &Path) -> RunResult`
- Behaviour:
  1. `locked()` true → `NeedsSetup("unlock the phone")`, no other calls.
  2. More steps than `max_steps` → `Failed("too many steps: N > max_steps")` before acting.
  3. Each step: `Tap` finds its target, polling `find` every 150 ms until found or 5 s; `Ambiguous` fails the step with the labels; a found target whose label `is_irreversible` and `!confirm` → `NeedsConfirmation(label)` without clicking. `WaitFor` polls the same way up to its timeout. Other steps are rules (`way = "rule"`). Sleep `settle` after every acting step.
  4. A failed step is retried once (after `settle`); `Progress` turns the second failure into `Stuck`.
  5. `WdaError::Unreachable`/`SessionLost` → `Failed("WebDriverAgent ...: <msg>")` at once, no retry.
  6. The whole run is bounded by `timeout` (`tokio::time::timeout`) → `Failed("timed out after 120 s")` with the log so far.
  7. `Screenshot` steps save PNGs as `runs_dir/<goal-slug>-<unix-ms>/NN.png` and record the paths.
  8. End: always capture the final screen; `final_jpeg` = downscaled JPEG (long edge ≤ 1024, quality 70, `image` crate); `final_png` only when status is not `Done` or `full_screenshot`; `text` only when `include_text`.

- [ ] **Step 1: Write the failing tests** (scripted transport from Task 2):

```rust
#[tokio::test] async fn locked_phone_needs_setup_and_sends_nothing()       // only GET /wda/locked was called
#[tokio::test] async fn runs_steps_in_order_and_reports_done()             // launch, tap "General", wait_for "About" -> Done, 3 StepLogs ok
#[tokio::test] async fn ambiguous_tap_fails_without_clicking()             // no POST .../click; detail lists both labels
#[tokio::test] async fn irreversible_tap_without_confirm_stops_first()     // {"tap":"Send"} -> NeedsConfirmation("Send"), no click
#[tokio::test] async fn irreversible_tap_with_confirm_clicks()
#[tokio::test] async fn step_failing_twice_is_stuck()                      // Stuck(SameStepFailedTwice)
#[tokio::test] async fn unreachable_wda_fails_fast_with_message()          // Failed containing "WebDriverAgent"
#[tokio::test] async fn whole_run_times_out()                              // timeout 200 ms with a hanging transport -> Failed("timed out ...")
#[tokio::test] async fn too_many_steps_fails_before_acting()
#[tokio::test] async fn screenshot_steps_write_numbered_files()
#[tokio::test] async fn final_jpeg_is_downscaled_and_png_only_on_failure() // 2000x4000 PNG in -> JPEG long edge 1024; Done -> final_png None
#[tokio::test] async fn text_only_when_asked()                             // include_text false -> no GET /source
```

- [ ] **Step 2: Run** `cargo nextest run -p phone_mcp run` (FAIL)
- [ ] **Step 3: Implement** `run`.
- [ ] **Step 4: Run** (PASS)
- [ ] **Step 5: Commit** `git commit -m "Add the local phone run loop"`

---

### Task 6: MCP tools

**Files:**
- Create: `crates/phone_mcp/src/server.rs`, `crates/phone_mcp/src/server_tests.rs`; Modify: `crates/phone_mcp/src/lib.rs`
- Create: `crates/phone_mcp/tool_contract.json` (tool and argument names, as `computer_use_mcp` has)

**Interfaces:**
- Consumes: `Wda`, `HttpTransport` (Task 2), `parse_steps` (Task 3), `run`, `RunRequest`, `RunResult` (Task 5).
- Produces: `pub struct PhoneMcpServer` (`rmcp` `#[tool_router]`), tools:
  - `phone_run { goal: String, steps: Vec<Value>, max_steps: Option<usize>, timeout_s: Option<u64>, include_text: Option<bool>, full_screenshot: Option<bool> }` → text content: JSON `{status, reason?, steps:[...], screenshots:[paths], text?}`; image content: the final JPEG (`image/jpeg`); plus the PNG when present.
  - `phone_status {}` → JSON `{wda_url, reachable, ready, session_id, locked}`.
  - `phone_screenshot {}` → JPEG image content.
  - `phone_find { text }` → `"found"`, `"not found"`, or the ambiguous labels.
  - `phone_tap { x, y }`, `phone_type { text }`, `phone_home {}`, `phone_open_url { url }` → `"ok"`.
- Tool errors (bad steps, WDA unreachable) are tool results with `is_error: true` and the message, not protocol errors (as `computer_use_mcp::ToolError`).
- Tool descriptions say: write steps from the app's code, start from `open_url` or `terminate`+`launch`, one `phone_run` per check, `{"screenshot": true}` after each screen for a UI review.

- [ ] **Step 1: Write the failing tests** using an `rmcp` client over an in-memory duplex (pattern: `crates/computer_use_mcp/src/server_tests.rs`) and the scripted transport: `lists_all_tools_with_contract_names` (matches `tool_contract.json`), `phone_run_returns_json_and_jpeg`, `phone_run_bad_steps_is_tool_error` (`is_error == Some(true)`, message names the step), `phone_status_reports_unreachable_without_error_result`, `phone_find_reports_ambiguous_labels`.
- [ ] **Step 2: Run** `cargo nextest run -p phone_mcp server` (FAIL)
- [ ] **Step 3: Implement** the server and wire `run_stdio` to it.
- [ ] **Step 4: Run** `cargo nextest run -p phone_mcp` (all PASS)
- [ ] **Step 5: Commit** `git commit -m "Expose phone_run and single-action phone tools over MCP"`

---

### Task 7: Register the phone tools with Claude Code and Codex

**Files:**
- Modify: `app/src/workspace/view/browser/agents.rs` (generalize), `app/src/workspace/view/browser/agents_tests.rs`
- Create: `app/src/workspace/phone_agents.rs` (phone spec + model glue) with `phone_agents_tests.rs`
- Modify: `app/src/workspace/mod.rs` (command palette actions next to `workspace:browser_connect_agents`, lines ~824-831)

**Interfaces:**
- Produces in `agents.rs`: `pub struct McpServerSpec { pub name: &'static str, pub command: String, pub args: Vec<String> }`; `connect_agents`, `disconnect_agents`, `agent_status`, `codex_config_with_server`, `codex_config_without_server`, `codex_has_server` take `&McpServerSpec` (`interactive_path` keeps its current position). The browser passes `browser_spec()` = `{ name: "warposs-browser", command: "npx", args: mcp_args() }` so its behaviour is unchanged.
- Produces in `phone_agents.rs`: `pub fn phone_spec() -> Option<McpServerSpec>` = `{ name: "lazy-terminal-phone", command: <current_exe>, args: ["phone-mcp"] }` (`None` when `current_exe` fails).
- Palette actions `workspace:phone_connect_agents` ("Connect phone tools to Claude and Codex") and `workspace:phone_disconnect_agents`, shown only when `FeatureFlag::NativePhone.is_enabled()`; results reported with the same toast the browser uses.

- [ ] **Step 1: Write the failing tests:** in `agents_tests.rs`, `codex_config_with_server_writes_given_spec` (the phone spec produces `[mcp_servers.lazy-terminal-phone]` with `command` = exe path and `args = ["phone-mcp"]`, and leaves an existing `[mcp_servers.warposs-browser]` untouched); keep every existing browser test passing unchanged except for passing `&browser_spec()`. In `phone_agents_tests.rs`, `phone_spec_runs_this_binary_with_phone_mcp`.
- [ ] **Step 2: Run** `cargo nextest run -p warp agents` (FAIL)
- [ ] **Step 3: Implement** the generalization, the phone spec, and the palette actions.
- [ ] **Step 4: Run** `cargo nextest run -p warp agents phone_agents` (PASS)
- [ ] **Step 5: Commit** `git commit -m "Register Lazy Terminal phone tools with Claude and Codex"`

---

### Task 8: Lint, format, live check, and the exit test

**Files:** none new.

- [ ] **Step 1:** `cargo clippy -p phone_mcp -p warp_cli --all-targets --tests -- -D warnings` and `cargo clippy -p warp --features local_only_no_account --all-targets --tests -- -D warnings` (clean).
- [ ] **Step 2:** `./script/format` (run once, after all code changes).
- [ ] **Step 3: Live check** with WDA already running (iMirror app, or the iMirror MCP's auto-WDA) on the forward port: build, then drive `target/debug/lazy-terminal phone-mcp` with an MCP stdio client and run the Settings check `[{"terminate":"com.apple.Preferences"},{"launch":"com.apple.Preferences"},{"tap":"General"},{"tap":"About"},{"wait_for":"Model Name"},{"screenshot":true}]`. Expected: `status: "done"`, 6 step logs, one screenshot path, a JPEG with long edge ≤ 1024.
- [ ] **Step 4: Exit test (spec Phase 1):** the user's test tasks run end to end through `phone_run`. Record their wall time beside the same tasks through iMirror's `device_run_sequence`. The user still has to name the tasks; if they haven't, stop here and ask.
- [ ] **Step 5: Commit** any formatter changes: `git commit -m "Format phone MCP"`
