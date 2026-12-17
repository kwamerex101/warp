# Native phone control in Lazy Terminal (WebDriverAgent, local run loop)

Status: approved by the user, 2026-12-17. Review fixes folded in the same day.

## Intent

Phone use during development is too slow. Today a coding agent (Claude Code or Codex) in a Lazy
Terminal tab drives the iPhone through the iMirror MCP server one tool call at a time: look, think,
tap, repeat. Every step costs a full agent turn (several seconds) on top of the phone's own time.

The goal is "wayyy faster" phone use, built into Lazy Terminal only, with no dependency on iMirror.
Local models are fine. The user wants, later, to train a small local model that knows their own app,
so the design collects training data from day one.

Prior art: Manina (github.com/Manina-AI/manina, BUSL-1.1, read for the method, never copy code). Its
speed comes from one goal per agent call, a planner called once, a small model per step, a warm
connection, and hand-written rules for plain actions.

## Measured on the user's iPhone (2026-12-17)

iPhone19,4, iOS 27.3, over USB, WDA 16.14.2. Medians:

| Operation | Time |
|---|---|
| Tap (W3C actions) | 0.53 s |
| Screenshot (4 MB PNG) | 0.48 s |
| Find element by predicate | 0.43 s |
| Full UI tree (`/source`) | 3.2 s (excluding `visible`/`accessible` did not help) |
| MJPEG stream, default settings | 5 fps, first frame 0.26 s |
| HTTP round trip | 2 ms |

A WDA tap is no slower than Manina's Bluetooth pointer (0.3 to 0.9 s to move, then click), so the
user chose WDA over Bluetooth + AirPlay. The costly calls are the screenshot and the full tree, and
the design keeps both off the per-step path.

Also found: WDA serves one session at a time. iMirror's MCP server joins the active session, but the
iMirror app's health monitor replaces any session it did not create (noted in
`mcp-server/imirror_mcp.py`, `_ensure_session`), so clients keep invalidating each other. During these
timings a session was lost within seconds. This, together with the go-ios tunnel and forward dropping
(the WDA connection drops seen on 2026-12-15), is the likely cause of the flaky "View only" state. See
"Fixing the flaky connection" below.

## Goals

1. An agent hands the phone a goal (and optionally the steps) in **one tool call**. A loop inside
   Lazy Terminal does the steps locally and returns the outcome, a step log, and a final screenshot.
2. About 1 s per simple step (tap a labeled control), with no network calls beyond the phone.
3. Lazy Terminal is the single owner of WDA: it brings WDA up, holds the one session, notices when
   it wedges, and restarts it.
4. Every step is recorded as training data, and a screen map is built from runs.
5. Later: the panel shows the phone live from WDA's MJPEG stream instead of iMirror's frames.

## Non-goals (for now)

- Android (scrcpy later; the device abstraction leaves room).
- Bluetooth + AirPlay transport (kept as a fallback idea only).
- Several phones at once (design for one, do not block several).
- Voice control.
- Removing the iMirror panel. It stays until the native panel matches it.

## Anti-goals

- A loop that silently spins. Manina's demo spent about 3 minutes repeating one failed drag. The loop
  detects no progress and hands back to the agent fast.
- Reading the full UI tree on every step (3.2 s each).
- Fighting another WDA client for the session.
- The loop's own models sending phone screens to the cloud by default. (What the calling agent gets
  back is the same as today's iMirror tools send it.)
- Shipping Manina code or Manina-4B-HD weights (research-only license, which forbids QA work for a
  for-profit company).

## Constraints

- Mac: Apple M5 Pro, 48 GB RAM. A 2B to 8B vision model in MLX fits.
- WDA must already be built, signed and installed on the phone. A free Apple account's signature
  lasts 7 days; Lazy Terminal warns before it runs out and says how to re-sign. Building and signing
  WDA is not automated in this project.
