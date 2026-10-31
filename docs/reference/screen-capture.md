# Screen snapshot capture (reference: OpenWhispr `macos-screen-keyframes`)

Source files (read-only reference, Mihir's OpenWhispr fork):

| File | Role |
| --- | --- |
| `resources/macos-screen-keyframes.swift` | Swift CLI helper. ScreenCaptureKit one-shot screenshots on a timer, change detection, JPEG writing, NDJSON events on **stderr**, commands on stdin. |
| `src/helpers/screenKeyframeIndex.js` | Pure JS: turns helper `frame` events into `frames.json` entries, keeps them sorted, and answers "which frame was on screen at offset t". |
| `src/helpers/meetingFinishedHook.js` | Pure JS: builds `meeting.json` and renders `meeting.md` by aligning transcript segments with frames; validates the optional "meeting finished" webhook/command config. |
| `resources/macos-window-bounds.swift` | Unrelated to capture itself: reports the System Settings window bounds so the onboarding permission guide can anchor to it. Documented at the end because the new app needs the same Screen Recording permission flow. |

Not in the snapshot: the Electron `ipcHandlers.js` that spawns the helper, parses its stderr, writes `frames.json`, and fires the hook. Where its behaviour matters it is inferred from the helper's protocol and from the identical spawn pattern in `src/helpers/audioTapManager.js`.

The DESIGN.md summary ("display that is presenting, else display under cursor, else main display") is a simplification. The real selection order is below and differs in two ways: in `auto` mode the fallback is the **Teams meeting window**, not a display, and there is **nothing Zoom- or Meet-specific** in the helper at all.

---

## 1. Process: `macos-screen-keyframes`

- Language: Swift, single file, frameworks `ScreenCaptureKit`, `CoreGraphics`, `ImageIO`, `UniformTypeIdentifiers`, `Foundation`.
- Minimum OS: macOS 14.0 (`@available(macOS 14.0, *)`; `SCScreenshotManager` is 14.0+). On older OS it emits `{"type":"error","code":"unsupported_os",...}` and exits 1.
- Build: no compile comment in the file; same recipe as the sibling helpers, e.g. `swiftc -O macos-screen-keyframes.swift -o macos-screen-keyframes`. The binary lives in `resources/bin/` and is copied by electron-builder `extraResources` (`"from": "resources/bin/", "to": "bin/"`, filter entry `"macos-screen-keyframes"`), so at runtime the host finds it at `<app>/Contents/Resources/bin/macos-screen-keyframes`.
- Permission: Screen Recording (TCC). The helper does not request it; the first `SCShareableContent` / capture call triggers the system prompt for the **calling process's** bundle. When the helper runs as a bare child process of the app, TCC attributes it to the responsible app (the parent `.app`), so the prompt shows the app's name.
- Dispatch queues: `com.openwhispr.screen-keyframes` (all state), `com.openwhispr.screen-keyframes.emit` (serialises writes to stderr).

### 1.1 CLI flags

All flags take one value. Unknown flags are ignored. Defaults and clamps are exact:

| Flag | Default | Clamp | Meaning |
| --- | --- | --- | --- |
| `--output-dir <path>` | `NSTemporaryDirectory()` | created with intermediates | Where `frame-*.jpg` are written |
| `--start-epoch-ms <double>` | process start, `Date().timeIntervalSince1970 * 1000` | none | Clock zero for `offsetMs`; the host passes the meeting's start so frames share the transcript clock |
| `--interval-ms <int>` | `1000` | `max(250, n)` | Timer tick: one capture attempt per tick |
| `--heartbeat-ms <int>` | `60000` | `max(5000, n)` | Save a frame anyway if nothing changed for this long |
| `--settle-ms <int>` | `1500` | `max(0, n)` | A changed picture must hold still this long before it is saved |
| `--threshold <double>` | `0.10` | `min(1, max(0.01, n))` | Fraction of thumbnail pixels that must change |
| `--max-long-edge <int>` | `1920` | `max(640, n)` | Output JPEG long edge in pixels |
| `--bundle-id <a,b,...>` | `com.microsoft.teams2,com.microsoft.teams` | comma-split, replaces default | Apps whose windows count as "the meeting" |
| `--exclude-bundle-id <id>` | none | repeatable, appends | Apps removed from **display** captures (pass the recorder's own bundle id so its window does not appear in slides) |

Constants not exposed as flags: `jpegQuality = 0.8`, thumbnail `64 x 36` grayscale, `pixelDeltaThreshold = 24`.

### 1.2 stdin commands

Read line by line on a detached thread (`readLine()`), trimmed, split on spaces:

- `presenting on` | `presenting off` | `presenting auto` — sets the presenting mode (see 2.2) and echoes `{"type":"presenting_mode","mode":"on"}`.
- `snapshot` — forces the next tick to save a frame (`reason: "manual"`).
- Anything else is ignored.
- **stdin EOF** (host closed the pipe or died) → `recorder.stop(); exit(0)`. This is the intended shutdown path.
- `SIGINT` / `SIGTERM` are caught via `DispatchSource.makeSignalSource` → stop timer, `exit(0)`.

### 1.3 Event protocol: NDJSON on **stderr**

Despite the task wording, **stdout is never written**. Every event is one `JSONSerialization` object followed by `0x0a`, written to `FileHandle.standardError` (same convention as `macos-audio-tap`, which keeps stdout free for PCM). The host must line-buffer stderr; `audioTapManager.js` does exactly this:

```js
stderrBuffer += chunk.toString();
let i = stderrBuffer.indexOf("\n");
while (i !== -1) {
  const line = stderrBuffer.slice(0, i).trim(); stderrBuffer = stderrBuffer.slice(i + 1);
  if (line) { try { onMessage(JSON.parse(line)); } catch { /* log non-JSON */ } }
  i = stderrBuffer.indexOf("\n");
}
```

Events (key order is not guaranteed; `JSONSerialization` sorts nothing):

| `type` | Fields | When |
| --- | --- | --- |
| `ready` | `outputDir: string` | After the output dir exists and the timer is running |
| `presenting_mode` | `mode: "auto"\|"on"\|"off"` | Ack of a `presenting` command |
| `frame` | `path: string` (absolute), `offsetMs: int`, `source: "teams_window"\|"display"`, `reason: "first"\|"source_switch"\|"manual"\|"change"\|"heartbeat"`, `changeScore: double` (rounded to 3 dp; `1` for first/source_switch/manual), `width: int`, `height: int` (pixels of the saved JPEG) | A JPEG was written |
| `error` | `code`, `message` | see below |

Error codes:

- `permission_denied` — `NSError.domain == SCStreamErrorDomain && code == SCStreamError.userDeclined.rawValue`. Screen Recording not granted.
- `capture_failed` — any other throw from `SCShareableContent` or `captureImage`.
- `write_failed` — `CGImageDestinationFinalize` returned false.
- `start_failed` — could not create the output dir (exit 1).
- `unsupported_os` — macOS < 14 (exit 1).

Error de-duplication: `lastErrorCode` holds the last code sent; a failing tick re-emits only when the code changes, and the slot is cleared on the next successful capture. So a missing permission produces exactly one event, not one per second.

Example session:

```
{"type":"ready","outputDir":"/Users/m/Library/.../frames"}
{"type":"frame","path":"/Users/m/.../frames/frame-000000312.jpg","offsetMs":312,"source":"teams_window","reason":"first","changeScore":1,"width":1680,"height":1050}
{"type":"presenting_mode","mode":"on"}
{"type":"frame","path":"/Users/m/.../frames/frame-000061230.jpg","offsetMs":61230,"source":"display","reason":"source_switch","changeScore":1,"width":1920,"height":1200}
{"type":"frame","path":"/Users/m/.../frames/frame-000093511.jpg","offsetMs":93511,"source":"display","reason":"change","changeScore":0.417,"width":1920,"height":1200}
{"type":"frame","path":"/Users/m/.../frames/frame-000153600.jpg","offsetMs":153600,"source":"display","reason":"heartbeat","changeScore":0.004,"width":1920,"height":1200}
```

---

## 2. Choosing what to capture (per tick)

Every tick (default 1 s) does, in order:

```swift
let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
```

1. `teamsWindows` = windows whose `owningApplication?.bundleIdentifier` is in `bundleIds` **and** `isOnScreen` **and** `windowLayer == 0` (normal window level; drops popovers, toolbars, tooltips).
2. `excluded` = `content.applications` whose bundle id is in `excludeBundleIds`.
3. If `presentingDisplay(content:)` returns a display → capture that **display** with `SCContentFilter(display: display, excludingApplications: excluded, exceptingWindows: [])`, `source = "display"`.
4. Else pick the **largest** Teams window by area (`teamsWindows.max(by: area)`) and require `frame.width >= 320 && frame.height >= 240` (rejects the minimised share bar and tiny notification panes). Capture it with `SCContentFilter(desktopIndependentWindow: meeting)` (the window is captured even if occluded or on another Space), `source = "teams_window"`.
5. Else return `nil`: nothing is captured, no event is emitted, and the dedupe state is left untouched.

A `busy` flag skips a tick while the previous capture is still awaiting ScreenCaptureKit, so slow captures do not pile up.

### 2.1 Teams-specific assumptions

- Default bundle ids: `com.microsoft.teams2` (new Teams) and `com.microsoft.teams` (classic). The comment: "The meeting window is the largest Teams window; the main chat window is usually behind it or smaller."
- Presenting detection relies on the Teams floating share toolbar (see 2.2) and is marked `TODO: confirm the toolbar's layer and size on a real call; the manual presenting on command covers the gap until then`. Treat `auto` as unverified.

### 2.2 Presenting mode (`presentingDisplay`)

| Mode | Result |
| --- | --- |
| `off` | `nil` → always capture the Teams window |
| `on` | `displayUnderCursor(content) ?? content.displays.first`. Cursor position comes from `CGEvent(source: nil).location` (global CG coordinates, top-left origin, same space as `SCDisplay.frame`); the display is `content.displays.first { $0.frame.contains(point) }`. If the cursor is on no display (should not happen) the first display is used. Note `displays.first` is *not* guaranteed to be the main display, though in practice it is. |
| `auto` (default) | Look for a window owned by one of `bundleIds` with `windowLayer > 0 && frame.height <= 120 && frame.width >= 200` — the heuristic shape of Teams' always-on-top "You're presenting" control bar. If found, the presenting display is `content.displays.first { $0.frame.intersects(toolbar.frame) }`. If not found → `nil` → Teams window capture. |

Zoom: nothing. Zoom's bundle id `us.zoom.xos` exists only in `src/helpers/meetingProcessDetector.js` (`BUNDLE_ID_MAP`: `us.zoom.xos → zoom`, `com.microsoft.teams(2) → teams`, `com.cisco.webexmeetingsapp → webex`, `com.apple.FaceTime → facetime`) which detects that a meeting app is running; it never feeds the keyframes helper. Passing `--bundle-id us.zoom.xos` would make the largest Zoom window the fallback target, but the toolbar heuristic was never tuned for Zoom's floating controls, and Meet-in-a-browser has no app-level bundle id to match. For the new app this is the main gap to fill (see Reuse plan).

### 2.3 ScreenCaptureKit configuration

```swift
let scale = min(1.0, Double(config.maxLongEdge) / Double(max(width, height, 1)))   // width/height are POINTS
let configuration = SCStreamConfiguration()
configuration.width  = max(1, Int(Double(width)  * scale * Double(filter.pointPixelScale)))
configuration.height = max(1, Int(Double(height) * scale * Double(filter.pointPixelScale)))
if max(configuration.width, configuration.height) > config.maxLongEdge {        // second clamp, in PIXELS
    let shrink = Double(config.maxLongEdge) / Double(max(configuration.width, configuration.height))
    configuration.width  = Int(Double(configuration.width)  * shrink)
    configuration.height = Int(Double(configuration.height) * shrink)
}
configuration.showsCursor = false
return try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: configuration)
```

- One-shot screenshot API (`SCScreenshotManager.captureImage`), **not** an `SCStream`. No stream to start/stop, no frame callbacks, no `SCStreamOutput`. Cost is one full capture per tick.
- `width`/`height` passed in are `display.width/height` (points) for a display, or `meeting.frame.width/height` (points) for a window. `filter.pointPixelScale` (Retina = 2) converts to pixels; the second clamp guarantees long edge ≤ `maxLongEdge` (1920) in pixels. A 1728 x 1117 pt MacBook display becomes 1920 x 1241 px; a 1920 x 1080 pt external 1x display stays 1920 x 1080.
- Everything else on `SCStreamConfiguration` is default: `pixelFormat` BGRA, no `sourceRect`, `capturesAudio = false`, no `queueDepth` relevance.
- Window capture uses `desktopIndependentWindow`, so the window is rendered standalone, with its own bounds and without overlapping windows; it works even when the window is behind others.

---

## 3. Dedupe / keyframe logic (`consider`)

Thumbnail: the captured `CGImage` is drawn into a `CGContext` of `64 x 36`, 8 bits per component, `CGColorSpaceCreateDeviceGray`, `CGImageAlphaInfo.none`, `interpolationQuality = .medium`. The 2304 bytes are the fingerprint.

Distance: `changedFraction(a, b)` = share of positions where `abs(a[i] - b[i]) > 24`. Returns 1 if sizes differ or arrays are empty.

Decision each tick, with `now = nowOffsetMs()`:

```
if lastSavedThumb == nil || source != lastSource || forceNext:
    save(reason = "first" | "source_switch" | "manual", score = 1); forceNext = false; return

score = changedFraction(lastSavedThumb, thumb)        # vs LAST SAVED, not previous tick
if score >= threshold (0.10):
    if candidateThumb exists and changedFraction(candidateThumb, thumb) < threshold/2 (0.05):
        if now - candidateSince >= settleMs (1500): save(reason = "change", score)
        # else keep waiting
    else:
        candidateThumb = thumb; candidateSince = now    # new/moving picture, restart settle clock
    return

candidateThumb = nil
if now - lastSavedAt >= heartbeatMs (60000): save(reason = "heartbeat", score)
```

Consequences worth keeping:

- Comparisons are against the last **saved** frame, so slow cumulative drift (a long scroll) eventually trips the threshold once; a slideshow produces one frame per slide.
- A change is saved only after it stops moving: a candidate must be re-observed within `threshold/2` for `settleMs`. With a 1 s tick and 1.5 s settle, the save happens on the 3rd tick (~2 s after the change). With a 5 s tick the same logic needs two ticks → ~5-10 s latency.
- Small motions (video tiles, cursor) fall under 10 % of a 64x36 grayscale thumbnail and do not trigger. Cursor is excluded anyway (`showsCursor = false`).
- Switching between `teams_window` and `display` always saves immediately (`source_switch`), which marks the moment screen sharing started/stopped.
- Heartbeat: when nothing changes, a frame is still saved every 60 s so a late transcript timestamp still has a recent image.
- `offsetMs` recorded on a frame is the **save** time, i.e. up to settle + capture latency *after* the picture actually changed. `frameAt` (section 4) therefore may return the previous frame for words spoken in the first ~2 s after a slide flip. Acceptable; a Rust port could stamp the candidate's `candidateSince` instead.

Save: `frame-%09d.jpg` of `offsetMs` (e.g. `frame-000061230.jpg`), JPEG via `CGImageDestinationCreateWithURL(url, UTType.jpeg.identifier, 1, nil)` with `kCGImageDestinationLossyCompressionQuality = 0.8`. One file per millisecond offset; a second save at the same ms overwrites (the JS index mirrors that, see 4). After a save: `lastSavedThumb`, `lastSavedAt = offsetMs`, `lastSource`, `candidateThumb = nil`.

Image format summary: JPEG, quality 0.8, sRGB/display colour space as produced by SCK, no alpha, long edge ≤ 1920 px, no EXIF/timestamps embedded (time lives only in the filename and the index).

---

## 4. `frames.json` index (`screenKeyframeIndex.js`)

Constants: `FRAME_INDEX_FILE = "frames.json"`, `FRAME_INDEX_VERSION = 1`. Written by the host in the same directory as the JPEGs.

`toFrameEntry(event)` → entry or `null` (malformed events are dropped, never indexed):

```js
{
  offsetMs: Math.round(event.offsetMs),                 // must be finite and >= 0
  file: event.path.split(/[\\/]/).pop(),                // basename only, index is relocatable
  source: event.source === "display" ? "display" : "teams_window",
  reason: typeof event.reason === "string" ? event.reason : "change",
  changeScore: finite ? Number(event.changeScore) : null,
  width: Number(event.width) || null,
  height: Number(event.height) || null,
}
```

`addFrame(frames, entry)` removes any existing entry with the same `offsetMs`, appends, sorts ascending by `offsetMs` (returns a new array).

`buildFrameIndex({ sessionId, noteId, startEpochMs, frames })`:

```json
{
  "version": 1,
  "sessionId": "…" ,          // host meeting-session id or null
  "noteId": 42,                // OpenWhispr note id or null
  "startEpochMs": 1761919331000,
  "frames": [
    {"offsetMs": 312,   "file": "frame-000000312.jpg", "source": "teams_window", "reason": "first",         "changeScore": 1,     "width": 1680, "height": 1050},
    {"offsetMs": 61230, "file": "frame-000061230.jpg", "source": "display",      "reason": "source_switch", "changeScore": 1,     "width": 1920, "height": 1200},
    {"offsetMs": 93511, "file": "frame-000093511.jpg", "source": "display",      "reason": "change",        "changeScore": 0.417, "width": 1920, "height": 1200}
  ]
}
```

`startEpochMs` is the same value passed to the helper as `--start-epoch-ms`; it is the bridge to the transcript clock.

`frameAt(frames, offsetMs)`: binary search for the **latest frame with `offsetMs <= t`**; if `t` is before the first frame, returns the first frame ("nothing earlier was captured"); `null` for an empty list or non-finite `t`. Requires `frames` sorted, which `addFrame` guarantees.

`parseTimestamp(value)`: accepts a number (ms), `"754000ms"`, `"754"` (seconds), `"12:34"`, `"1:02:03"` (h:m:s, decimals allowed) → ms, else `null`. Used by the CLI bridge for "what was on screen at 12:34".

---

## 5. Aligning frames with the transcript, and the `meeting.json` / `meeting.md` export

### 5.1 Transcript input shape (OpenWhispr note)

`note.transcript` is a string: a JSON array of segments (older notes: plain text). `parseStoredTranscript` keeps only segments with a string `text`. Fields used:

| Field | Meaning |
| --- | --- |
| `text` | segment text |
| `timestamp` | **epoch milliseconds**; `segmentEpochMs` accepts it only if `> 1e12`, anything smaller is treated as an unalignable relative time → `offsetMs: null` |
| `source` | `"mic"` or anything else (treated as system audio) |
| `speakerName`, `speakerIsPlaceholder`, `speaker` | diarization / AX-derived speaker labels |

`speakerLabel(segment)`: real `speakerName` (not placeholder) → that name; else `source === "mic"` → `"Me"`; else `speakerName || speaker || "Speaker"`.

### 5.2 Alignment

```js
startEpochMs = Number.isFinite(frameIndex?.startEpochMs) ? frameIndex.startEpochMs : firstSegmentEpoch;
offsetMs     = epoch != null && startEpochMs != null ? Math.max(0, epoch - startEpochMs) : null;
frame        = offsetMs != null ? frameAt(frames, offsetMs)?.file : null;
```

Both clocks are wall-clock epoch ms on the same machine: the helper computes `offsetMs = Date().timeIntervalSince1970*1000 - startEpochMs` and the transcript stores the segment's epoch ms, so alignment is a subtraction, no drift correction. Segments before `startEpochMs` clamp to offset 0.

### 5.3 `meeting.json` (`buildMeetingPayload`)

Constants: `MEETING_JSON_FILE = "meeting.json"`, `MEETING_MARKDOWN_FILE = "meeting.md"`, `MEETING_PAYLOAD_VERSION = 1`, `MEETING_FINISHED_EVENT = "meeting.finished"`. Both files are written into `exportDir`, the same directory as the frames, so the relative `file` names resolve.

```json
{
  "event": "meeting.finished",
  "version": 1,
  "noteId": 42,
  "title": "Weekly sync",                       // note.title || "Untitled meeting"
  "createdAt": "2026-10-31T14:02:11.000Z",     // note.created_at or null
  "startEpochMs": 1761919331000,
  "exportDir": "/Users/m/…/meetings/42",
  "files": { "json": "meeting.json", "markdown": "meeting.md", "frameIndex": "frames.json" },   // frameIndex null when no frames
  "summary": null,                             // note.enhanced_content (LLM summary) — not applicable to Meetings Tracker
  "notes": null,                               // note.content
  "plainTranscript": null,                     // only for legacy plain-text transcripts
  "transcript": [
    { "offsetMs": 61230, "speaker": "Priya", "source": "system", "text": "…", "frame": "frame-000061230.jpg" },
    { "offsetMs": 64900, "speaker": "Me",    "source": "mic",    "text": "…", "frame": "frame-000061230.jpg" }
  ],
  "frames": [
    { "offsetMs": 312, "file": "frame-000000312.jpg", "source": "teams_window", "reason": "first" }
  ]
}
```

Note `frames[]` in the payload is a projection (`offsetMs, file, source, reason`) without `changeScore/width/height`; the full data stays in `frames.json`.

### 5.4 `meeting.md` (`renderMeetingMarkdown`)

```
# <title>

Recorded: <createdAt>          (only if present)

## Summary                      (only if summary)
…
## Notes                        (only if notes)
…
## Transcript

![screen 01:01](frame-000061230.jpg)

[01:01] **Priya:** text…

[01:04] **Me:** text…

![screen 01:33](frame-000093511.jpg)

[01:33] **Priya:** text…
```

Rules: an image line is inserted **only when the frame for a turn differs from the previous turn's frame** (`lastFrame`), so an image appears once at the moment the screen changed and the following turns sit under it. `formatOffset(ms)` = `mm:ss`, or `h:mm:ss` when ≥ 1 h, floor to seconds, zero-padded. Turns without an offset have no `[..]` prefix. Legacy plain transcripts are dumped as one paragraph. Output ends with exactly one `\n`.

### 5.5 Hook config (`normalizeHookConfig`)

`{ url, command }` → only `http:`/`https:` URLs survive (`new URL` parse), `command` trimmed; returns `null` if neither. Out of scope for Meetings Tracker (no outbound calls), but trivial to keep for a user-defined "on meeting finished" shell command.

---

## 6. `macos-window-bounds.swift` (permission onboarding helper)

Not a capture component, but relevant for the Screen Recording permission flow. Compile: `swiftc -O macos-window-bounds.swift -o macos-window-bounds`. Invoked repeatedly (poll) with the caller's own pid as the single argument; prints one JSON line to **stdout**:

```json
{"settings":{"x":232,"y":232,"width":723,"height":804},"authPrompt":false,"frontmost":"settings","settingsRunning":true}
```

- Uses `CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)` — window owner pid, owner name, layer and bounds are available **without** Accessibility or Screen Recording (only `kCGWindowName` titles need Screen Recording). The list is front-to-back.
- System Settings is identified by `NSRunningApplication(processIdentifier:).bundleIdentifier == "com.apple.systempreferences"` (same id for System Preferences and System Settings), never by the localised owner name.
- "Settings window" = the largest layer-0 window ≥ 100 x 100 owned by that process. `authPrompt` is true if a smaller Settings window sits in front of it (a sheet, including the password sheet) or a window owned by `SecurityAgent`, `loginwindow` or `UserNotificationCenter` of dialog size is on layers 0...8 (the lock screen's shield windows are higher and must not count).
- `frontmost` is `"settings"`, `"self"` (pid matches argv[1]) or `"other"` based on the first layer-0 dialog-sized window; `settingsRunning` lets the guide stay alive while the dialog is on another Space.
- Rust: `core-graphics::window::copy_window_info` + `objc2-app-kit` `NSRunningApplication`, or keep the 120-line Swift binary as-is.

---

## 7. Electron-specific pieces and the Rust equivalent

| Electron / Node | What it does | Rust / Tauri |
| --- | --- | --- |
| `child_process.spawn(binPath, args)` with `stderr` piped, manual `\n` splitting + `JSON.parse` | Runs the helper, reads NDJSON | `tokio::process::Command::new(path).args(..).stdin(piped).stderr(piped).stdout(null)`, `BufReader::new(stderr).lines()`, `serde_json::from_str::<HelperEvent>` with `#[serde(tag = "type")]` |
| `process.resourcesPath + "/bin/macos-screen-keyframes"` (electron-builder `extraResources`) | Locates the binary | Tauri `bundle.externalBin: ["binaries/macos-screen-keyframes"]`, file named `macos-screen-keyframes-aarch64-apple-darwin`, launched via `tauri_plugin_shell` `app.shell().sidecar("macos-screen-keyframes")` or resolved path + `tokio::process` |
| `child.stdin.write("presenting on\n")` | Commands | `ChildStdin::write_all(b"presenting on\n")`; drop stdin to stop |
| `child.kill()` on app quit | Shutdown | Close stdin (helper exits 0 on EOF); fall back to SIGTERM after a timeout |
| `Date.now()` passed as `--start-epoch-ms`; transcript segments stamped with `Date.now()` | Shared clock | `SystemTime::now().duration_since(UNIX_EPOCH).as_millis()` at meeting start; store `started_at` in `meeting.json`; stamp segments with the same clock or directly as `offset_ms` from a `std::time::Instant` taken at the same moment |
| `fs.writeFileSync(frames.json)` after each frame | Index persistence | Rewrite `frames/frames.json` atomically (`tempfile` + rename) on each `frame` event, or append to a `.jsonl` and consolidate at meeting end |
| `systemPreferences` / `NSWorkspace` notifications in `meetingProcessDetector.js` | Meeting-app detection | `objc2-app-kit` `NSWorkspace` `didLaunchApplicationNotification`, or poll `NSRunningApplication::runningApplicationsWithBundleIdentifier` |

---

## 8. Reuse plan for Rust

### Day one: run the Swift helper unchanged as a sidecar

Copy `macos-screen-keyframes.swift` to `native/screen-frames/`, build with `swiftc -O -target arm64-apple-macos14.0`, place at `apps/desktop/binaries/macos-screen-keyframes-aarch64-apple-darwin`, declare in `tauri.conf.json` `bundle.externalBin`. Spawn per meeting from `mt-capture`:

```
macos-screen-keyframes \
  --output-dir  ~/Library/Application\ Support/MeetingsTracker/meetings/<id>/frames \
  --start-epoch-ms <started_at_ms> \
  --interval-ms 1000 --settle-ms 1500 --heartbeat-ms 60000 --threshold 0.10 --max-long-edge 1920 \
  --bundle-id us.zoom.xos,com.microsoft.teams2,com.microsoft.teams,com.apple.FaceTime \
  --exclude-bundle-id <meetings-tracker bundle id>
```

Keep the 1 s tick + 1.5 s settle rather than literally "every 5 s" from DESIGN.md: the settle logic is what makes one slide produce one frame, and the capture is cheap (one `SCScreenshotManager` call). If the 5 s cadence is wanted for CPU reasons, pass `--interval-ms 5000 --settle-ms 0` (settle still needs one confirming tick).

Host responsibilities in Rust (`mt-capture::screen`):
1. Parse stderr NDJSON into `enum HelperEvent { Ready, PresentingMode, Frame, Error }`.
2. Port `toFrameEntry` / `addFrame` / `buildFrameIndex` / `frameAt` as `FrameIndex` in `mt-core` (serde structs; `frame_at` = `partition_point`). Rename fields to the DESIGN.md snake_case (`offset_ms`, `file`, `source`, `reason`, `change_score`, `width`, `height`) and add `window_title`, `app` once the port can supply them. Keep `version: 1` semantics or bump to 2 for the new field names.
3. Drive `presenting on|off|auto` from the AX/meeting-detector adapter when it sees "You are sharing" / Zoom's green share toolbar, since `auto` is Teams-only and unverified.
4. Surface `permission_denied` as the Screen Recording onboarding step (deep link `x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture`).
5. Port `buildMeetingPayload` + `renderMeetingMarkdown` to `mt-core::export` producing `meeting.json` and `transcript.md` (DESIGN.md names). Drop `summary`, `notes`, `plainTranscript`, `noteId`, `event`; keep the "image once per frame change, `[mm:ss] **Speaker:** text`" rendering because it is what Claude reads over MCP.

### Later: port the helper to Rust (`objc2`)

| Swift | Rust |
| --- | --- |
| `SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)` | `objc2-screen-capture-kit` `SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler` with a `block2::RcBlock`, bridged to a `tokio::sync::oneshot` |
| `SCContentFilter(display:excludingApplications:exceptingWindows:)` / `(desktopIndependentWindow:)` | same class in `objc2-screen-capture-kit`; `SCWindow.title()` and `owningApplication().applicationName()` give `window_title`/`app` for free |
| `SCStreamConfiguration` width/height/`showsCursor` | same; set `pixelFormat = kCVPixelFormatType_32BGRA` explicitly |
| `SCScreenshotManager.captureImage(contentFilter:configuration:)` | `SCScreenshotManager::captureImageWithFilter_configuration_completionHandler` → `CGImage` (`objc2-core-graphics`) |
| `CGEvent(source: nil).location` | `core-graphics::event::CGEvent::new(source).location()` or `objc2-core-graphics` `CGEventCreate` |
| 64x36 gray thumbnail + 24-level delta | copy pixels out of the `CGImage` (`CGDataProvider` → BGRA), downsample with `image::imageops::resize(.., FilterType::Triangle)` to `Luma8` 64x36, same `changed_fraction`; or replace with `image_hasher` 16x16 DCT pHash and a Hamming-distance threshold as DESIGN.md proposes (store both while validating) |
| `CGImageDestination` JPEG q=0.8 | `image::codecs::jpeg::JpegEncoder::new_with_quality(w, 80)` or `turbojpeg` for speed; or stay on ImageIO via `objc2-image-io` |
| `DispatchSourceTimer` + `busy` | `tokio::time::interval(Duration::from_millis(interval_ms))` with `MissedTickBehavior::Skip`, capture `await`ed inline |
| stderr NDJSON + stdin commands | becomes an in-process `mpsc` channel of `FrameEvent`; keep the NDJSON form for a `meetings-capture --frames-only` debug CLI |

Crates: `objc2`, `objc2-foundation`, `objc2-screen-capture-kit`, `objc2-core-graphics`, `objc2-core-foundation`, `objc2-app-kit` (NSRunningApplication/NSWorkspace), `block2`, `core-graphics` (CGEvent, CGWindowListCopyWindowInfo), `image` (+ `image_hasher`), `turbojpeg` (optional), `serde`/`serde_json`, `tokio` (process, time, sync), `tauri-plugin-shell` (sidecar phase), `tempfile` (atomic index writes).

Gaps to resolve during the port, none of which the Swift helper answers:
- Zoom / Meet / FaceTime presenting detection (Zoom's floating "You are screen sharing" toolbar shape; Meet has no toolbar outside the browser).
- Which display is "main" (`CGMainDisplayID()` vs `displays.first`).
- Stamping a change frame with the time the change began rather than the time it settled.
- `window_title` in `frames.json` (needs `SCWindow.title`, available once Screen Recording is granted).
