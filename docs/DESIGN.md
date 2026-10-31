# Meetings Tracker — Design

Personal, local-only meeting recorder for macOS. Transcripts and screen-share snapshots, nothing else. No summaries, no cloud, no accounts. Rust core, Apple-native look, and an MCP server so Claude can read the meetings and help plan work.

Status: draft v1, 2026-10-31. Edit freely; this is the document the build follows.

## 1. Goals and non-goals

Goals
- Record any meeting (Zoom, Teams, Meet in a browser, FaceTime, or ad hoc) with system audio plus microphone.
- Live transcript with speaker names, using models already on this machine.
- Periodic snapshots of whatever screen is being shared, lined up with the transcript timeline.
- Everything saved as plain files on disk that a human or a tool can read without the app.
- MCP server so Claude Desktop and Claude Code can list meetings, read transcripts, and look at snapshots.
- UI that looks like it ships with macOS: System Settings sidebar and grouped forms, Notes-style list and detail.

Non-goals
- Summaries, action-item extraction, or any LLM call inside the app. Claude does that over MCP.
- Windows or Linux. macOS 14+ on Apple Silicon only.
- Calendar integration, sharing, sync, team features.

## 2. What already exists on this machine

Found in `~/Documents/GitHub/dev-agent-workspace/openwhispr` (Mihir's fork of OpenWhispr, Electron) and `~/.cache/openwhispr`:

| Asset | Where | Reuse |
| --- | --- | --- |
| Orukeet v0.1.0 speech model (Parakeet-style streaming transducer, int8 ONNX, ~670 MB) | `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/` | Primary transcription model, run through sherpa-onnx |
| sherpa-onnx 1.13.8 binaries + `libonnxruntime.dylib` (arm64 1.28.2) | `openwhispr/resources/bin/` | Reference only; the Rust app links sherpa-onnx itself via the `sherpa-rs` crate |
| Diarization models: pyannote segmentation 3.0, 3D-Speaker CAM++ embedding, Silero VAD | `openwhispr/resources/bin/diarization-models/` | Copy into the app's models folder for speaker separation |
| `whisper-server-darwin-arm64` (whisper.cpp 0.0.10) | `openwhispr/resources/bin/` | Optional second engine via `whisper-rs`; no ggml models are downloaded yet |
| `macos-audio-tap` (Swift, CoreAudio process tap, 24 kHz PCM chunks to stdout) | `openwhispr/resources/macos-audio-tap.swift` | Pattern to port to Rust; can run as a sidecar on day one |
| `macos-screen-keyframes` (Swift, ScreenCaptureKit, picks presenting display or display under cursor) | `openwhispr/resources/macos-screen-keyframes.swift` | Same: pattern to port, sidecar on day one |
| `meeting-aec-helper` (WebRTC echo cancellation) | `openwhispr/native/meeting-aec-helper/` | Not needed initially; mic and system audio are transcribed as separate streams |
| `meetingFinishedHook.js` writing `meeting.json` + `meeting.md` with frames aligned to transcript offsets | `openwhispr/src/helpers/` | The on-disk format below is a cleaned-up version of this |

Also present: Qwen3.5-9B GGUF in `~/.cache/openwhispr/models/`. Not used (no summaries).

## 3. Architecture

Cargo workspace. Rust everywhere except two thin macOS shims where Apple APIs are simplest from Swift, and those start as copies of the existing helpers and get ported to Rust (objc2 crates) once the product works.

```
meetings-tracker/
  Cargo.toml                 # workspace
  crates/
    mt-core/                 # domain types, meeting store, transcript model, config
    mt-capture/              # audio (mic + system), screen snapshots, speaker-name reader
    mt-transcribe/           # sherpa-rs online recognizer, VAD, diarization, engine trait
    mt-mcp/                  # `meetings-mcp` binary: MCP server over stdio (rmcp crate)
  apps/
    desktop/                 # Tauri 2 app: Rust commands + web UI styled after macOS
  native/
    audio-tap/               # Swift sidecar (from openwhispr) until ported
    screen-frames/           # Swift sidecar (from openwhispr) until ported
  docs/
```

### 3.1 UI shell: Tauri 2

Why Tauri and not pure egui/iced or a SwiftUI shell:
- Rust owns the whole backend; the UI is a thin HTML/CSS layer in a native WKWebView with macOS vibrancy, native titlebar, and traffic lights. This is the easiest way to get a faithful System Settings / Notes look (SF Pro via `-apple-system`, grouped inset forms, sidebar material, 13 pt body text, native scroll).
- Native permission prompts (microphone, screen recording, accessibility) come from the Rust/Swift side as normal.
- Sidecar binaries and a bundled `.app` are first-class in Tauri's bundler.

Design cues to copy, pixel for pixel where possible:
- System Settings: translucent sidebar with 16 px icons in coloured rounded squares, grouped inset list cells with 10 px radius, section captions in secondary label colour, toggles and segmented controls as macOS draws them.
- Notes: three-column layout (folders / list / detail), list rows with title + date + preview, yellow accent only for interactive elements, light and dark mode both.
- Live meeting view: a compact pill at the top like the FaceTime HUD showing duration and a waveform.

### 3.2 Capture (`mt-capture`)

Audio
- Microphone: `cpal` at 16 kHz mono (sherpa models expect 16 kHz).
- System audio: CoreAudio process tap (macOS 14.2+), the same API `macos-audio-tap.swift` uses. Day one: run that Swift binary as a sidecar and read PCM from its stdout. Later: port with `objc2-core-audio`.
- Both streams are kept separate. Mic segments are labelled "Me". System-audio segments go through diarization and the speaker-name reader.
- Audio is not kept by default. Optional setting to save a 16 kHz FLAC per stream.

Screen snapshots
- ScreenCaptureKit via the existing `macos-screen-keyframes` approach: pick the display that is presenting (a window owned by Zoom/Teams/Meet in a shared-screen state), else the display under the cursor, else the main display.
- Capture a frame every N seconds (default 5). Keep it only if the perceptual hash differs from the last kept frame by more than a threshold, so slides produce one image each and a static screen produces almost nothing.
- Save JPEG at display resolution capped at 1920 px wide, plus a `frames.json` index with offset_ms, path, hash, and the app/window title at capture time.

Speaker names (Accessibility)
- Poll the meeting app's accessibility tree once a second for the "active speaker" element. Zoom exposes it as a static text in the main meeting window; Teams and Meet (in Chrome/Safari) expose participant tiles with a "speaking" state in the web content tree. Each app gets a small adapter with the AX path and a fallback.
- Produces a stream of `(timestamp, name)` events. Transcript segments from system audio get the name that was active for most of the segment. If no name is available, the diarization cluster label (Speaker 1, 2, ...) is used, and names can be assigned to clusters in the UI afterwards.
- Requires Accessibility permission. The app explains why and deep-links to the Privacy pane.

### 3.3 Transcription (`mt-transcribe`)

- `sherpa-rs` (Rust bindings for sherpa-onnx, builds the C++ lib with cmake) with the Orukeet int8 transducer as an online (streaming) recognizer. One recognizer stream per audio source. Endpointing from sherpa gives natural segment boundaries.
- Silero VAD in front of the system-audio stream so silence is not sent to the recognizer.
- Diarization is offline: at meeting end (and optionally every few minutes on the trailing window) run sherpa-onnx speaker diarization with pyannote segmentation + CAM++ over the system-audio buffer, then re-label segments. AX names override cluster labels where both exist.
- `Engine` trait so whisper.cpp (`whisper-rs`, Metal) can be added as a second engine without touching the rest.
- Model folder: `~/Library/Application Support/MeetingsTracker/models/`. First run offers to copy or symlink the Orukeet and diarization models from the OpenWhispr paths above instead of downloading.

### 3.4 Storage (`mt-core`)

One folder per meeting. Plain files first, SQLite for search.

```
~/Library/Application Support/MeetingsTracker/
  meetings.sqlite                       # index + full-text search (rusqlite, FTS5)
  models/
  meetings/2026-10-31T14-02-11Z-<shortid>/
    meeting.json                        # id, title, started_at, ended_at, app, participants
    transcript.jsonl                    # one segment per line (see below)
    transcript.md                       # readable export, speaker: text with [mm:ss] and frame links
    frames/frames.json                  # index: offset_ms, file, phash, window_title
    frames/000123.jpg
    audio/mic.flac, audio/system.flac   # only if enabled
```

Segment schema (`transcript.jsonl`):
```json
{"offset_ms": 61230, "duration_ms": 3480, "source": "system", "speaker": "Priya", "speaker_source": "ax", "text": "...", "words": [...]}
```

### 3.5 MCP server (`mt-mcp`)

A separate binary `meetings-mcp` using the official Rust SDK (`rmcp`), stdio transport, so it works with Claude Desktop, Claude Code, and anything else that speaks MCP. It reads the same folder; the desktop app does not need to be running.

Tools
- `list_meetings(from?, to?, query?)` → id, title, start, duration, participants, frame count
- `get_meeting(id)` → meeting.json + full transcript (optionally a time range)
- `search_transcripts(query, limit)` → FTS hits with meeting id, offset, speaker, snippet
- `get_frames(id, from_ms?, to_ms?)` → frame list with window titles
- `get_frame(id, frame)` → image content (JPEG) so Claude can look at a slide

Resources
- `meeting://<id>/transcript.md` and `meeting://<id>/frames/<n>.jpg` for clients that prefer resources.

The app's Settings has a "Connect to Claude" section that shows the exact JSON snippet for Claude Desktop and the `claude mcp add` command for Claude Code, with a copy button.

## 4. Permissions

| Permission | Why | Prompted when |
| --- | --- | --- |
| Microphone | mic stream | first recording |
| Screen Recording | system audio tap and screen snapshots both need it | first recording |
| Accessibility | reading active-speaker names from the meeting app | first time speaker names are enabled (on by default) |

## 5. Milestones

1. Design agreed (this doc). Repo scaffolded with the workspace, CI-free, `cargo build` green.
2. Capture core: mic + system audio to live transcript in a terminal, Orukeet via sherpa-rs, segments written to `transcript.jsonl`. Screen snapshots with dedupe into `frames/`.
3. Desktop app: meeting list, live view, transcript + snapshot timeline, settings, permissions flow. Apple-style UI.
4. Speaker names: AX adapters for Zoom, Teams, Meet; diarization pass at meeting end; rename speakers in UI.
5. MCP server + "Connect to Claude" settings pane. Test from Claude Desktop and Claude Code.
6. Port Swift sidecars to Rust (objc2), bundle as a signed `.app`, launch at login, menu bar item.

## 6. Open questions

- Model: start with Orukeet (already downloaded, streaming, fast) or whisper.cpp large-v3-turbo (better punctuation, needs a 1.6 GB download, not streaming)? Default: Orukeet, whisper as a later option.
- Auto-start recording when a Zoom/Teams/Meet window appears, or always manual? Default: show a "Meeting detected, record?" pill, with an option to auto-start.
- Keep raw audio? Default off.