- Bring-up uses go-ios (MIT), bundled in the app: userspace tunnel, `runwda`, and port forwards for
  WDA (device 8100) and MJPEG (device 9100). The logic mirrors iMirror's
  `mcp-server/wda_bringup.py`, ported to Rust.
- Lazy Terminal and iMirror must not drive the phone at once. When the native phone is on and
  iMirror is running, `phone_status` says so and asks the user to quit iMirror.
- AGENTS.md rules apply: new code behind `FeatureFlag::NativePhone`, `ctx` last, tests in
  `*_tests.rs`, exhaustive matches.

## Approaches considered

1. **Lazy Terminal talks to WDA directly** (chosen): exact taps, a UI tree for finds and free
   training labels, the same API on the Simulator later. Cost: WDA setup and flakiness, handled by
   owning its lifecycle and session.
2. **Keep iMirror's HTTP API, add only the loop**: keeps the iMirror dependency, no UI tree. Rejected.
3. **Bluetooth keyboard and pointer plus AirPlay mirror** (Manina's way): no WDA, but approximate taps,
   no tree, calibration, a Swift Bluetooth helper and a GPL receiver. Picked at first, then dropped
   after the timings showed WDA taps are as fast.

## Design

### Parts

```
app/src/phone/                     behind FeatureFlag::NativePhone
  device.rs        Device trait: tap, press, drag, swipe, type_text, key, home, open_app, open_url,
                   find, frame, tree. Room for Android.
  wda/
    bringup.rs     go-ios child processes (tunnel, runwda, forwards), health checks, restart
    client.rs      WDA HTTP client: one session held and re-created on "invalid session id",
                   settings (idle wait, MJPEG framerate and quality)
    stream.rs      MJPEG reader: latest frame + sequence number, settle detection
  run/             the local run loop
  locate.rs        OCR (Apple Vision) and the local vision model
  capture.rs       per-step training records and the screen map
  mcp/             the agent-facing tool server
app/src/workspace/view/phone/      the panel: status, setup help, latest frame, run progress
```

### Frames

The MJPEG stream is the loop's eyes, not screenshots. Lazy Terminal raises WDA's
`mjpegServerFramerate` (target 15 to 30 fps, measured against phone heat and CPU) and keeps the latest
frame. "Settled" is two frames about 150 ms apart that differ by less than a small threshold. A full
screenshot is taken only for the result returned to the agent and for training records.

### Fixing the flaky connection

The causes seen so far, and what Lazy Terminal does about each:

| Cause | Fix |
|---|---|
| Several clients fight over WDA's one session (the iMirror app's health monitor replaces sessions it did not create) | Lazy Terminal is the only client. Its own MCP tools go through the app and never open a session. It creates one session, keeps it, and re-creates it only on "invalid session id". If the session changes under it twice within a minute, it stops re-creating and reports `contention` (naming iMirror if it is running) instead of ping-ponging. |
| Port clashes with iMirror's forwards | Lazy Terminal forwards to its own free host ports, never 8100, 8101 or 9110. |
| go-ios children die (tunnel, `runwda`, forwards) | They are supervised child processes. An exit restarts the chain in order (tunnel, then `runwda`, then forwards), with backoff, and the panel shows which link is down. |
| WDA wedged: `/status` answers but commands hang | A watchdog pings `/status` every 2 s while a run or the panel is active. A command past its timeout, or two in a row, counts as wedged and restarts `runwda`. Every call has a timeout. |
| An action's outcome unknown after a transport failure | The loop never blindly repeats it: it looks at the next settled frame first, then decides. |
| WDA built for an older SDK than the phone (WDA reports SDK 27.2, phone runs 27.3) | `phone_status` shows the mismatch and says to rebuild WDA, as a likely source of drops. |
| WDA signature expired (7-day free signing) | Checked at bring-up; warned a day ahead. |
| Phone locks or sleeps mid-run | Checked before each run (`/wda/locked`): `needs_setup`. The setup help says to set Auto-Lock to Never while testing. |

