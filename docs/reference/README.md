# Reference notes: index and decisions

These notes were written from a read-only snapshot of Mihir's OpenWhispr fork (`/home/claude/reference/openwhispr`, 28 files; full repo on the Mac at `~/Documents/GitHub/dev-agent-workspace/openwhispr`, home `/Users/mihirshilpi`). They describe what exists, how it is invoked, and how each piece maps onto the Rust + Tauri 2 app in `../DESIGN.md`. This file is the index plus the concrete decisions that follow from the notes. `sidecars.json` next to it is the machine-readable sidecar contract.

## Index

| Note | Covers | Read it when |
| --- | --- | --- |
| [`transcription-orukeet.md`](transcription-orukeet.md) | Orukeet v0.1.0 int8 transducer through the sherpa-onnx 1.13.8 **online WebSocket server**: exact argv, port range 6006..6029, `Listening on:` readiness, WS wire protocol (f32 LE 16 kHz binary frames in, JSON results out, `Done`/`Done!`), segment accumulator, timeouts, sherpa download/dylib/signing details, `sherpa-rs` end state | Building `mt-transcribe` |
| [`audio-capture.md`](audio-capture.md) | `macos-audio-tap` (CoreAudio process tap, PCM16 on stdout, JSON lines on stderr), `macos-mic-listener` (who holds the mic), tap supervisor, stall/device watchdog (6 s / 180 s / 3 restarts), RMS activity monitor | Building `mt-capture` audio |
| [`screen-capture.md`](screen-capture.md) | `macos-screen-keyframes` (ScreenCaptureKit one-shot screenshots, 64x36 thumbnail dedupe, settle logic, NDJSON on stderr, stdin commands), `frames.json` index, `meeting.json`/`meeting.md` export format | Building `mt-capture` screen and `mt-core` export |
| [`meeting-detection.md`](meeting-detection.md) | Process detector (NSWorkspace bundle ids), mic-in-use prompt pipeline, detection gates/queue, auto-end state machine (ownership vs fallback; 5 s / 30 s / 10 s / 60 s), Teams facts and unverified hints | Building meeting detection and auto-stop |
| [`speaker-diarization.md`](speaker-diarization.md) | `sherpa-onnx-diarize` CLI (pyannote 3.0 + CAM++), stdout `start -- end speaker_NN`, cluster-to-segment merge, live Silero VAD + embedding identifier constants, name layering | Milestone 4 speaker work |
| [`packaging-and-binaries.md`](packaging-and-binaries.md) | Full `resources/bin/` inventory, sherpa archive URLs, arm64 ORT 1.28.2 swap, ad-hoc `codesign`, Info.plist keys, entitlements, Tauri `externalBin` naming, swiftc lines, dev-signing advice | Scaffolding the repo and the bundle |

Common conventions across all helpers: stdout is reserved for the payload (PCM or nothing), events are one JSON object per line on **stderr**, SIGTERM/SIGINT exit cleanly, and the Rust side line-buffers stderr and ignores non-JSON lines. Everything audio is 16 kHz mono; the tap must be started with `--sample-rate 16000` so no resampler is needed anywhere.

## Decisions for the Rust app

### 1. Transcription engine path: sidecar now, `sherpa-rs` later

**Decision: spawn the existing `sherpa-onnx-online-ws-darwin-arm64` binary as a sidecar and talk WebSocket to it from Rust. Do not link `sherpa-rs` in-process this week.**

Why this is the lowest-risk path to a working app on Mihir's Mac:

