# iMirror in Warp's right panel

WarpOss (`FeatureFlag::LocalOnlyNoAccount`) shows a live iPhone mirror from iMirror
(`/Volumes/Agent Storage/Projects/phone_screen_mirror`, bundle id `com.local.imirror`,
installed at `/Applications/iMirror.app`) inside Warp's right panel. macOS cannot embed
another process's window, so iMirror serves frames and accepts input over loopback HTTP
and Warp draws them.

## Discovery

iMirror writes `~/Library/Application Support/iMirror/embed.json` (mode 0600, directory
0700) once its server is listening, and deletes it on quit:

```json
{"version": 1, "port": 51234, "token": "<64 hex chars>", "pid": 1234}
```

- The server binds `127.0.0.1` only, on an OS-assigned port.
- The token is 32 random bytes (`SecRandomCopyBytes`), new for every launch.
- Warp treats the file as stale if `pid` is not running or `/v1/status` fails.

## Launch

If there is no live server, Warp runs `open -g -b com.local.imirror --args --embed`.

When iMirror is launched with `--embed`:

- It starts with `NSApp.setActivationPolicy(.accessory)`.
- It does not show its main window.
- It still starts capture and control exactly as it normally would.

**Idle exit.** In embed mode iMirror quits after 60 s with no authorized request. This
stops a hidden iMirror lingering after Warp's panel closes. The watchdog stops once
`/v1/embed {"active": false}` has been received.

If iMirror is already running normally, its server is already up and Warp uses it as-is.

## Requests

Every request must carry `Authorization: Bearer <token>`. Missing or wrong token → 401.

The server also rejects:
- a request whose `Host` is not `127.0.0.1:<port>` or `localhost:<port>` (421);
- a request carrying an `Origin` header (403). This blocks browser and DNS-rebinding
  access.

Bodies are JSON (`Content-Type: application/json`) and capped at 64 KiB (413).

### `GET /v1/status`

Response:

```json
{"connected": true, "width": 1179, "height": 2556, "control": "wda", "controlReady": true, "frameSeq": 812}
```

- `width` and `height` are the latest frame's pixel size; `0` means no frame yet.
- `control` is `"none"`, `"wda"` or `"coredevice"`. It reports whichever input path
  iMirror's own Control toggle would use.

### `GET /v1/frame?after=<seq>&maxWidth=<px>`

- Returns the newest frame as `image/jpeg`, quality about 0.7, scaled down so its width
  is at most `maxWidth`. It is never scaled up.
- Headers: `X-Frame-Seq: <u64>`.
- `after` is optional. When given, if the newest frame's seq is `<= after`, the server
  waits up to 1 s for a newer one, then answers `204 No Content`.
- With no frame at all yet, it answers 204.
- Encoding is lazy: only on request. Cache the last encoded (seq, maxWidth) result.
- Frames come from whichever source iMirror is showing: the USB capture
  `CVPixelBuffer`, or the WDA MJPEG stream.

### `POST /v1/input`

Coordinates are normalized to the frame: `0..1` across its width and height.

| type | body | maps to |
|---|---|---|
| tap | `{"type":"tap","x":0.5,"y":0.4}` | iMirror's existing tap path |
| drag | `{"type":"drag","points":[[x,y],...],"durationMs":300,"flick":false}` | existing drag/swipe path |
| scroll | `{"type":"scroll","x":0.5,"y":0.5,"dx":0,"dy":-0.1}` | existing two-finger scroll behaviour. `dx` and `dy` are fractions of the frame size. |
| text | `{"type":"text","text":"hi"}` | `typeText` |
| home | `{"type":"home"}` | Home |

Responses:
- `200 {"ok":true}` on success.
- `409 {"error":"control not ready"}` when no input path is ready.
- `400` on malformed input. Coordinates outside 0..1 count as malformed.

### `POST /v1/embed`

Body: `{"active": bool}`.

- `false` shows iMirror's main window, switches to `.regular` activation, activates the
  app and ends the idle watchdog. This is what "Open in iMirror" sends.
- `true` hides the window and switches back to `.accessory`.

## Warp side

- **Toolbar item.** A new `HeaderToolbarItemKind::IMirror`. It is available only when
  `LocalOnlyNoAccount` is enabled on macOS, and is placed by default in the left group
  after Tools Panel. It shows the iMirror app icon.
- **Opening the panel.** Clicking the icon toggles the right panel in iMirror mode. The
  right panel gets a content mode, `CodeReview` or `IMirror`.
  - The Diff button and the iMirror button each switch the open panel to their mode.
  - Clicking a button whose mode is already showing closes the panel.
- **Panel header.** Title "iMirror", a status dot, a Home button, an "Open in iMirror"
  button (sends `embed active:false`) and a close button.
- **Panel body.** The newest frame, aspect-fit and centered. There are states for:
  - iMirror not installed;
  - starting;
  - no phone connected;
  - live, with the control not ready (view only);
  - live.
- **Input.**
  - A click with under 4 px of movement and under 300 ms is a tap.
  - A longer press-and-move is a drag, with sampled points.
  - Wheel or trackpad scroll is batched to about 60 ms and sent as scroll.
  - Typed characters go as `text` while the panel has focus.
- **Frame loop.** It runs only while an iMirror panel is visible in some window. It
  long-polls `/v1/frame?after=<seq>&maxWidth=<panel px width>`. Only the current frame
  is kept in memory: no unbounded asset cache growth. On repeated failure it backs off
  and re-runs discovery and launch.