Session settings applied once per session (from iMirror's measurements): idle and animation waits off
(`waitForIdleTimeout`, `animationCoolOffTimeout` = 0) and JPEG screenshots (`screenshotQuality`).

### The run loop

Input from the agent: `goal` (a label for the log and the screen map), `steps`, optional `max_steps`
(default 30) and `timeout_s` (default 120). `steps` is a list of typed actions: `{"open": "Settings"}`,
`{"open_url": "bmoni://dev/wallet"}`, `{"launch": "com.example.app"}`, `{"terminate":
"com.example.app"}`, `{"tap": "Log in"}` (a target described in words), `{"type": "hello"}`,
`{"key": "return"}`, `{"home": true}`, `{"back": true}`, `{"swipe": "up"}`,
`{"wait_for": "Welcome"}`, `{"screenshot": true}` (one per screen for a UI review). Any step may
carry `"confirm": true` (see the irreversible-action stop).

1. The steps run in order. Where the screen map already knows a step's screen and target, the step is
   replayed.
2. For each step, the fastest way that works:
   1. **Replay**: the screen map knows this screen and this target. Tap the stored element, no model.
   2. **Rules**: open, open_url, launch, terminate, home, back, type, key, swipe. No model.
   3. **WDA find**: exact label, name or value first, then a case-insensitive contains match (about
      0.43 s). Several distinct matches: the step fails with the candidates listed and nothing is
      tapped. Matches sharing one label count as one target.
   4. **OCR** on the settled stream frame (tens of ms).
   5. **Local vision model** returns a point or "not on screen" (phase 4, fallback only).
   6. Nothing found: the step fails.
3. After each action: wait for the stream to settle, capped at about 700 ms. A screen still moving at
   the cap (spinner, video) counts as `moving`, not as a failure, and the next step's find decides.
4. No-progress guards, each ending the run with `stuck` and saying which fired: the same step failing
   twice; 3 steps with no frame change; taps on the same place 3 times; bouncing between two screens
   (A, B, A, B).
5. **Irreversible actions stop first.** A step whose target reads as send, pay, transfer, confirm,
   delete or sign out (and their equivalents in the app's language) ends the run with
   `needs_confirmation` unless the agent's step carries `"confirm": true`. This matters for a wallet
   app.
6. With agent-given `steps` the run ends `done` after the last step and the agent judges the result.

Output: `status` (`done`, `stuck`, `failed`, `needs_setup`, `needs_confirmation`), the step log (step,
way used, time), the visible text on the final screen, and a downscaled JPEG of it (full-size PNG only
on failure, or when the agent asks). A locked phone ends the run at once with `needs_setup`; the loop
never stores or types a passcode. The loop never retries a whole run by itself.

Rebuilding the app is the agent's job (hot reload or `flutter run`, outside the loop). The loop's part
is making the next check start clean: `terminate` and `launch` steps, and a debug deep link straight
to a logged-in test state.

### Using the fact that it is the user's own app

- **Debug deep links** (`open_url` through WDA's URL endpoint) jump straight to a screen, replacing
  whole navigation sequences. The user adds them to their app's debug builds; this project documents
  the convention.
- **Semantics / accessibility labels** on key widgets make WDA finds and training labels reliable,
  which matters for Flutter apps.

### Training data and screen map

- After each step (cheap, no WDA calls): the frame before, the step, the way it was found, the point
  tapped, the frame after, and success. Stored locally under Lazy Terminal's data folder, one folder
  per run.
- The full UI tree (3.2 s) is read only at the end of a run or when a step fails. WDA serves one
  request at a time, so a tree read during the run would delay the next tap by 3.2 s.
- The screen map: screens identified from the frame (a perceptual hash plus the set of OCR'd text),
  never from the tree. Edges are the taps between screens. Built from runs, used for replay,
  invalidated when a replayed step fails.
- The tree gives exact element boxes, so each screenshot becomes many labeled examples without hand
  labeling.

### Local models

- Run in a separate local MLX server process, called over loopback, so a crash never takes down Lazy
  Terminal and models can be swapped.
- Locator: a permissively licensed vision grounding model, chosen by measuring tap accuracy and speed
  on the user's own screens (target under 0.5 s per locate). A fallback only: typed steps and exact
  finds keep models off the main path, which is where OpenDive's 1 to 3 s comes from.
- No planner in the first version. The calling agent reads the app's code and writes better steps
  than a small model would, so `{"do": ...}` free-text steps wait until runs show a need.
- Downloaded on first use with the user's consent, never bundled.
- If a model is trained later, it is one small action model trained on captured runs, not a planner
  plus a separate locator.

### How agents call it

Lazy Terminal registers an MCP server in Claude Code's and Codex's settings, reusing the registration
code the browser panel uses (`app/src/workspace/view/browser/agents.rs`, which today only registers
an outside `npx chrome-devtools-mcp`). The server itself is new work: a subcommand of the Lazy
Terminal binary that talks to the running app over loopback with a per-launch token. Tools:

- `phone_run(goal, steps?, max_steps?, timeout_s?)`: the loop. The main tool.
- `phone_screenshot()`, `phone_find(text)`, `phone_tap(x, y)`, `phone_type(text)`, `phone_home()`,
  `phone_open(app)`, `phone_open_url(url)`: single actions, for recovering after `stuck`.
- `phone_status()`: WDA up, session held, signature expiry, iMirror running, models ready.

### Phases

Ordered so speed arrives first and hardening second:

1. **Thin `phone_run`**: the MCP server, typed steps, rules, WDA finds, settle cap, no-progress
   guards, irreversible-action stop, JPEG + text result. Talks to a WDA that is already running
   (brought up by go-ios as today). Exit: the user's test tasks run end to end through `phone_run`.
2. **WDA ownership**: bring-up, single session, health and restart, and every fix in "Fixing the
   flaky connection". Exit: 200 single actions over 30 minutes with no session loss and no manual
   restart; a killed `runwda` or forward comes back on its own within 10 s.
3. **Stream, capture and replay**: MJPEG with raised fps for settle checks, OCR, data capture, screen
   map and replay. Exit: the test tasks run faster than the same tasks through iMirror's batch
   (both timed).
4. **Live video in the panel** from the MJPEG stream, and the local locator model as a fallback.
5. **Fine-tune** a small action model on the captured runs (LoRA in MLX), kept only if it beats the
   general model on the test tasks.

The baseline to beat is no longer one agent turn per tap: since 2026-12-17 iMirror's MCP runs whole
checks in one `run_sequence` call (`open_url`, `launch_app`, `screenshot` steps, contains matching)
and shares an auto-started WDA across sessions (phone_screen_mirror PRs #52 and #53).

## Decided by the user

- Build it in Lazy Terminal, not iMirror.
- Local model tapping first, faster video second.
- WebDriverAgent as the transport, after seeing the timings.
- Local models are fine; training a small model on their app is the longer-term aim.

## Calls made by the designer (open to correction)

- iPhone over USB from a Mac, one phone, first. Simulator later through the same WDA code.
- Typed `steps` format; no planner in the first version.
- Full tree reads only at run end or on failure; screens fingerprinted from frames.
- Folded in from the 2026-12-17 design review (Fable): settle cap, more no-progress guards, the
  irreversible-action stop, JPEG + text results, the phase order, and dropping the planner.
- Data capture on by default, stored locally.
- Defaults: 30 max steps, 120 s timeout, stop after the same step fails twice.

## Still open (the user's)

- One or two test tasks that define "wayyy faster" (for example: open the bmoni dev build, log in
  with the test account, reach the wallet screen). They are the phase 2 exit check and the model
  benchmark.

## Left to the builder

- MJPEG framerate and quality, settle and change thresholds, measured on the user's phone.
- Which local models, chosen by measurement.
- Screen fingerprint details.
- How the per-launch token and loopback socket are set up.
