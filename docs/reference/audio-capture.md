# Audio capture reference: system-audio tap and microphone listener (from OpenWhispr)

Source snapshot: `/home/claude/reference/openwhispr` (Mihir's fork, 28 files). Written for the Rust + Tauri 2 "Meetings Tracker" app described in `docs/DESIGN.md` (section 3.2 Capture). Everything below is taken from the files listed; where the snapshot is missing a dependency, that is stated explicitly rather than guessed.

Files covered

| File | Role |
| --- | --- |
| `resources/macos-audio-tap.swift` | Swift CLI. Creates a CoreAudio **process tap** over all system audio, converts to 16-bit mono PCM, writes raw PCM to stdout, JSON events to stderr. |
| `resources/macos-mic-listener.swift` | Swift CLI. Watches which **processes have the microphone open** (CoreAudio process objects) and prints text events to stdout. |
| `src/helpers/audioTapManager.js` | Electron main-process supervisor for the tap binary: spawn, start handshake, permission probe, stop, arch check. |
| `src/helpers/meetingSystemAudioWatchdog.js` | Tick-driven stall / device-change detector that restarts the tap (max 3 times). |
| `src/helpers/meetingSystemAudioHandover.js` | Windows-only fallback switch between native helper and renderer loopback (documented for completeness; not needed on macOS). |
| `src/helpers/meetingAudioActivityMonitor.js` | RMS-energy "is this channel active" state per channel (mic / system) with tails; feeds the auto-end controller. |

Related files read for context: `meetingDetectionEngine.js` (wires the monitor and the mic-listener state into auto-end), `meetingAutoEndController.js` (uses the mic-listener's PID evidence), `electron-builder.json` (bundling, Info.plist usage strings).

Not present in the snapshot (gaps): `src/helpers/meetingMicGate.js` (defines `MEETING_MIC_SILENCE_RMS`, `MEETING_MIC_SILENCE_PEAK`, `computeChunkStats`), `src/utils/audioUtils.js` (defines `MEETING_MIC_ACTIVITY_RMS`, `MEETING_SYSTEM_ACTIVITY_RMS`, `computePcm16Rms`), the `audioActivityDetector` module that spawns `macos-mic-listener` and parses its stdout, the renderer-side microphone capture (getUserMedia / AudioWorklet), and `package.json` (the `compile:audio-tap` script). Numeric thresholds therefore have to be chosen afresh for Rust; the structure around them is fully known.

---

## 1. `macos-audio-tap` (system audio)

### 1.1 Requirements and build

- macOS **14.2+** (`@available(macOS 14.2, *)`; the binary prints `{"type":"error","code":"unsupported_os","message":"macOS 14.2 or later is required"}` and exits 1 on older systems).
- Frameworks imported: `AVFoundation`, `AudioToolbox`, `CoreAudio`, `Foundation`.
- Compile (inferred from the imports; the mic listener's header shows the house style):
  `swiftc -O macos-audio-tap.swift -o macos-audio-tap -framework CoreAudio -framework AudioToolbox -framework AVFoundation -framework Foundation`
  OpenWhispr's npm script is `npm run compile:audio-tap` (honours `TARGET_ARCH=arm64|x64`); the output goes to `resources/bin/macos-audio-tap` and is shipped via `electron-builder.json` → `extraResources` filter `"macos-audio-tap"` into `Contents/Resources/bin/`.
- Info.plist strings the host app must carry (from `electron-builder.json` → `mac.extendInfo`):
  - `NSAudioCaptureUsageDescription`: "OpenWhispr uses system audio to capture other participants' audio from calls and meetings."
  - `NSMicrophoneUsageDescription`: "OpenWhispr uses the microphone to capture your voice for transcription."
  The process-tap permission is the TCC "System Audio Recording Only" / "Screen & System Audio Recording" item (Privacy & Security). The prompt is attributed to the **parent app bundle** that spawns the helper, which is why the usage string lives in the host's Info.plist.

### 1.2 CLI

```
macos-audio-tap [--sample-rate <Hz>] [--chunk-ms <ms>]
```

| Flag | Type | Default | Notes |
| --- | --- | --- | --- |
| `--sample-rate` | Double > 0 | `24000` | Output rate. Resampling is done in-process by `AVAudioConverter`. |
| `--chunk-ms` | Int > 0 | `100` | Stdout write granularity. |

Unknown arguments are skipped silently (`default: index += 1`). Invalid values fall back to defaults. There is no stdin protocol; the process runs until **SIGINT** or **SIGTERM**.

OpenWhispr always spawns it as:

```js
spawn(binaryPath, ["--sample-rate", "24000", "--chunk-ms", "100"], { stdio: ["ignore", "pipe", "pipe"] })
```

(`DEFAULT_SAMPLE_RATE = 24000`, `DEFAULT_CHUNK_MS = 100` in `audioTapManager.js`). 24 kHz is what OpenWhispr's streaming Orukeet path wanted; for sherpa-onnx models in Meetings Tracker pass `--sample-rate 16000` and nothing else changes.

### 1.3 How the tap is built (CoreAudio calls, in order)

All inside `AudioTapCapture.start()`:

1. **Describe the tap** — `CATapDescription()` with:
   ```swift
   tapDescription.name = "openwhispr-audio-tap"
   tapDescription.uuid = UUID()
   tapDescription.processes = []        // empty list ...
   tapDescription.isExclusive = true    // ... + exclusive = "everything EXCEPT these" = ALL processes
   tapDescription.isMono = true
   tapDescription.isMixdown = true      // mix all channels down to one
   tapDescription.isPrivate = true      // not visible to other apps' device lists
   tapDescription.muteBehavior = .unmuted   // audio keeps playing on the speakers
   ```
   So it is a **global mono mixdown tap of every process**, not a per-app tap. (To tap only Zoom you would put Zoom's `AudioObjectID` process object in `processes` with `isExclusive = false`. The process objects can be found exactly the way `macos-mic-listener.swift` enumerates them, see 2.3.)
2. **Create** — `AudioHardwareCreateProcessTap(tapDescription, &tapID)`. Failure here with `kAudioHardwareIllegalOperationError` (`'nope'`, 0x6E6F7065 = 1852797029) is mapped to `code: "permission_denied"` (see 1.6).
3. **Read the tap UID** — `AudioObjectGetPropertyData(tapID, kAudioTapPropertyUID)` → CFString.
4. **Create an aggregate device containing only the tap** — `AudioHardwareCreateAggregateDevice` with:
   ```swift
   kAudioAggregateDeviceNameKey:        "OpenWhispr Audio Tap"
   kAudioAggregateDeviceUIDKey:         "com.openwhispr.audio-tap.<UUID>"
   kAudioAggregateDeviceSubDeviceListKey: []          // no real devices
   kAudioAggregateDeviceTapListKey:     [[kAudioSubTapUIDKey: tapUID]]
   kAudioAggregateDeviceTapAutoStartKey: false
   kAudioAggregateDeviceIsPrivateKey:   true
   kAudioAggregateDeviceIsStackedKey:   false
   ```
5. **Wait for the device** — poll `kAudioDevicePropertyDeviceIsAlive` on the aggregate up to **20 × 100 ms = 2 s**; error `wait_for_device` otherwise.
6. **Read the tap's native format** — `AudioObjectGetPropertyData(tapID, kAudioTapPropertyFormat)` → `AudioStreamBasicDescription` (in practice Float32 at the default output device's rate, 44.1/48 kHz, 1 ch because of `isMono`). Build `AVAudioConverter(from: source, to: target)` where target is `pcmFormatInt16, sampleRate: config.sampleRate, channels: 1, interleaved: true`.
7. **IO proc** — `AudioDeviceCreateIOProcIDWithBlock(&procID, aggregateDeviceID, ioQueue) { _, inputData, _, _, _ in processInput(...) }`. Each callback wraps `inputData` in an `AVAudioPCMBuffer(bufferListNoCopy:)`, runs one converter pass (input block hands the buffer once, then `.noDataNow`), appends the Int16 bytes to `pendingPCM`, then flushes whole chunks.
8. **Start** — `AudioDeviceStart(aggregateDeviceID, ioProcID)`.
9. **Install invalidation listeners** (see 1.5) and emit the `start` event.

`stop()` does the inverse: `AudioDeviceStop`, `AudioDeviceDestroyIOProcID`, `AudioHardwareDestroyAggregateDevice`, `AudioHardwareDestroyProcessTap`, then **flushes the partial chunk** and emits `{"type":"stop"}`.

### 1.4 stdout: the PCM byte stream

- **Format**: raw PCM, **signed 16-bit little-endian, 1 channel, interleaved**, at `--sample-rate` Hz. No WAV header, no length prefix, no JSON on stdout. Byte order is native (little-endian on every supported Mac).
- **Chunk framing**: `chunkBytes = max(2, Int(sampleRate * chunkMs / 1000) * 2)`.
  - At 24 000 Hz / 100 ms: 2400 frames = **4800 bytes** per write.
  - At 16 000 Hz / 100 ms: 1600 frames = **3200 bytes** per write.
  Writes happen only when `pendingPCM.count >= chunkBytes` (`flushFullChunks`), so during normal operation every write is exactly `chunkBytes`. **Exception**: on stop, `flushPendingPCM()` writes whatever is left, which can be shorter than a chunk. A reader must treat stdout as a byte stream, not a sequence of fixed records (the JS side just forwards whatever `data` events deliver).
- **Silence**: CoreAudio keeps calling the IO proc while nothing is playing, so the helper emits digital-zero chunks continuously. This is what the watchdog's "stall" detector relies on (1.8): **no bytes for 6 s means the tap died, not that the call went quiet**.
- Writes use a `write(2)` loop (`writeAll`) that gives up silently on `<= 0`, so a closed pipe does not crash the helper; it keeps running until signalled.

### 1.5 stderr: JSON-lines event protocol

One JSON object per line, UTF-8, `\n` terminated, serialised through a single `emitQueue` so lines never interleave. The host must parse stderr **line by line** and ignore anything that is not JSON (the JS logs it as "Non-JSON stderr output").

| `type` | Fields | When |
| --- | --- | --- |
| `start` | `sampleRate` (int), `channels` (1), `bitsPerChannel` (16) | Tap running. This is the **start acknowledgement and the permission-granted signal**. |
| `stop` | – | Emitted after teardown on SIGINT/SIGTERM or after a start failure. |
| `warning` | `code`, `reason`, `message` | `code` is `"listener_unavailable"` (a property listener could not be added; capture continues) or `"device_invalidated"`. |
| `error` | `code`, `message`, `operation`, `status` | Fatal start failure (process then exits 1), or `convert_failed` mid-stream (process keeps running). |

Example lines:

```json
{"type":"start","sampleRate":24000,"channels":1,"bitsPerChannel":16}
{"type":"warning","code":"device_invalidated","reason":"default_output_changed","message":"System audio device changed (default_output_changed); capture may have stopped."}
{"type":"error","code":"permission_denied","message":"Failed to create process tap","operation":"create_process_tap","status":1852797029}
{"type":"stop"}
```

**Warning reasons** (`device_invalidated`): `"default_output_changed"` (listener on `kAudioObjectSystemObject` / `kAudioHardwarePropertyDefaultOutputDevice`) and `"device_not_alive"` (listener on the aggregate device / `kAudioDevicePropertyDeviceIsAlive`). The code deliberately does **not** watch `kAudioHardwarePropertyDevices` (fires on unrelated churn and the empty-subdevice aggregate stays alive anyway). Listener callbacks are coalesced with a 300 ms debounce (`asyncAfter(.now() + 0.3)`), and `device_invalidated` is reported **at most once per process lifetime** (`invalidationReported` latch). The helper does not try to recover itself; the host is expected to restart it (1.8).

**Error codes** (`code`), from `inferErrorCode`: `"permission_denied"` when `status == kAudioHardwareIllegalOperationError`, otherwise the operation name: `create_process_tap`, `get_tap_uid`, `create_aggregate_device`, `wait_for_device`, `get_tap_format`, `source_format`, `create_converter`, `register_ioproc`, `create_ioproc`, `start_device`. Runtime: `convert_failed`. Fallbacks in the top-level catch: `code: "start_failed"`, `operation: "start"`. Plus `unsupported_os` on < 14.2.

### 1.6 How permission failures surface

The tap has no explicit "request permission" API. The first `AudioHardwareCreateProcessTap` from an app without the TCC grant triggers the system prompt; while the prompt is up the call blocks, and if the user denies (or had denied before) it returns `kAudioHardwareIllegalOperationError`, which the helper reports as `{"type":"error","code":"permission_denied",...}` and exits 1.

`audioTapManager.js` turns that into a tri-state that it persists:

- File `<userData>/.system-audio-permission` containing the literal `granted` or `denied` (`_loadPermissionStatus` / `_persistPermissionStatus`). Anything else → `"unknown"`.
- `requestAccess()` → `_probeForAccess()`: spawns the helper with stdout **ignored** (`stdio: ["ignore","ignore","pipe"]`), waits up to **`REQUEST_TIMEOUT_MS = 60000`** (long, because the user may be reading the TCC dialog), resolves `{granted:true,status:"granted"}` on the `start` event, rejects with the error on `error` (status `denied` only if `code === "permission_denied"`, else `"unknown"`), and in every case kills the probe with SIGTERM. Exit before any event → `{granted:false, status: denied|unknown, error:"macOS audio tap exited (code N, signal S)"}`.
- `checkAccess()` returns `{granted, status}` where status ∈ `granted | denied | unknown | unsupported`. A running helper implies `granted`.
- `isSupported()` = `process.platform === "darwin" && compareVersions(process.getSystemVersion(), "14.2") >= 0`.

Electron-specific pieces here: `app.getPath("userData")` and `process.getSystemVersion()`. In Rust: `tauri::Manager::path().app_data_dir()` for the status file, and `NSProcessInfo.processInfo.operatingSystemVersion` (via `objc2-foundation`) or `sysinfo::System::os_version()` for the 14.2 check. Design note: Meetings Tracker needs Screen Recording for snapshots anyway; on macOS 14.4+ the tap permission is the sibling "System Audio Recording Only" entry in the same pane, so one onboarding step covers both.

### 1.7 Process supervision in `audioTapManager.js`

Constants: `START_TIMEOUT_MS = 3000`, `REQUEST_TIMEOUT_MS = 60000`, `STOP_TIMEOUT_MS = 5000`.

`start({onChunk, onError, onWarning})`:
1. Refuses on unsupported OS; if already running just swaps callbacks.
2. Awaits any in-flight permission probe first (so two helpers never hold taps at once).
3. `_prepareBinary()`: resolve path (candidates: `resources/bin/macos-audio-tap`, `resources/macos-audio-tap`, `<resourcesPath>/macos-audio-tap`, `<resourcesPath>/bin/...`, `<resourcesPath>/resources/bin/...`, `<resourcesPath>/app.asar.unpacked/resources/bin/...`), **Mach-O arch check** (first 8 bytes: magic `0xFEEDFACF` little-endian, cputype `0x0100000C` = arm64 / `0x01000007` = x86_64), `chmod 0755` if not executable.
4. Spawns; resolves when the `start` event arrives, rejects (and stops the child) on an `error` event, on exit before start (`"macOS audio tap exited before start (code …, signal …)"`), or after `START_TIMEOUT_MS` (`"Timed out starting macOS audio tap. Check System Audio permissions."`).
5. After start: every stdout `data` → `onChunk(Buffer)`; `warning` → `onWarning(message)`; `error` → `onError(Error{code,status,operation})`; unexpected exit (not during `stop()`) → `onError(new Error("macOS audio tap exited unexpectedly (code …, signal …)"))`.

`stop()`: sets `isStopping`, sends **SIGTERM**, waits for `exit`, escalates to **SIGKILL after 5 s**, then clears callbacks and the stderr buffer. The helper's SIGTERM handler flushes the trailing partial chunk and emits `stop` before exiting 0.

The stderr parser (`_consumeStderr`) accumulates into a string buffer, splits on `\n`, trims, `JSON.parse`s each non-empty line, and logs non-JSON lines. The `start` ack and a `device_invalidated` warning can arrive in the **same read**, which the watchdog has to tolerate (see `replacementStarting` below).

### 1.8 Stall / device-change watchdog (`meetingSystemAudioWatchdog.js`)

Pure state machine, no timers of its own: the owner calls `tick()` on an interval (OpenWhispr uses the 1 s auto-end ticker) and feeds it events.

Constants:

| Name | Value | Meaning |
| --- | --- | --- |
| `STALL_MS` | 6 000 | No stdout chunk at all for this long → restart (`reason: "no_audio_delivered"`). Only when `watchesDelivery: true` (always true for the macOS tap, because it writes a chunk every period even in silence). |
| `GONE_QUIET_MS` | 180 000 | Chunks arriving but all below the audibility threshold for 3 min **after having been audible once** → `onInterrupted({reason:"gone_quiet", recovering:false})`. Warning only; never restarts. |
| `MAX_RESTARTS` | 3 | Per session. On the 4th trigger it latches `recoveryFailed` and reports `recovering:false`. |
| `TICK_GAP_MS` | 5 000 | A gap between ticks longer than this means sleep / blocked main thread; `lastChunkAt`/`lastAudibleAt` are rebased to now so wake does not look like a dead tap. |

API: `start({systemAudioStrategy, watchesDelivery})`, `stop()`, `attachCapture({stop, start})` / `detachCapture()` (each bumps a `generation` counter so a restart that straddles session end stops the replacement helper instead of orphaning a tap), `recordChunk(audible)` (call per stdout chunk; `audible` = chunk RMS/peak above threshold), `reportDeviceInvalidated()` (call when the helper emits `warning.code === "device_invalidated"`; it is a decisive restart trigger, faster than waiting out the 6 s stall), `tick()`.

Restart sequence (`runRestart`): `await capture.stop()`; if generation/session unchanged, set `replacementStarting = true`, `await capture.start()`; if the generation moved while starting, stop the new helper. While a restart is in flight, further triggers are ignored except a `device_invalidated` from the **replacement** (detected via `replacementStarting`), which is queued as `pendingDeviceInvalidation` and replayed after the restart settles. After any restart (success or throw) `lastChunkAt` (and `lastAudibleAt` if ever set) are reset to now to give the fresh helper a clean 6 s window.

Callback shapes: `onInterrupted({systemAudioStrategy, reason, recovering})`, `onResumed()` (fires when audio becomes audible again after a `gone_quiet` report).

### 1.9 Native ↔ loopback handover (`meetingSystemAudioHandover.js`)

Windows-only concern: the Windows WASAPI helper can report `capture_silent` while a renderer-side loopback (`getUserMedia` on the default output) still hears audio, so a trial phase runs both and switches to the renderer stream once it hears audible audio the helper missed for `CONFIRM_MS = 1000`. Phases: `native → trial → renderer`; `acceptNativeChunk(buf) → bool`, `acceptRendererChunk(buf) → "send" | "drop" | "takeover"`, `reset()`. Audibility = `rms >= MEETING_MIC_SILENCE_RMS || peak >= MEETING_MIC_SILENCE_PEAK` from `meetingMicGate.js` (not in snapshot). **Not needed on macOS**; on macOS there is a single system source (the tap) and the watchdog does the recovery.

### 1.10 Channel activity monitor (`meetingAudioActivityMonitor.js`)

Energy-based, timer-free. `recordChunk(source, buffer)` with `source ∈ {"mic","system"}` computes `computePcm16Rms(buffer)` (Int16 LE mono assumed) and sets a per-channel `pending` flag once the threshold is crossed (then skips further RMS work until the next tick). `tick(nowMs)` turns `pending` into `lastActiveAt = nowMs` and declares the channel active while `nowMs - lastActiveAt < tailMs`.

| Channel | Threshold constant (value not in snapshot) | Tail |
| --- | --- | --- |
| `mic` | `MEETING_MIC_ACTIVITY_RMS` | `MIC_ACTIVITY_TAIL_MS = 2000` |
| `system` | `MEETING_SYSTEM_ACTIVITY_RMS` | `SYSTEM_ACTIVITY_TAIL_MS = 1000` |

Tick cadence: `AUTO_END_TICK_MS = 1000` in `meetingDetectionEngine.js` (`_startAutoEndTicker`: monitor `tick()` first, then auto-end controller `tick()`). `onActivityChanged({micActive, systemActive})` fires only on change. Note the comment: activity is judged from **sample energy, never chunk arrival**, because loopback helpers stream digital zero continuously.

---

## 2. `macos-mic-listener` (who is using the microphone)

### 2.1 Purpose

Detects when **another process** opens or closes the microphone, with PID attribution. OpenWhispr uses it for (a) "a meeting app just grabbed the mic, offer to record" and (b) auto-end: "the app that held the mic released it and the system channel is quiet → the call is over" (`meetingAutoEndController.js`, mode `ownership`). It does **not** capture audio.

### 2.2 Build and CLI

```
swiftc -O macos-mic-listener.swift -o macos-mic-listener -framework CoreAudio -framework Foundation
```
(from the file header.) Shipped as `Contents/Resources/bin/macos-mic-listener`.

```
macos-mic-listener                    # run forever, emit events on stdout
macos-mic-listener --print-default-input   # print {"name":"...","id":"<device UID>"} and exit 0
```

`--print-default-input` reads `kAudioHardwarePropertyDefaultInputDevice`, then `kAudioObjectPropertyName` and `kAudioDevicePropertyDeviceUID`; failures print a plain-text line to stderr and exit 1. Runs until SIGINT/SIGTERM (handlers remove all listeners, exit 0).

### 2.3 stdout protocol (plain text lines, `\n`, flushed per line)

| Line | Mode | Meaning |
| --- | --- | --- |
| `CAPABILITY PID` | process | Per-process attribution is available (macOS 14+). Followed immediately by one `MIC_START <pid>` per process currently capturing. |
| `MIC_START <pid>` | process | Process `<pid>` began running input. |
| `MIC_STOP <pid>` | process | Process `<pid>` stopped running input. Within one reconcile pass all `MIC_STOP`s are printed before `MIC_START`s, PIDs ascending. |
| `CAPABILITY AGGREGATE` | aggregate | Fallback: only "some input device is running somewhere" is known. Followed by the current `MIC_ACTIVE` / `MIC_INACTIVE`. |
| `MIC_ACTIVE` / `MIC_INACTIVE` | aggregate | Any input device's `kAudioDevicePropertyDeviceIsRunningSomewhere` changed. |

Diagnostics go to stderr as plain text. The JS consumer (not in snapshot) exposes this as `getExternalMicState() → {reliable, externalMicActive}` and an event `"external-mic-state-changed"`; `reliable` corresponds to being in PID mode, and `externalMicActive` to "some PID other than our own is in the active set". The mode can **change at runtime** (`CAPABILITY AGGREGATE` after `CAPABILITY PID` and back), so a consumer must handle a capability line at any time.

### 2.4 CoreAudio APIs used

Process mode (preferred):
- `kAudioHardwarePropertyProcessObjectList` on `kAudioObjectSystemObject` → `[AudioObjectID]` of process objects; a listener on it triggers `reconcileProcessMonitoring()`.
- Per process object: `kAudioProcessPropertyPID` (pid_t), `kAudioProcessPropertyIsRunningInput` (UInt32, listener installed per object), `kAudioProcessPropertyBundleID` (CFString).
- **Exclusion**: `com.apple.CoreSpeech` is never counted as active ("also processes ordinary playback, so it is not evidence of a meeting"). A Rust port should also exclude its own PID.
- Snapshot semantics (`prepareProcessSnapshot`): an object whose PID or IsRunningInput read fails is skipped (process vanished mid-enumeration); if the list is non-empty but **no** object is readable, the snapshot is `nil` and the listener falls back to aggregate mode.

Aggregate mode (fallback):
- `kAudioHardwarePropertyDevices` → filter devices that have ≥1 input channel via `kAudioDevicePropertyStreamConfiguration` (scope `kAudioObjectPropertyScopeInput`).
- Listener per device on `kAudioDevicePropertyDeviceIsRunningSomewhere`; listener on the device list to re-register when devices come and go.

All callbacks are `AudioObjectPropertyListenerProc` C callbacks that hop to the main queue (`DispatchQueue.main.async`) and the program runs `CFRunLoopRun()`.

### 2.5 Timing

- Heartbeat timer every **5 s** (`DispatchSource.makeTimerSource`, first fire at +5 s). In PID mode it re-reconciles (listeners can be missed). In aggregate mode it re-checks state and, every **6 heartbeats = 30 s** (`processRetryHeartbeats = 6`), retries `startProcessMonitoring()`; on success it emits `CAPABILITY PID` plus the current `MIC_START` set.
- Downstream debounce lives in `meetingAutoEndController.js`: `OWNERSHIP_CONFIRM_MS = 5000` (a `MIC_STOP` must stand uncontradicted for 5 s with the system channel quiet before it ends a recording; device flaps emit `MIC_STOP`+`MIC_START` in one pass), `OWNERSHIP_MIN_ACTIVE_MS = 30000` (a mic hold shorter than 30 s — Siri, a permission prompt, the Sound settings meter — does not count as ownership), `SILENCE_WINDOW_MS = 60000` / `FAST_SILENCE_MS = 10000` for the energy-based fallback, `TICK_GAP_MS = 5000` sleep guard.

### 2.6 Tests baked into the binary

Compiling with `-D MIC_LISTENER_STATE_TEST` turns the file into a fixture runner: argv[1] is JSON `[{objectID,pid,inputRunning,bundleID}]` → prints `{"pids":[...],"active":[...]}` or `null`; `--recover-from-aggregate '{"startSucceeds":bool,"activePids":[...]}'` → prints `{"mode":"process"|"aggregate"}`. Useful as a spec for a Rust port's unit tests.

---

## 3. Microphone capture (what the snapshot does and does not show)

OpenWhispr captures the user's own microphone in the **renderer** (Chromium `getUserMedia` + AudioWorklet, with an optional WebRTC AEC helper `meeting-aec-helper` the design doc already rules out). None of that code is in the snapshot. What is known from the main-process side:

- Mic PCM reaches the main process as Int16 LE mono chunks tagged `source: "mic"` (`recordMeetingAudioChunk("mic", buffer)`), same shape as the system chunks, so every downstream component (activity monitor, watchdog audibility, diarization input) is format-agnostic between the two channels.
- The mic listener (section 2) is the only *main-process* microphone component, and it observes other apps, not the user's audio.

For Meetings Tracker the design already decides this: `cpal` input stream at 16 kHz mono (or the device's native rate + `rubato` resample), producing the same Int16 LE chunk shape.

---

## 4. Electron-specific pieces and their Rust equivalents

| Electron / Node | Rust / Tauri 2 |
| --- | --- |
| `child_process.spawn(bin, args, {stdio})` with `stdout.on("data")` / `stderr.on("data")` | `tokio::process::Command` (or `tauri_plugin_shell::ShellExt::shell().sidecar("macos-audio-tap")`), `tokio::io::BufReader::lines()` on stderr, `read_buf` on stdout. Set `kill_on_drop(true)`. |
| `child.kill("SIGTERM")` then `SIGKILL` after 5 s | `nix::sys::signal::kill(Pid, SIGTERM)` then `tokio::time::timeout(5s, child.wait())` then `child.kill()`. |
| `app.getPath("userData")/.system-audio-permission` | `app.path().app_data_dir()?.join(".system-audio-permission")` (or a key in the settings store). |
| `process.getSystemVersion()` + `compareVersions(..., "14.2")` | `NSProcessInfo::processInfo().operatingSystemVersion()` via `objc2-foundation`, or `sysinfo`. |
| `process.resourcesPath`, `app.asar.unpacked` lookup | Tauri `externalBin` in `tauri.conf.json`; resolved by `sidecar()` or `app.path().resource_dir()`. Binary must be named `macos-audio-tap-aarch64-apple-darwin` for Tauri's target-triple suffixing. |
| Mach-O magic/cputype check | Unnecessary when Tauri bundles per-target sidecars; keep as a cheap sanity check if desired (`goblin` crate or 8-byte read). |
| `webContents.send("meeting-auto-end-requested", …)`, `broadcastToWindows` | `app.emit("meeting-auto-end-requested", payload)` / `Window::emit`. |
| `setInterval(1000)` tick with `.unref()` | `tokio::time::interval(Duration::from_secs(1))` in a spawned task; cancel via `CancellationToken`. |
| `Buffer` RMS over Int16 | `bytemuck::cast_slice::<u8, i16>` then `f64` sum of squares. |
| `electron-builder.json` → `mac.extendInfo` usage strings | `tauri.conf.json` → `bundle.macOS.infoPlist` / `Info.plist` file with `NSAudioCaptureUsageDescription`, `NSMicrophoneUsageDescription`, `NSScreenCaptureUsageDescription`. |

---

## 5. Reuse plan for Rust

### Run unchanged as sidecars (day one)

1. **`macos-audio-tap`** — copy `resources/macos-audio-tap.swift` to `native/audio-tap/`, compile with the swiftc line in 1.1, bundle as Tauri `externalBin`. Spawn with `["--sample-rate","16000","--chunk-ms","100"]` → 3200-byte Int16 LE mono chunks on stdout, JSON lines on stderr. Nothing in the protocol is OpenWhispr-specific except the strings `"openwhispr-audio-tap"` / `"OpenWhispr Audio Tap"` / `"com.openwhispr.audio-tap.<uuid>"`, which can be renamed with no behavioural change (`isPrivate = true` means no user ever sees them anyway).
2. **`macos-mic-listener`** — optional for v1 (DESIGN.md's open question on auto-start). If used, run it unchanged and parse the five line types in 2.3. Its `--print-default-input` mode is redundant with `cpal::default_host().default_input_device()`.

### Port to Rust (mt-capture)

- `audioTapManager.js` → `SystemAudioTap` struct: `check_access()`, `request_access()` (probe with 60 s timeout), `start()` (3 s start timeout waiting for the `start` line), `stop()` (SIGTERM, 5 s, SIGKILL), persisted tri-state permission. Deserialise stderr with `serde` using an internally tagged enum on `type` (`start | stop | warning | error`) with `#[serde(other)]` for forward compatibility.
- `meetingSystemAudioWatchdog.js` → `TapWatchdog` with the same four constants (6 s stall, 180 s quiet, 3 restarts, 5 s tick-gap) and the generation counter; it is already written as a pure state machine so the port is mechanical and unit-testable without audio.
- `meetingAudioActivityMonitor.js` → `ChannelActivity` (RMS threshold + 2 s / 1 s tails, 1 s tick). Choose thresholds empirically since the constants are missing from the snapshot; a starting point is RMS ≈ 0.01 full-scale (≈ 330 on Int16) for system and slightly higher for mic.
- `meetingAutoEndController.js` constants (5 s / 30 s / 60 s / 10 s) if auto-stop is wanted.
- Skip `meetingSystemAudioHandover.js` (Windows-only).

### Later: replace the Swift tap with Rust (milestone 6)

Reproduce 1.3 step by step with `objc2-core-audio` (has `CATapDescription`, `AudioHardwareCreateProcessTap`, `AudioHardwareCreateAggregateDevice`, the `kAudioAggregateDevice*` / `kAudioSubTapUIDKey` / `kAudioTapProperty*` constants and `AudioDeviceCreateIOProcIDWithBlock` via `block2`), plus `objc2-foundation` / `objc2-core-foundation` for the CFDictionary. Replace `AVAudioConverter` with `rubato` (`SincFixedIn` or `FftFixedIn`) from the tap's native rate (read `kAudioTapPropertyFormat`) to 16 kHz, Float32 → i16 by scaling and clamping. Keep the two invalidation listeners (`kAudioHardwarePropertyDefaultOutputDevice` on the system object, `kAudioDevicePropertyDeviceIsAlive` on the aggregate) with a 300 ms coalescing window, and the IO-proc-never-blocks rule: push converted frames into a `ringbuf`/`crossbeam_channel` and do all I/O on another thread. Alternative route worth a spike: `screencapturekit` crate's `SCStream` with `capturesAudio = true` gives system audio **and** the screen frames from one permission and one API, but it is per-display/per-app rather than a global mixdown.

### Crates

| Need | Crate |
| --- | --- |
| Sidecar spawn, async pipes | `tokio` (process, io), `tauri-plugin-shell` |
| Signals | `nix` (`signal::kill`) |
| Event parsing | `serde`, `serde_json` |
| Mic capture | `cpal` |
| Resampling | `rubato` |
| Byte ↔ i16 views | `bytemuck` |
| Lock-free audio buffers | `ringbuf` or `crossbeam-channel` |
| CoreAudio tap (port) | `objc2-core-audio`, `objc2-foundation`, `objc2-core-foundation`, `block2`; `coreaudio-sys` for anything the framework crate lacks |
| OS version check | `objc2-foundation` (`NSProcessInfo`) or `sysinfo` |
| Optional FLAC archive | `flacenc` or `claxon`-adjacent encoders; or write WAV via `hound` and convert |
| Tests | the pure state machines (watchdog, activity monitor) need only `std`; use `proptest` for tick/sleep-gap properties |