- The binary, its `libonnxruntime.dylib` (arm64 slice already swapped to 1.28.2, the one that is not 3x slower on int8) and the four Orukeet model files are already on disk, already ad-hoc signed, and already known to run on this exact machine. Zero build risk.
- `sherpa-rs` / `sherpa-rs-sys` compiles sherpa-onnx with cmake and fetches its own ONNX Runtime. Expect a long first build, a chance of pulling a universal2 or wrong-version ORT (the exact slowdown OpenWhispr's download script works around), and API drift between the crate and the 1.13.8 semantics the notes document. None of that is on the critical path to milestone 2.
- The protocol the Rust side has to speak is tiny: one `ws://127.0.0.1:<port>` connection per audio source, binary frames of f32 LE 16 kHz samples, text `Done` at the end, JSON results back, `is_final` = segment boundary, `Done!` = drained. `tokio-tungstenite` + `serde_json`, well under 300 lines including the supervisor.
- The in-process path gives back the same `text/tokens/timestamps/is_final` data, so the swap is confined to one `Engine` impl behind the trait DESIGN.md 3.3 already calls for. Nothing downstream (segment accumulator, `transcript.jsonl`, diarization merge) changes.

Concrete settings for the sidecar:

- argv exactly as in `transcription-orukeet.md` 3.1, with `--num-work-threads=2` and `--num-threads=3` (8-core) or `4` (10+ core) so two concurrent streams fit `work_threads * intra_op <= cores`. Keep `--loop-interval-ms=2 --end-tail-padding=0.6 --warm-up=0`.
- Port: first free in 6006..6029 by `TcpListener::bind(("127.0.0.1", p))`. Verify once with `lsof -i :<port>` whether the 1.13.8 server binds `0.0.0.0`; if it does, accept it for dev and note it as a reason to move to `sherpa-rs`.
- Readiness: read stderr lines until one contains `Listening on:`, 60 s timeout. Warm up with 1 s of zeros through a full stream + `Done`.
- Supervision: `tokio::process::Command` with `kill_on_drop(true)`, no detach, no PID file. Lazy respawn on next use if the child exited. SIGTERM, wait 5 s, SIGKILL on stop.
- Finishing: send `Done`, 10 s idle timer re-armed by every message, mark `truncated` on expiry so a dead server never silently drops the tail of a meeting.
- Gate audio with an RMS check (0.001 on f32) or Silero VAD before sending, so silence is not decoded.

Milestone 6 (or whenever milestone 2 is stable): add a second `Engine` impl on `sherpa-rs` `OnlineRecognizer`/`OnlineStream`, compare transcripts on the same recording, then drop the sidecar.

### 2. Audio tap and screen capture: run the Swift helpers as sidecars

Both helpers run unchanged (apart from renaming the `openwhispr` strings) as Tauri `externalBin` sidecars. The Rust code in `mt-capture` must implement exactly these contracts. All five sidecars are also in `sidecars.json`.

**`macos-audio-tap`** (system audio; macOS 14.2+; needs the "System Audio Recording Only" TCC grant, attributed to the parent app bundle, which must carry `NSAudioCaptureUsageDescription`)

- argv: `macos-audio-tap --sample-rate 16000 --chunk-ms 100`
- stdin: none (ignored). Runs until SIGINT/SIGTERM.
- stdout: raw PCM, signed 16-bit LE, mono, 16 000 Hz, no header. Writes are `chunkBytes = 16000 * 100 / 1000 * 2 = 3200` bytes each during normal operation; the final write on stop may be shorter. Treat it as a byte stream, never as fixed records. Digital-zero chunks keep arriving during silence; **no bytes for 6 s means the tap died**, not that the call went quiet.
- stderr: one JSON object per line. `{"type":"start","sampleRate":16000,"channels":1,"bitsPerChannel":16}` is the start ack and the permission-granted signal (expect it within 3 s). `{"type":"warning","code":"device_invalidated"|"listener_unavailable","reason":...,"message":...}`: on `device_invalidated` restart the helper immediately (max 3 restarts per session). `{"type":"error","code":"permission_denied"|"unsupported_os"|"start_failed"|"<coreaudio op name>"|"convert_failed","message":...,"operation":...,"status":<OSStatus>}`: fatal at start (process exits 1), `convert_failed` is non-fatal. `{"type":"stop"}` after teardown.
- Permission probe: spawn with stdout ignored, wait up to 60 s for `start` (granted) or `error.code == "permission_denied"` (denied), then SIGTERM. Persist `granted|denied|unknown`.
- Stop: SIGTERM, wait for exit, SIGKILL after 5 s.

**`macos-screen-keyframes`** (screen snapshots; macOS 14.0+; Screen Recording TCC, prompted implicitly on first `SCShareableContent`)

- argv: `macos-screen-keyframes --output-dir <meeting>/frames --start-epoch-ms <started_at_ms> --interval-ms 1000 --settle-ms 1500 --heartbeat-ms 60000 --threshold 0.10 --max-long-edge 1920 --bundle-id com.microsoft.teams2,com.microsoft.teams,us.zoom.xos,com.apple.FaceTime --exclude-bundle-id <meetings-tracker bundle id>`
- stdin: text lines `presenting on` | `presenting off` | `presenting auto` | `snapshot`. **Closing stdin is the shutdown path** (helper exits 0 on EOF); SIGTERM also works.
- stdout: never written.
- stderr: NDJSON. `{"type":"ready","outputDir":...}`; `{"type":"presenting_mode","mode":"auto"|"on"|"off"}` (ack); `{"type":"frame","path":<abs jpg>,"offsetMs":int,"source":"teams_window"|"display","reason":"first"|"source_switch"|"manual"|"change"|"heartbeat","changeScore":double,"width":int,"height":int}`; `{"type":"error","code":"permission_denied"|"capture_failed"|"write_failed"|"start_failed"|"unsupported_os","message":...}` (de-duplicated: re-emitted only when the code changes).
- Host duties: append each `frame` to `frames/frames.json` (basename only, sorted by `offset_ms`, dedupe same offset), rewrite atomically; `frame_at(t)` = latest frame with `offset_ms <= t`, else the first frame. Drive `presenting on|off` from the detector when screen sharing is observed, because `auto` is a Teams-only, unverified toolbar heuristic. Surface `permission_denied` as the Screen Recording onboarding step.
- Keep 1 s tick + 1.5 s settle (one slide = one frame, saved on the third tick) rather than a bare 5 s cadence.

**`macos-mic-listener`** (who has the mic; no TCC needed; used for "meeting detected" and auto-end)

- argv: `macos-mic-listener` (no args; `--print-default-input` mode is redundant with `cpal`).
- stdout: plain text lines. `CAPABILITY PID` then one `MIC_START <pid>` per process already capturing; later `MIC_START <pid>` / `MIC_STOP <pid>` (stops before starts, pids ascending). Fallback `CAPABILITY AGGREGATE` followed by `MIC_ACTIVE` / `MIC_INACTIVE`. A capability line can arrive at any time (mode flips both ways); `com.apple.CoreSpeech` is already excluded; exclude our own pid in Rust.
- stderr: free-text diagnostics, ignore.
- Stop: SIGTERM.

**`sherpa-onnx-online-ws`**: see Decision 1 (stdout is log only, stderr `Listening on:` is readiness, payload goes over WebSocket).

**`sherpa-onnx-diarize`** (milestone 4, one run per meeting end)

- argv: `sherpa-onnx-diarize --segmentation.pyannote-model=<models>/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx --embedding.model=<models>/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx --clustering.num-clusters=-1 --clustering.cluster-threshold=0.55 --min-duration-on=0.2 --min-duration-off=0.5 <16kHz mono PCM16 wav>`
- stdout: lines matching `^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$` (seconds, `speaker_00`...). Non-zero exit = empty result, not an error. Timeout `max(60 min, f(duration))`.

Common Rust pattern: `tokio::process::Command::new(path).args(..).stdin(..).stdout(..).stderr(piped).kill_on_drop(true)`; `BufReader::lines()` on stderr; `serde_json::from_str::<Event>` with `#[serde(tag = "type")]` and `#[serde(other)]` for forward compatibility; `nix::sys::signal::kill(pid, SIGTERM)` for graceful stop. Sidecar files must be named `<name>-aarch64-apple-darwin` under `apps/desktop/binaries/` and declared in `tauri.conf.json` `bundle.externalBin`.

### 3. Files to copy from the OpenWhispr fork

Source root on the Mac: `~/Documents/GitHub/dev-agent-workspace/openwhispr` (= `/Users/mihirshilpi/Documents/GitHub/dev-agent-workspace/openwhispr`). Everything else in `resources/bin/` (llama, qdrant, yt-dlp, whisper-server, whisper-vad, aec helper, MediaRemote, globe/paste/calendar/text/media helpers, linux/windows builds) is **not** copied.

Swift sources (copy, rename the `openwhispr` strings, recompile with the lines in `packaging-and-binaries.md` 6.3):

| Source | Destination in new repo | Notes |
| --- | --- | --- |
| `resources/macos-audio-tap.swift` | `native/audio-tap/macos-audio-tap.swift` | rename `openwhispr-audio-tap`, `OpenWhispr Audio Tap`, `com.openwhispr.audio-tap.` (all `isPrivate`, no behaviour change) |
| `resources/macos-screen-keyframes.swift` | `native/screen-frames/macos-screen-keyframes.swift` | rename the two `com.openwhispr.screen-keyframes*` queue labels |
| `resources/macos-mic-listener.swift` | `native/mic-listener/macos-mic-listener.swift` | needed for Decision 4; keep the `-D MIC_LISTENER_STATE_TEST` fixture mode as the spec for Rust unit tests |
| `resources/macos-window-bounds.swift` | not copied | onboarding overlay nicety only |

Prebuilt binaries (copy from `resources/bin/`, then `codesign --force --sign - <file>` on each in dev):

| Source (`resources/bin/`) | Destination | Notes |
| --- | --- | --- |
| `sherpa-onnx-online-ws-darwin-arm64` | `apps/desktop/binaries/sherpa-onnx-online-ws-aarch64-apple-darwin` | Decision 1 |
| `sherpa-onnx-diarize-darwin-arm64` | `apps/desktop/binaries/sherpa-onnx-diarize-aarch64-apple-darwin` | milestone 4 |
| `libonnxruntime.1.28.2.dylib` and `libonnxruntime.dylib` | `apps/desktop/binaries/` (same directory as the two sherpa executables) | run `ls -l resources/bin/libonnxruntime*` first; one is a symlink. Copy with `cp -L` or recreate the symlink; a bare `cp` of the symlink gives a dangling link. Confirm the rpath with `otool -l <bin> \| grep -A2 LC_RPATH`. In the bundle the dylib must land in `Contents/MacOS/` next to the sidecars (declare as a resource targeting `../MacOS/`), or in `Contents/Frameworks/` if the rpath allows |
| `.sherpa-onnx-darwin-arm64.json` | `apps/desktop/binaries/.sherpa-onnx.json` | provenance marker (`version 1.13.8`, `onnxRuntime arm64-1.28.2`); optional |
| `macos-audio-tap`, `macos-screen-keyframes`, `macos-mic-listener` (already compiled) | `apps/desktop/binaries/<name>-aarch64-apple-darwin` | optional shortcut for the first `cargo tauri dev` before `swiftc` is wired into the build; replace with the recompiled renamed ones |
| `sherpa-onnx-ws-darwin-arm64` (offline server) | not copied | only useful for batch re-transcription; the online server handles whole clips too |
| `whisper-server-darwin-arm64`, `whisper-vad/` | not copied | no ggml model is downloaded; whisper is a later `whisper-rs` engine |

Models (symlink on first run, copy on request; target `~/Library/Application Support/MeetingsTracker/models/`):

| Source | Destination (under `models/`) |
| --- | --- |
| `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/encoder.int8.onnx` (~670 MB) | `orukeet-v0.1.0/encoder.int8.onnx` |
| `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/decoder.int8.onnx` | `orukeet-v0.1.0/decoder.int8.onnx` |
| `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/joiner.int8.onnx` | `orukeet-v0.1.0/joiner.int8.onnx` |
| `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/tokens.txt` | `orukeet-v0.1.0/tokens.txt` |
| `openwhispr/resources/bin/diarization-models/sherpa-onnx-pyannote-segmentation-3-0/model.onnx` (fallback `~/.cache/openwhispr/diarization-models/`) | `diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx` |
| `openwhispr/resources/bin/diarization-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` | `diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` |
| `openwhispr/resources/bin/diarization-models/silero_vad.onnx` | `diarization/silero_vad.onnx` |

Model presence check = all four Orukeet files exist (no checksum); `download-manifest.json` in the Orukeet dir is optional provenance. Download URLs for the diarization files are in `speaker-diarization.md` 1.2; the Orukeet download URL is not in the snapshot, so copying is the only path for now. Qwen3.5-9B GGUF in `~/.cache/openwhispr/models/` is not used.

### 4. Teams meeting detection: signals to implement first, in this order

OpenWhispr never infers call state from Teams itself; it infers it from the microphone. Copy that.

1. **Teams is open** (context only, never prompts): `NSWorkspace` observer for `NSWorkspaceDidLaunchApplicationNotification` / `...DidTerminate...` plus an initial `runningApplications` scan, keyed by bundle id `com.microsoft.teams2` (new) and `com.microsoft.teams` (classic). Refcount the two ids separately (OpenWhispr's shared `teams` key drops the app when either quits). Add `us.zoom.xos`, `com.apple.FaceTime`, `com.cisco.webexmeetingsapp` with the same code.
2. **Teams is in a call** (the prompt trigger): `macos-mic-listener` in PID mode emits `MIC_START <pid>`; map pid to bundle id with `NSRunningApplication(processIdentifier:)`; if it is a Teams (or other meeting-app) pid and the hold lasts a dwell of ~10 s, raise the "Meeting detected, record?" pill. Keep `has_prompted` per ownership episode; **Dismiss** starts a cooldown (~10 min or until the pid releases the mic), a pill that times out does not. Suppress while a recording is live or meeting mode is active; queue and flush 2.5 s after our own recording ends.
3. **What to capture**: pass the Teams bundle ids to `macos-screen-keyframes --bundle-id`; it already picks the largest on-screen, layer-0 Teams window with frame >= 320x240 as the meeting window and switches to the presenting display when a Teams window with `layer > 0 && height <= 120 && width >= 200` (the share toolbar) appears. Treat `auto` as unverified; expose `presenting on/off` in the live view until it is confirmed on a real call.
4. **Call ended** (auto-stop): port `meetingAutoEndController` verbatim. Ownership mode: Teams' pid released the mic (`MIC_STOP`) and the system channel has been quiet for 5 s, provided the hold lasted >= 30 s. Fallback: every tracked meeting app quit and 10 s of silence, or 60 s of silence on both channels. Ignore the mic channel in ownership mode. Reset all windows on a tick gap > 5 s (sleep). The Rust side stops capture directly and emits one `{meeting_id, reason}` event (`mic-released | silence | process-exit`).
5. **Later, after verifying on the Mac**: window-title hints (`kCGWindowName` needs Screen Recording, which we have): new Teams main window title ends in ` | Microsoft Teams`; a call pops out as a window titled with the meeting subject or callee name. Localised and release-dependent, so only as a title for the meeting, never as the start/stop signal. Then the AX active-speaker adapter (DESIGN.md 3.2), which has no precedent in OpenWhispr.

Audio activity thresholds for steps 2 and 4 are not in the snapshot; start at RMS 300-500 (mic) and 150-300 (system) on the int16 scale with 2 s / 1 s tails and tune.

### 5. Gaps the notes flagged

Verify on the Mac before relying on them:

- `ls -l ~/Documents/GitHub/dev-agent-workspace/openwhispr/resources/bin/libonnxruntime*`: which file is real and which is the symlink (affects the copy in Decision 3).
- `otool -L` / `otool -l | grep -A2 LC_RPATH` on the two sherpa binaries: confirm they find `libonnxruntime.dylib` beside themselves, and decide `Contents/MacOS` vs `Contents/Frameworks` for the Tauri bundle.
- Whether the 1.13.8 online WS server binds `0.0.0.0` or loopback.
- The exact result JSON of the 1.13.8 online server (`text/tokens/timestamps/segment/start_time/is_final` is reconstructed from upstream; `parakeetWsResult.js` was not in the snapshot). Log the first raw messages and pin the serde struct to them.
- Teams presenting-toolbar heuristic (`layer > 0, height <= 120, width >= 200`) and whether the largest Teams window is really the call window in new Teams.
- `package.json` `compile:*` scripts (exact `swiftc` flags), `resources/mac/entitlements.mac.plist`, `src/utils/serverUtils.js` (`resolveBinaryPath`, `findAvailablePort`, `gracefulStopProcess`), `parakeetCapability.js` (`PARAKEET_MINIMUM_MACOS_VERSION`), whisper-server version.

Not in the snapshot, so chosen fresh in Rust:

- Numeric thresholds: `MEETING_MIC_ACTIVITY_RMS`, `MEETING_SYSTEM_ACTIVITY_RMS`, `MEETING_MIC_SILENCE_RMS/PEAK`; sustained-audio dwell; dismissal cooldown; card auto-dismiss time; `MAX_EMBEDDING_SECONDS` (start 8 s) and `MAX_SPEAKER_COUNT` (start 8); the diarization timeout growth function `computeTranscriptionTimeoutMs`.
- The whole `audioActivityDetector` (mic-listener consumer) and the text-overlap helpers for echo duplicates (`transcriptText.js`); the renderer-side mic capture (replaced by `cpal`).
- The Orukeet model download URL (`modelRegistryData.json`): copying from the cache is the only path.

Design gaps the Swift helpers do not answer:

- Zoom / Meet / FaceTime presenting detection (no toolbar heuristic; Meet in a browser has no app bundle id at all). Day one: `presenting on/off` driven by the detector or a toggle in the live view.
- `window_title` and `app` in `frames.json` (needs `SCWindow.title`, available once the helper is ported or extended).
- Change frames are stamped at settle time, not when the change began (~2 s late); acceptable, fix in the Rust port by stamping `candidateSince`.
- "Main display" is `displays.first`, not `CGMainDisplayID()`.
- AX active-speaker names (DESIGN.md 3.2) have no precedent in OpenWhispr; everything there is new work.

Packaging and permissions:

- TCC grants are tied to bundle id + signature; ad-hoc re-signing after every build re-prompts for Microphone / Screen Recording / Accessibility. Use a stable self-signed certificate during development.
- No App Sandbox (taps, SCK display capture and AX reads need an unsandboxed app). Entitlements: `device.audio-input`, `cs.disable-library-validation`; drop `allow-unsigned-executable-memory` unless a sidecar needs it.
- Info.plist must carry `NSMicrophoneUsageDescription`, `NSAudioCaptureUsageDescription` (the tap fails with `permission_denied` without it), `NSAccessibilityUsageDescription`, `LSMinimumSystemVersion 14.2`.
- `sherpa-rs-sys` ORT provenance (arm64 1.28.2 or newer, never a universal2 slice) when Decision 1's end state is reached.

## Addendum: gaps verified on the Mac (2026-10-31)

- `resources/bin/libonnxruntime.dylib` is a single real file (61,314,016 bytes), not a symlink. Copy it as-is next to the sherpa executables.
- `resources/mac/entitlements.mac.plist`: `cs.allow-unsigned-executable-memory`, `cs.allow-jit`, `cs.disable-library-validation`, `device.audio-input`, `personal-information.calendars`. For the Rust app keep only `device.audio-input` and `cs.disable-library-validation`.
- swiftc invocation (from `scripts/build-macos-*.js`): `xcrun swiftc <src> -O -target arm64-apple-macosx14.0 -module-cache-path <dir> -o <out> -framework ... ` (falls back to plain `swiftc`).
- Thresholds (RMS of s16le PCM normalised to [0,1]): `MEETING_MIC_ACTIVITY_RMS = 0.006`, `MEETING_SYSTEM_ACTIVITY_RMS = 0.004`, `MEETING_MIC_SILENCE_RMS = 0.0015`, `MEETING_MIC_SILENCE_PEAK = 0.05`, `MEETING_MIC_BLEED_RMS_CEILING = 0.018`, `MEETING_MIC_BLEED_PEAK_CEILING = 0.07` (src/utils/audioUtils.js, src/helpers/meetingMicGate.js, now in the reference snapshot).
- Online WS result handling (`src/helpers/parakeetWsResult.js`, now in the snapshot): parse each message as JSON `{text, segment, is_final, ...}`; latest-wins per finalized `segment`; non-final text is the trailing partial; non-JSON text is treated as plain text.
- Also added to the snapshot: `audioActivityDetector.js` (mic-listener consumer), `parakeetCapability.js`, `transcriptText.js`, `src/utils/serverUtils.js`.
