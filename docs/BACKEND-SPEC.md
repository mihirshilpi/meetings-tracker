# Meetings Tracker — Backend Implementation Spec

Status: authoritative v1, 2026-10-31. Companion to `DESIGN.md` (product), `UI-SPEC.md` (frontend, section 10 is the IPC contract this spec implements verbatim), `reference/*.md` (protocols lifted from OpenWhispr) and `research/*.md` (API-level notes). Where this document and any other document disagree, this document wins for everything behind the IPC boundary; `UI-SPEC.md` section 10 wins for the shape of what crosses it.

Revisions: anything found on a Mac that contradicts this document is recorded here with a date before the code changes (section 8.8). The integration pass of 2026-11-01 resolved every `SPEC-GAP` raised by the seven packages: each is either fixed in code (R1) or ratified below (R2–R6), and the code comments now cite the revision instead of `SPEC-GAP`.

- **R1 (2026-11-01, integration): contract additions.**
  - `ipc.rs`: `HudVariant::Grace` (`"grace"`, the stop-grace panel of frontend-gaps); `HudShowEvent` gains `grace_ends_at: Option<DateTime<Utc>>` and `title: Option<String>` (both skipped when `None`; `title` carries "Saved what fit" after a disk-full stop); `RenameSpeakerArgs` gains `segment_ids: Option<Vec<SegmentId>>`. The app's local `HudVariantArg` and hand-built grace JSON are gone.
  - Workspace `tauri` dependency gains `protocol-asset`; `tauri.conf.json` enables `app.security.assetProtocol` with the scope of 6.3, and the app adds a user-chosen storage root to the scope at launch and on change.
  - The app crate depends on `block2 = "0.6"` (macOS only); `macos/{tcc,alert}.rs` use `block2::RcBlock` instead of hand-laid-out global blocks.
  - `CaptureSession` gains `presenting_command(mode)` (a `Send + 'static` future, so the non-`Sync` session can switch the presenting mode through `CaptureHandle`) and `pause_snapshots()` / `snapshots_running()`; the controller pauses snapshots at `DISK_LOW` and resumes them at `DISK_RESUME` (3.6).
  - `platform_stub::power::{prevent_idle_sleep, SleepAssertion}` and `platform_stub::process::bundle_id_for_pid` mirror the macOS additions; the controller holds an idle-sleep assertion for the life of each (non-test) recording.
- **R2 (2026-11-01): `mt-capture` decisions ratified.** Supervisor commands carry a oneshot ack (internal type). The tap restart budget is the 10 min sliding window of 4.1/4.5, and the tap ready timeout is 15 s (4.1), not 3 s. Detector (4.2): `Cooldown` re-joins only on a rising edge of `teams_has_mic`; a cooldown that expires while Teams still holds the mic goes to `Ignored`; `Ignored → Candidate` requires the mic; `Ignored`, `Detected` and `InCall` emit `CallEnded` when the episode ends (including Teams quitting); the roster and a declined resume reach the detector through `observe_roster()` and `decline_rejoin()`. Auto-end (4.4) follows the JS original on rows 1, 2, 5 and 10 (Ownership only when an external process holds the mic; fall back to Fallback with a fresh quiet window; the fast window starts at `max(quiet_since, fast_arm_at)`). The observer client normalises `permission_denied{permission:"accessibility"}` to `ax_not_trusted` and broadcasts a synthetic `observer_unavailable` when it gives up. `CaptureSession` does not write WAVs: the controller writes them from `CaptureEvent::Pcm`, so `CaptureStats.*_wav_bytes` count PCM bytes delivered and `keep_mic_wav` is advisory. `resume_stream(Mic)` starts `default_mic()`.
- **R3 (2026-11-01): `mt-transcribe` decisions ratified.** Clusters beyond the 8-speaker cap fold into the longest cluster (1.3.7), not a "Speaker 8" bucket. `select_server` switches to the offline server only after two consecutive online failures (4.6), tracked as `consecutive_failures` in `engines.json`. Offline-server threads are capped at `cores / 3` so 8-core machines are not oversubscribed.
- **R4 (2026-11-01): `mt-core` decisions ratified.** `transcript.md` uses the 5.4 format (`**[mm:ss] Name** — text`, ` _(partial — transcription cut off)_`); `render_transcript_md_in(.., folder)` writes the folder line on disk while `render_transcript_md` stays path-free for goldens. `copy_transcript_text(for_claude=true)` is a one-line context header plus the text without images (5.4). `export_markdown_bundle` writes images to `<stem> frames/` so two exports into one folder never clash. Under `MT_SUPPORT_DIR`, logs go to `<support_dir>/logs`. `ModelPaths::find_external` checks the OpenWhispr locations; `$MT_MODELS_FROM` belongs to `ModelManager`. `frames_sidecar` / `disk_full` problem copy uses the UI-SPEC phrases as written. `MeetingStore` grows the methods its call sites need (`create`, `rename_segments`, …).
- **R5 (2026-11-01): `mt-mcp` decisions ratified.** `--check` exits 0 with `{"ok":false,…}` for a missing root (Tauri treats non-zero as "did not respond"); exit 2 is reserved for command-line errors. `get_meeting` markdown rewrites image links to `meeting://<id>/frames/<n>.jpg` so the model can pass `n` to `get_frame`.
- **R6 (2026-11-01): app decisions ratified.** `export_markdown` shows a folder panel (the export is a markdown file plus a frames folder). `set_settings` / `set_ui_state` take `{ patch }`, as the frontend sends.

Audience: a team of Rust engineers building the seven work packages in section 8 in parallel, without talking to each other. Every public type, trait, function, file, constant, state and transition they need is here. If something is not here, the nearest reference note decides; if it is in no note, the engineer decides, writes a one-line `// SPEC-GAP:` comment and moves on (the integration lead then fixes it or ratifies it under Revisions).

Conventions used throughout:

- `UNVERIFIED` marks a fact taken from web research that has not been run against a real Mac. Code that depends on it must degrade (sections 2.2.8, 4.9) and the on-device checklist (section 7.6) verifies it.
- All times crossing a crate boundary are either `chrono::DateTime<Utc>` (serialised ISO 8601 with milliseconds and `Z`) or `offset_ms: u64` relative to the meeting's `started_at`. Nothing else.
- All audio inside the process is 16 kHz mono. PCM16 LE (`&[i16]`) on the capture side, `f32` in `[-1, 1]` on the transcription side. Nothing resamples except the microphone source (section 1.2.9) and the tap sidecar (already at 16 kHz by argv).
- Every sidecar is spawned by one generic supervisor (section 1.2.1). Nothing else calls `Command::new`.
- Every file in a meeting folder is written atomically (section 1.1.6) except `transcript.jsonl`, which is append-only with an fsync per line.
- Linux is a first-class build and test target. macOS-only code is `#[cfg(target_os = "macos")]` and confined to the modules listed in section 1.6; everything else compiles and passes tests on Linux CI with the fake sidecars of section 7.

Version pins (from `Cargo.lock` after the first build; the research notes checked these on crates.io on 2026-10-31):

| Crate | Version | Notes |
| --- | --- | --- |
| `tauri` | 2.12.x | features `tray-icon`, `macos-private-api` (no-op since 2.12.1 but harmless) |
| `tauri-build` | 2.7.x | |
| `tauri-nspanel` | git `ahkohd/tauri-nspanel` branch `v2.1`, pinned rev | HUD panel |
| `tauri-plugin-single-instance`, `-autostart` (2.7), `-global-shortcut`, `-deep-link`, `-opener`, `-dialog`, `-clipboard-manager`, `-notification` | 2.x | |
| `window-vibrancy` | 0.8.x | |
| `rmcp` | 3.8.x | features `server`, `transport-io`, `macros`, `schemars` |
| `schemars` | 1.x | must match rmcp's line |
| `tokio` | 1.x | `full` |
| `tokio-tungstenite` | 0.30 | plain `ws://127.0.0.1`, no TLS feature |
| `rusqlite` | 0.41 | `bundled` (SQLite with FTS5 compiled in) |
| `image` | 0.25 | `jpeg` only |
| `image_hasher` | 3.x | thumbnails/phash in `mt-core::frames` |
| `cpal` | 0.18.x | mic (macOS only at runtime; compiles on Linux with ALSA feature off, see 1.2.9) |
| `rubato` | 0.16.x | mic resampling |
| `hound` | 3.5 | WAV writer/reader |
| `nix` | 0.30 | features `signal`, `process` |
| `tracing`, `tracing-subscriber`, `tracing-appender` | 0.1 / 0.3 / 0.2 | |
| `objc2`, `objc2-foundation`, `objc2-app-kit`, `objc2-core-graphics`, `objc2-av-foundation`, `objc2-application-services`, `objc2-core-foundation` | 0.3.x (`objc2` 0.6) | macOS-only, Tauri crate only |
| `chrono`, `uuid` (v7), `serde`, `serde_json`, `thiserror`, `anyhow`, `tempfile`, `bytemuck`, `parking_lot`, `camino`, `directories`, `fs2`, `bytes`, `futures` | current | |

## 0. Decisions that this spec makes (and why)

The reference and research notes leave a few things open or in conflict. These are closed here so the packages can start.

### 0.1 Transcription engine: online WebSocket sidecar first, with an offline fallback behind the same trait

`reference/README.md` Decision 1 and `reference/transcription-orukeet.md` document OpenWhispr running Orukeet v0.1.0 through `sherpa-onnx-online-websocket-server` 1.13.8 (registry `runtime: "online"`, `--end-tail-padding=0.6` "must cover the model's 560 ms chunk"). `research/sherpa-onnx.md` section 0 says the opposite: the Oruk-AI exporter README calls the ONNX graph a full-context (offline) Parakeet TDT derivative that "does not convert this full-context model into a causal streaming encoder". Both cannot be true of the same files. **UNVERIFIED** either way until the Mac session runs the online server against `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/` (checklist item M-1).

Decision: `mt-transcribe` ships two `Engine` implementations that share one server supervisor and one accumulator:

- `SherpaOnlineWs` (section 1.3.3): the task's primary. One WebSocket per audio source, f32 LE frames in, JSON results out, `is_final` = segment boundary.
- `SherpaOfflineWs` (section 1.3.4): same binary family (`sherpa-onnx-ws`, the offline server), `--model-type=nemo_transducer`, one WebSocket connection per VAD utterance, used automatically when the online server fails readiness with the Orukeet files (the server exits before `Listening on:` with a model-load error) or when `settings.engine == "orukeet"` and the `engines.json` capability probe (section 6.4) recorded `online: false`.

Downstream (accumulator output, `transcript.jsonl`, diarization, UI events) is identical. Partial results exist only in the online path; the offline path emits a partial of the form `Partial { text: "" }` and then a full `Segment` per utterance, which is what UI-SPEC 2.11 already tolerates ("Starting transcription…" until the first segment).

### 0.2 Teams detection: mic ownership is the signal, the observer is the confirmation and the title

Per `reference/README.md` Decision 4 and `research/teams-detection-and-ax.md` section 5 (every shipping local recorder does this): a call is detected when a Teams process holds the microphone. Window titles and the AX tree only confirm, name the meeting and feed speaker names. `UI-SPEC.md` section 3 phrases detection as "AX call window and CoreAudio output for 3 s"; this spec implements that intent with the mic-ownership primary signal, and treats "call window present" (from the new observer helper) as the confirmation that shortens the dwell. Constants in section 4.2.

### 0.3 Grace is 60 s, resume window is 60 s

The task fixes the stop grace at 60 s with Keep Recording. `UI-SPEC.md` 2.3 and 3 show a 10 s countdown as illustration; the frontend derives the countdown from `recording://grace.ends_at`, so the value lives only in `mt_capture::constants::GRACE_MS = 60_000`. The 60 s "rejoin after finish" window of UI-SPEC row 12 is `RESUME_WINDOW_MS = 60_000` and is separate (section 4.3).

### 0.4 Everything macOS-specific is a sidecar or lives in `apps/desktop/src-tauri/src/macos/`

The three Swift helpers from OpenWhispr plus the new `macos-meeting-observer` (section 2) do every CoreAudio, ScreenCaptureKit, NSWorkspace, CGWindowList and AX call. The Tauri crate has one `macos/` module for the things that must be in-process (TCC checks, `NSWorkspace.recycle`, NSAlert, panel positioning, appearance). `mt-core`, `mt-capture`, `mt-transcribe` and `mt-mcp` have zero `cfg(target_os)` blocks except the mic source, which has a Linux fake.

### 0.5 Meeting identity and the clock

`meeting_id` = folder name = `<started_at as 2026-10-31T14-02-11Z>-<shortid>` where `shortid` is the last 6 characters of a Crockford base32 encoding of a UUIDv7 (lowercase). The folder name is the id in every API, event and database row. `started_at` is captured once from `SystemTime::now()` when the recording session enters `Starting`; the same instant is also taken as a `tokio::time::Instant` and every `offset_ms` in the meeting is `instant.elapsed()` at the moment the sample, frame or event was produced on this machine. Sidecars that stamp their own offsets (screen-keyframes) receive `--start-epoch-ms = started_at.timestamp_millis()` so they share the clock. There is no drift correction; a meeting is one wall clock.

### 0.6 Audio retention

`audio/system.wav` (16 kHz PCM16 mono) is always written during a meeting because diarization needs it; it is deleted at the end of processing unless `settings.keep_audio`. `audio/mic.wav` is written only when `keep_audio` is on. FLAC conversion (DESIGN.md) is deferred: v1 keeps WAV (the Storage pane copy says "16 kHz" and that stays true). `has_audio` in `MeetingDetail` is "an `audio/` file exists after processing".

### 0.7 Where the frontend's `Frame.index` comes from

`frames/frames.json` is sorted by `offset_ms` and deduplicated by offset; `index` is the zero-based position in that array at the time of the query. Frames are only ever appended at a greater offset during a meeting, so `index` is stable for the life of a meeting; the MCP `get_frame(id, frame)` uses the same index.

---

## 1. Crate map and public API

### 1.0 Dependency graph

```
                    ┌────────────────────┐
                    │  apps/desktop      │  Tauri 2 app crate (package `app`, lib `app_lib`)
                    │  src-tauri         │  commands, events, windows, tray, permissions, macos/
                    └───┬────────┬───┬───┘
                        │        │   │
          ┌─────────────▼─┐  ┌───▼───▼──────────┐
          │ mt-transcribe │  │   mt-capture     │
          │ Engine, Sherpa│  │ Supervisor, tap, │
          │ WS, Diarizer  │  │ mic listener,    │
          │ speaker merge │  │ frames, observer,│
          └───────┬───────┘  │ detector, auto-  │
                  │          │ end, activity    │
                  │          └───────┬──────────┘
                  │                  │
                  └────────┬─────────┘
                           ▼
                    ┌─────────────┐          ┌──────────────┐
                    │   mt-core   │◀─────────│    mt-mcp    │  bin `meetings-mcp`
                    │ ipc types,  │          │  rmcp stdio  │
                    │ store, index│          └──────────────┘
                    │ settings,   │
                    │ paths, prob-│          ┌──────────────┐
                    │ lem, journal│◀─────────│   mt-fakes   │  test-only bins (fake sidecars)
                    └─────────────┘          └──────────────┘
```

Rules: `mt-core` depends on nothing in the workspace. `mt-capture` and `mt-transcribe` depend only on `mt-core`. `mt-mcp` depends only on `mt-core`. The Tauri crate depends on all three libraries. `mt-fakes` (section 7.1) depends on `mt-core` for the shared protocol structs and is a `dev`/CI concern only; it is a workspace member so `cargo build --workspace` builds the fakes.

Each crate exports exactly one `Error` enum (`thiserror`) and one `Result<T>` alias; cross-crate errors are wrapped with `#[from]`. `anyhow` is used only in binaries (`meetings-mcp`, the fakes) and tests.

### 1.1 `mt-core`

Module layout (one file each unless noted; all `pub mod`):

```
crates/mt-core/src/
  lib.rs            re-exports, Error, Result
  ipc.rs            every type in UI-SPEC 10.1, 10.4, 10.5 payloads (THE shared types module; full source in Appendix B)
  ids.rs            MeetingId, SegmentId, CallId, SpeakerKey newtypes, shortid()
  time.rs           OffsetMs helpers, format_mm_ss, parse_offset
  paths.rs          AppPaths, SidecarPaths, ModelPaths, resolve functions
  settings.rs       Settings (serde), defaults, load/save, migrations
  ui_state.rs       UiState (serde), load/save
  problem.rs        ProblemCode, Problem builders (copy from UI-SPEC 2.12), ProblemSet
  store/mod.rs      MeetingStore facade
  store/layout.rs   folder names, file names, constants
  store/atomic.rs   atomic_write, append_fsync, Dir fsync
  store/meeting_json.rs   MeetingJson (serde), read/write, participants derivation
  store/transcript.rs     TranscriptLine, TranscriptWriter (jsonl append), TranscriptReader
  store/markdown.rs       render_transcript_md
  store/frames.rs         FrameIndex (frames.json), FrameEntry, frame_at, thumbnails
  store/journal.rs        RecordingJournal (.recording.json), ActivePointer (state/active.json), recovery scan
  store/speakers.rs       SpeakerTable (speakers in meeting.json), merge, rename, colour assignment
  index/mod.rs      Index (rusqlite connection wrapper), open/migrate
  index/schema.rs   SQL text for schema versions
  index/queries.rs  list_meetings, search, upsert_meeting, replace_segments, replace_frames, delete
  audio.rs          PCM helpers: rms_i16, peak_i16, i16_to_f32, f32_to_i16, WavWriter16k (hound wrapper, header patch)
  export.rs         export_markdown_bundle (transcript.md + frames copy to a chosen dir), copy_for_claude text
  logging.rs        init_logging(logs_dir, name) -> WorkerGuard (tracing-appender daily rotation)
```

#### 1.1.1 Error

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io: {path}: {source}")]
    Io { path: camino::Utf8PathBuf, #[source] source: std::io::Error },
    #[error("json: {path}: {source}")]
    Json { path: camino::Utf8PathBuf, #[source] source: serde_json::Error },
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("meeting not found: {0}")]
    MeetingNotFound(MeetingId),
    #[error("meeting folder unreadable: {id}: {reason}")]
    Unreadable { id: MeetingId, reason: String },
    #[error("invalid id: {0}")]
    InvalidId(String),
    #[error("settings: {0}")]
    Settings(String),
    #[error("disk full: {free_bytes} bytes free at {path}")]
    DiskFull { path: camino::Utf8PathBuf, free_bytes: u64 },
    #[error("journal: {0}")]
    Journal(String),
    #[error("speaker not found: {0}")]
    SpeakerNotFound(SpeakerKey),
}
pub type Result<T> = std::result::Result<T, Error>;
```

#### 1.1.2 `ids`

```rust
/// Folder name under meetings/. Format: "2026-10-31T14-02-11Z-k7m2qz". Validated on parse (no path separators, no "..").
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct MeetingId(String);
impl MeetingId {
    pub fn new(started_at: chrono::DateTime<chrono::Utc>) -> Self;        // uses shortid()
    pub fn parse(s: &str) -> Result<Self>;
    pub fn as_str(&self) -> &str;
    pub fn started_at_hint(&self) -> Option<chrono::DateTime<chrono::Utc>>; // parsed from the prefix, for sorting when meeting.json is unreadable
    pub const TEST: &'static str = "test";                                 // onboarding test recording, never persisted
}

/// "m-000017" (mic) or "s-000123" (system). Sequence is per source, zero-padded 6, monotonic within a meeting (continues across resume).
#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SegmentId(String);
impl SegmentId { pub fn new(source: Source, seq: u32) -> Self; pub fn source(&self) -> Source; pub fn seq(&self) -> u32; }

/// Detection episode id: "call-<uuidv7>". Lives from Candidate to the end of the Teams mic-ownership episode.
#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct CallId(String);
impl CallId { pub fn new() -> Self; }

/// Speaker key: "me" (mic source), or "s<N>" allocated sequentially per meeting (N starts at 1). The *source* of a
/// name lives in the Speaker record, not in the key. Keys are never reused within a meeting; merges rewrite segments
/// to the surviving key and delete the other record.
#[derive(Clone, PartialEq, Eq, Hash, Debug, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SpeakerKey(String);
impl SpeakerKey { pub const ME: &'static str = "me"; pub fn me() -> Self; pub fn numbered(n: u32) -> Self; pub fn is_me(&self) -> bool; }

pub fn shortid() -> String; // 6 lowercase Crockford base32 chars from the low 30 bits of a uuid v7
```

#### 1.1.3 `ipc` (summary; full source in Appendix B)

Every TypeScript interface in UI-SPEC 10.1 has a Rust struct with the same field names in `snake_case`, `#[serde(rename_all = "snake_case")]` on every enum, and `#[serde(skip_serializing_if = "Option::is_none")]` only where UI-SPEC marks the field optional with `?`. Nullable fields (`| null`) are `Option<T>` and are always serialised (as `null`). `Segment.final` is a Rust keyword, so the field is `is_final: bool` with `#[serde(rename = "final")]` and is always `true`.

Types: `SidebarScope`, `PermissionKind`, `ProcessingStage`, `App` (`teams | manual`), `Source` (`mic | system`), `SpeakerSource` (`ax | diarization | user | mic`), `MeetingSummary`, `Speaker`, `MeetingDetail`, `Segment`, `Partial`, `Frame`, `DetectedCall`, `Levels`, `ProblemCode`, `ProblemAction`, `Problem`, `Affects`, `Suggestion`, `SuggestionOrigin`, `SearchHit`, `SearchHitKind`, `SearchGroup`, `Appearance`, `Settings`, `OnCall`, `EngineKind`, `SnapshotInterval`, `UiState`, `RecordingStateKind`, `RecordingState`, `Streams`, `Permissions`, `ModelInfo`, `Models`, `ExternalModels`, `Storage`, `McpConfig`, `McpCheck`, plus one struct per event payload in 10.5 (`CallDetectedEvent`, `CallIgnoredEvent`, `CallEndedEvent`, `RecordingStartedEvent`, `RecordingGraceEvent`, `RecordingGraceCancelledEvent`, `RecordingResumedEvent`, `RecordingFinishedEvent`, `TranscriptPartialEvent`, `TranscriptSegmentEvent`, `FramesKeptEvent`, `SpeakerActiveEvent`, `MeetingProcessingEvent`, `MeetingSpeakersUpdatedEvent`, `Relabel`, `MeetingReadyEvent`, `MeetingDeletedEvent`, `ProblemRaisedEvent`, `ProblemClearedEvent`, `PermissionChangedEvent`, `ModelsProgressEvent`, `ModelsFoundExternalEvent`, `UiOpenMeetingEvent`, `HudShowEvent`, `HudVariant`, `TestDoneEvent`) and the `EVENT_*` name constants (`pub const EVENT_CALL_DETECTED: &str = "call://detected";` etc.). Command argument structs (`ListMeetingsArgs`, `GetTranscriptArgs`, `SearchArgs`, `StartRecordingArgs`, `RenameSpeakerArgs`, `HudActionArgs`, `SetTitleArgs`, `SaveFrameArgs`, `CopyTranscriptArgs`, `RequestPermissionArgs`, `OpenPrivacyPaneArgs`, `DownloadModelArgs`, `SetActiveEngineArgs`, `ShowMainWindowArgs`, `ReportIssueArgs`) also live here so the Tauri crate and the fakes agree.

`ipc.rs` is written up front by the spec (Appendix B) and is owned by nobody after that: changes go through a spec revision.

#### 1.1.4 `paths`

```rust
#[derive(Clone, Debug)]
pub struct AppPaths {
    /// ~/Library/Application Support/MeetingsTracker (macOS); $XDG_DATA_HOME/MeetingsTracker (Linux). Holds settings, ui-state, models, state/.
    pub support_dir: Utf8PathBuf,
    /// settings.storage_location; defaults to support_dir. Holds meetings/ and meetings.sqlite.
    pub storage_root: Utf8PathBuf,
    pub meetings_dir: Utf8PathBuf,          // storage_root/meetings
    pub db_path: Utf8PathBuf,               // storage_root/meetings.sqlite
    pub models_dir: Utf8PathBuf,            // support_dir/models
    pub settings_path: Utf8PathBuf,         // support_dir/settings.json
    pub ui_state_path: Utf8PathBuf,         // support_dir/ui-state.json
    pub state_dir: Utf8PathBuf,             // support_dir/state (active.json, permissions.json, engines.json)
    pub logs_dir: Utf8PathBuf,              // ~/Library/Logs/MeetingsTracker (macOS); $XDG_STATE_HOME/MeetingsTracker/logs (Linux)
    pub tmp_dir: Utf8PathBuf,               // support_dir/tmp (diarization wavs, download parts); purged at launch
}
impl AppPaths {
    /// Resolves from the environment. MT_SUPPORT_DIR overrides support_dir (tests). storage_location comes from Settings after load; call with_storage_root.
    pub fn discover() -> Result<Self>;
    pub fn with_storage_root(self, root: Utf8PathBuf) -> Self;
    pub fn ensure_dirs(&self) -> Result<()>;       // create_dir_all for every dir, 0o700
    pub fn meeting_dir(&self, id: &MeetingId) -> Utf8PathBuf;
    pub fn free_bytes(&self) -> Result<u64>;       // fs2::available_space(storage_root)
}

/// Sidecar binaries. Resolution order in section 6.1.
#[derive(Clone, Debug)]
pub struct SidecarPaths { pub dir: Utf8PathBuf, pub host_suffix: &'static str /* "-aarch64-apple-darwin" or "" */ }
impl SidecarPaths {
    pub fn discover(exe_dir: &Utf8Path) -> Self;   // MT_SIDECAR_DIR env > exe_dir (bundled) > repo dev path
    pub fn resolve(&self, name: &str) -> Result<Utf8PathBuf>;  // tries "<dir>/<name><suffix>", "<dir>/<name>"; checks executable bit; sets 0o755 if missing and writable
    pub fn dylib_dir(&self) -> Utf8PathBuf;         // == dir; libonnxruntime.dylib must be here
}

pub const SIDECAR_AUDIO_TAP: &str = "macos-audio-tap";
pub const SIDECAR_MIC_LISTENER: &str = "macos-mic-listener";
pub const SIDECAR_SCREEN_KEYFRAMES: &str = "macos-screen-keyframes";
pub const SIDECAR_MEETING_OBSERVER: &str = "macos-meeting-observer";
pub const SIDECAR_SHERPA_ONLINE_WS: &str = "sherpa-onnx-online-ws";
pub const SIDECAR_SHERPA_OFFLINE_WS: &str = "sherpa-onnx-ws";
pub const SIDECAR_SHERPA_DIARIZE: &str = "sherpa-onnx-diarize";
pub const BIN_MEETINGS_MCP: &str = "meetings-mcp";

#[derive(Clone, Debug)]
pub struct ModelPaths { pub root: Utf8PathBuf }
impl ModelPaths {
    pub fn orukeet_dir(&self) -> Utf8PathBuf;                 // root/orukeet-v0.1.0
    pub fn orukeet_files(&self) -> [Utf8PathBuf; 4];          // encoder.int8.onnx, decoder.int8.onnx, joiner.int8.onnx, tokens.txt
    pub fn orukeet_installed(&self) -> bool;                  // all four exist and are non-empty (follows symlinks)
    pub fn pyannote(&self) -> Utf8PathBuf;                    // root/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx
    pub fn campplus(&self) -> Utf8PathBuf;                    // root/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
    pub fn silero(&self) -> Utf8PathBuf;                      // root/diarization/silero_vad.onnx
    pub fn speaker_models_installed(&self) -> bool;           // pyannote && campplus
    /// OpenWhispr locations to offer on first run (section 6.4). Returns None if neither exists.
    pub fn find_external(home: &Utf8Path) -> Option<ExternalModelSet>;
}
pub struct ExternalModelSet { pub orukeet_dir: Option<Utf8PathBuf>, pub diarization_dir: Option<Utf8PathBuf>, pub total_bytes: u64 }
```

#### 1.1.5 `settings`

```rust
pub use crate::ipc::{Settings, OnCall, EngineKind, SnapshotInterval};
impl Settings {
    /// UI-SPEC 10.4 defaults. storage_location = AppPaths::discover()?.support_dir.
    pub fn defaults(paths: &AppPaths) -> Self;
    pub fn load_or_default(paths: &AppPaths) -> Result<Self>;      // unknown fields ignored, missing fields defaulted, bad JSON -> backup to settings.json.bad-<ts> and defaults
    pub fn save(&self, paths: &AppPaths) -> Result<()>;            // atomic_write
    pub fn merge_partial(&mut self, patch: serde_json::Value) -> Result<Vec<&'static str>>; // applies Partial<Settings>; returns changed field names
    pub fn validate(&self) -> Result<()>;                          // snapshot_interval_s in {2,5,10,30}, sensitivity 1..=5, shortcut parses
}
```

Default values (verbatim from UI-SPEC 10.4): `on_call: Ask`, `record_shortcut: "Control+Alt+Super+R"`, `show_menu_bar_timer: true`, `launch_at_login: true`, `snapshots_enabled: true`, `snapshot_interval_s: 5`, `snapshot_sensitivity: 3`, `read_speaker_names: true`, `diarize: true`, `engine: Orukeet`, `keep_audio: false`, `storage_location: <support_dir>`, `onboarding_complete: false`, `accessibility_nudge_dismissed: false`. File: `support_dir/settings.json`, pretty-printed, trailing newline, plus a `"schema_version": 1` field that the UI never sees (`#[serde(default)]`, skipped on the `get_settings` payload by the Tauri layer copying into the IPC struct, which is the same struct; so instead the field is on `SettingsFile { schema_version: u32, #[serde(flatten)] settings: Settings }`).

Sensitivity to keyframes helper threshold (section 1.2.6): `1 → 0.20, 2 → 0.14, 3 → 0.10, 4 → 0.07, 5 → 0.05` (fraction of changed thumbnail pixels). Snapshot interval maps to `--interval-ms = interval_s * 1000` with `--settle-ms = min(1500, interval_ms)`.

#### 1.1.6 `store::atomic`

```rust
/// Write bytes to `<path>.tmp-<6 random>` in the same directory, fsync file, rename over `path`, fsync directory.
pub fn atomic_write(path: &Utf8Path, bytes: &[u8]) -> Result<()>;
pub fn atomic_write_json<T: serde::Serialize>(path: &Utf8Path, value: &T) -> Result<()>;   // pretty, trailing newline
/// Append-only writer with fsync per record. Opens O_APPEND; `append_line` writes `line + "\n"` and fsyncs the file.
pub struct AppendLog { /* File */ }
impl AppendLog {
    pub fn open(path: &Utf8Path) -> Result<Self>;          // creates if missing
    pub fn append_line(&mut self, line: &str) -> Result<()>;
    pub fn len_bytes(&self) -> Result<u64>;
}
/// Reads a jsonl file tolerating a torn last line (returns records parsed so far plus `truncated_tail: bool`).
pub fn read_jsonl_tolerant<T: serde::de::DeserializeOwned>(path: &Utf8Path) -> Result<(Vec<T>, bool)>;
pub fn fsync_dir(dir: &Utf8Path) -> Result<()>;
```

Disk guard: every writer checks `AppPaths::free_bytes()` at most once per 5 s (cached) and returns `Error::DiskFull` below `DISK_FULL_BYTES = 200 * 1024 * 1024`; the recording controller (section 1.5.3) turns that into a clean stop. `DISK_LOW_BYTES = 2 * 1024 * 1024 * 1024` pauses snapshots only (Problem `disk_low`).

#### 1.1.7 `store::layout`

```
<storage_root>/
  meetings.sqlite                  index (section 1.1.13), rebuildable from folders
  meetings/<meeting_id>/
    meeting.json                   MeetingJson (section 5.1); written at start, on every title/participant/speaker change, at finish
    transcript.jsonl               one TranscriptLine per finalised segment, append-only during recording; rewritten atomically by diarization/rename
    transcript.md                  rendered at finish and after every relabel/rename
    frames/frames.json             FrameIndex (section 5.3); rewritten atomically on each kept frame
    frames/frame-000061230.jpg     helper output (name = offset_ms zero-padded 9)
    frames/thumbs/frame-000061230.jpg   192x120 letterboxed JPEG q0.75, generated by mt-core::store::frames on each kept frame
    audio/system.wav               16 kHz PCM16 mono; always during recording; deleted at finish unless keep_audio
    audio/mic.wav                  only when keep_audio
    .recording.json                RecordingJournal (section 5.7); present only while recording or until recovery completes
    .processing.json               ProcessingJournal: {stage, started_at, attempt}; present only while processing
<support_dir>/
  settings.json, ui-state.json
  models/orukeet-v0.1.0/..., models/diarization/...
  state/active.json                ActivePointer (section 5.7): which meeting is live, pid, started_at
  state/permissions.json           persisted tri-state for system-audio probe (section 1.5.5)
  state/engines.json               capability probe results (section 6.4)
  tmp/
```

Constants: `pub const MEETING_JSON: &str = "meeting.json";` and so on for every file name above; `pub const FRAME_FILE_PREFIX: &str = "frame-";`, `pub const THUMB_W: u32 = 192; pub const THUMB_H: u32 = 120;`.

#### 1.1.8 `store::meeting_json` and `store::speakers`

```rust
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct MeetingJson {
    pub schema_version: u32,                       // 1
    pub id: MeetingId,
    pub title: Option<String>,
    pub title_source: TitleSource,                 // none | ax_window | user
    pub app: App,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,                          // ended_at - started_at, or last segment end while recording
    pub call_id: Option<CallId>,
    pub speakers: Vec<SpeakerRecord>,              // section 5.1
    pub participants: Vec<String>,                 // derived: display names in speaking-time order, "Me" last; AX roster names seen are appended even if silent
    pub roster: Vec<String>,                       // raw AX roster names seen during the call (deduped), may be empty
    pub streams: StreamsSeen,                      // which streams ever delivered data: mic, system, snapshots, names
    pub frame_count: u32,
    pub recovered: bool,
    pub truncated: bool,                           // any source stream finished with truncated=true (section 1.3.5)
    pub engine: EngineKind,
    pub engine_mode: Option<String>,               // "online_ws" | "offline_ws"
    pub diarization: DiarizationInfo,              // status: none|done|failed|skipped, clusters: u32, ran_at
    pub resumed_count: u32,                        // UI-SPEC row 12
    pub notes: Vec<String>,                        // free-form provenance lines ("recovered at launch 2026-…", "diarization failed: …")
}
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SpeakerRecord { pub key: SpeakerKey, pub name: Option<String>, pub source: SpeakerSource, pub colour_index: u8, pub cluster: Option<String> /* "speaker_03" from the diarizer */, pub ax_name: Option<String> }

pub struct SpeakerTable { records: Vec<SpeakerRecord>, next_n: u32 }
impl SpeakerTable {
    pub fn new() -> Self;                                         // contains "me" (name "Me", source mic, colour 0)
    pub fn from_json(m: &MeetingJson) -> Self;
    pub fn allocate(&mut self, source: SpeakerSource, name: Option<String>) -> SpeakerKey;   // next colour = (count) % 8 skipping 0
    pub fn key_for_ax_name(&mut self, name: &str) -> SpeakerKey;  // normalised match (case/space-insensitive) else allocate(Ax, Some(name))
    pub fn key_for_cluster(&mut self, cluster: &str) -> SpeakerKey; // else allocate(Diarization, None)
    /// Rename: sets name+source=User. If another record has the same normalised name, merge into *that* record and return (surviving, removed).
    pub fn rename(&mut self, key: &SpeakerKey, name: &str) -> Result<(SpeakerKey, Option<SpeakerKey>)>;
    pub fn display_name(&self, key: &SpeakerKey) -> String;        // name, or "Speaker N" where N = ordinal among unnamed non-me records (stable), or "Me"
    pub fn to_ipc(&self, stats: &SpeakerStats) -> Vec<ipc::Speaker>; // fills segment_count, speech_ms
    pub fn participants(&self, stats: &SpeakerStats, roster: &[String]) -> Vec<String>;
}
pub struct SpeakerStats(pub HashMap<SpeakerKey, (u32 /*segments*/, u64 /*speech_ms*/)>);
impl SpeakerStats { pub fn from_lines(lines: &[TranscriptLine]) -> Self; }
```

Display rule for "Speaker N": N is assigned in order of first appearance among records with `name == None && key != me`, so relabels never renumber existing labels mid-meeting (UI-SPEC 2.2).

#### 1.1.9 `store::transcript`

```rust
/// One line of transcript.jsonl (section 5.2). Superset of ipc::Segment.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptLine {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
    pub speaker_key: SpeakerKey,
    pub speaker: Option<String>,          // display name at write time (denormalised for humans/jq); may be stale, UI uses speaker_key
    pub speaker_source: SpeakerSource,
    pub text: String,
    pub words: Vec<Word>,                 // from tokens+timestamps; may be empty
    pub engine: String,                   // "orukeet/online_ws"
    pub truncated: bool,                  // this segment was emitted by the idle-timeout path
}
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Word { pub t: String, pub start_ms: u64, pub end_ms: u64 }
impl TranscriptLine { pub fn to_ipc(&self) -> ipc::Segment; }

pub struct TranscriptWriter { log: AppendLog, count: u64 }
impl TranscriptWriter {
    pub fn open(meeting_dir: &Utf8Path) -> Result<Self>;              // appends to existing (resume/recovery)
    pub fn append(&mut self, line: &TranscriptLine) -> Result<()>;     // serde_json::to_string (single line) + fsync
    pub fn count(&self) -> u64;
}
pub fn read_transcript(meeting_dir: &Utf8Path) -> Result<(Vec<TranscriptLine>, bool /*torn tail*/)>;
/// Atomic rewrite used by diarization/rename. Sorted by (offset_ms, source).
pub fn rewrite_transcript(meeting_dir: &Utf8Path, lines: &[TranscriptLine]) -> Result<()>;
pub fn filter_range(lines: &[TranscriptLine], from_ms: Option<u64>, to_ms: Option<u64>) -> Vec<&TranscriptLine>;
```

#### 1.1.10 `store::markdown`

```rust
pub struct MarkdownOptions { pub inline_frames: bool /* true for transcript.md, false for copy_transcript(for_claude=false) */, pub frames_rel_dir: &'static str /* "frames" */, pub group_same_speaker_within_ms: u64 /* 15_000 */ }
pub fn render_transcript_md(meeting: &MeetingJson, speakers: &SpeakerTable, lines: &[TranscriptLine], frames: &FrameIndex, opts: &MarkdownOptions) -> String;
pub fn format_offset(ms: u64) -> String;   // "mm:ss", or "h:mm:ss" when >= 1 h; floor to seconds; zero-padded
```

Rendering rules (section 5.4 has an example): header `# <title or "Untitled meeting">`, a metadata block, `## Transcript`, then for each **group** (consecutive lines with the same `speaker_key` and `source` whose gaps are `< group_same_speaker_within_ms`), the active frame is `frames.frame_at(group.offset_ms)`; if it differs from the previous group's frame, emit `![<mm:ss>](frames/<file>)` on its own paragraph *before* the group; then `[mm:ss] **<display name>:** <joined text>`. Groups are separated by one blank line. Lines with `truncated` get ` ⟨cut⟩` appended once per group. Output ends with exactly one `\n`.

#### 1.1.11 `store::frames`

```rust
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct FrameIndex { pub version: u32 /* 2 */, pub meeting_id: MeetingId, pub start_epoch_ms: i64, pub hash_alg: String /* "thumb64x36-delta24" (helper) */, pub frames: Vec<FrameEntry> }
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrameEntry {
    pub offset_ms: u64, pub file: String /* basename */, pub thumb: String /* "thumbs/<basename>" */,
    pub source: FrameSource /* teams_window | display */, pub reason: FrameReason /* first|source_switch|manual|change|heartbeat */,
    pub change_score: Option<f64>, pub width: u32, pub height: u32,
    pub window_title: Option<String>,   // from the observer's last known call-window title at capture time (section 2.3)
    pub app: Option<String>,            // "Microsoft Teams" when source == teams_window
    pub phash: Option<String>,          // base64 image_hasher 8x8 DCT, computed by mt-core on insert (for search/dedupe experiments; not used for decisions in v1)
}
impl FrameIndex {
    pub fn new(meeting_id: MeetingId, start_epoch_ms: i64) -> Self;
    pub fn load(meeting_dir: &Utf8Path) -> Result<Self>;                 // missing file -> empty index
    pub fn save(&self, meeting_dir: &Utf8Path) -> Result<()>;            // atomic
    /// Insert or replace by offset_ms, keep sorted. Returns the index of the entry.
    pub fn upsert(&mut self, entry: FrameEntry) -> usize;
    pub fn frame_at(&self, offset_ms: u64) -> Option<(usize, &FrameEntry)>;  // latest with offset <= t, else first
    pub fn to_ipc(&self, meeting_dir: &Utf8Path) -> Vec<ipc::Frame>;    // absolute paths for path/thumb_path
}
/// Builds the 192x120 letterboxed thumbnail and the phash for a freshly written frame. Blocking; call via spawn_blocking.
pub fn process_new_frame(meeting_dir: &Utf8Path, jpg_abs: &Utf8Path) -> Result<(String /*thumb rel*/, String /*phash b64*/)>;
```

#### 1.1.12 `store::journal`

```rust
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct RecordingJournal {
    pub schema_version: u32,
    pub meeting_id: MeetingId, pub pid: u32, pub started_at: DateTime<Utc>, pub app: App, pub call_id: Option<CallId>,
    pub state: JournalState,                // recording | grace | finishing
    pub last_heartbeat: DateTime<Utc>,      // rewritten every JOURNAL_HEARTBEAT_MS = 5_000
    pub last_segment_offset_ms: u64,        // max(offset+duration) flushed so far
    pub system_wav_bytes: u64,              // data bytes written so far (for header repair)
    pub mic_wav_bytes: u64,
    pub streams: StreamsSeen,
}
pub struct ActivePointer { pub meeting_id: MeetingId, pub pid: u32, pub started_at: DateTime<Utc> }
impl RecordingJournal {
    pub fn write(&self, meeting_dir: &Utf8Path) -> Result<()>;       // atomic
    pub fn read(meeting_dir: &Utf8Path) -> Result<Option<Self>>;
    pub fn remove(meeting_dir: &Utf8Path) -> Result<()>;
}
impl ActivePointer { pub fn write(&self, paths: &AppPaths) -> Result<()>; pub fn read(paths: &AppPaths) -> Result<Option<Self>>; pub fn clear(paths: &AppPaths) -> Result<()>; }

pub enum RecoveryItem {
    /// .recording.json present and (pid dead or pid == ours after restart). Finish it.
    UnfinishedRecording { id: MeetingId, journal: RecordingJournal },
    /// .processing.json present. Re-run processing from that stage.
    UnfinishedProcessing { id: MeetingId, stage: ProcessingStage, attempt: u32 },
    /// Folder exists, index row missing or stale (mtime newer). Reindex.
    Unindexed { id: MeetingId },
    /// Folder exists but meeting.json unreadable. Mark unreadable in index.
    Unreadable { id: MeetingId, reason: String },
    /// Index row exists but folder is gone. Delete row.
    Orphan { id: MeetingId },
}
/// Scans meetings_dir and the index. Pure listing; the Tauri crate acts on it (section 3.4).
pub fn scan_for_recovery(paths: &AppPaths, index: &Index, pid_alive: &dyn Fn(u32) -> bool) -> Result<Vec<RecoveryItem>>;
/// Repairs a WAV whose header says 0 data bytes: patches RIFF/data sizes from file length. Idempotent.
pub fn repair_wav_header(path: &Utf8Path) -> Result<u64 /*data bytes*/>;
```

#### 1.1.13 `index`

```rust
pub struct Index { conn: rusqlite::Connection, read_only: bool }
impl Index {
    pub fn open_rw(path: &Utf8Path) -> Result<Self>;     // WAL, busy_timeout 5000, foreign_keys on, runs migrate()
    pub fn open_ro(path: &Utf8Path) -> Result<Self>;     // SQLITE_OPEN_READ_ONLY; mt-mcp uses this; fails if schema_version > known (returns Error::Sqlite with a clear message)
    pub fn migrate(&mut self) -> Result<u32>;            // returns schema version; section 5.6
    pub fn upsert_meeting(&mut self, m: &MeetingJson, folder: &Utf8Path, unreadable: bool) -> Result<()>;
    pub fn replace_segments(&mut self, id: &MeetingId, lines: &[TranscriptLine], speakers: &SpeakerTable) -> Result<()>;  // one transaction; triggers keep FTS in sync
    pub fn append_segment(&mut self, id: &MeetingId, line: &TranscriptLine, speaker_name: &str) -> Result<()>;           // live path
    pub fn replace_frames(&mut self, id: &MeetingId, frames: &FrameIndex) -> Result<()>;
    pub fn delete_meeting(&mut self, id: &MeetingId) -> Result<()>;
    pub fn list_meetings(&self, scope: SidebarScope, now: DateTime<Utc>, tz_offset_minutes: i32) -> Result<Vec<ipc::MeetingSummary>>;  // newest first; today/week computed in local time
    pub fn count_and_bytes(&self) -> Result<(u64, u64)>;  // bytes from meetings.folder_bytes column (updated at finish/reindex)
    pub fn get_summary(&self, id: &MeetingId) -> Result<ipc::MeetingSummary>;
    pub fn search(&self, query: &str, scope: SidebarScope, limit: u32, now: DateTime<Utc>, tz_offset_minutes: i32) -> Result<ipc::SearchResult>;  // section 1.1.14
    pub fn recent_speaker_names(&self, limit_meetings: u32 /*30*/) -> Result<Vec<(String, u32 /*meetings*/)>>;  // for Suggestion{origin: recent}
    pub fn mark_processing(&mut self, id: &MeetingId, stage: Option<ProcessingStage>) -> Result<()>;
    pub fn set_folder_bytes(&mut self, id: &MeetingId, bytes: u64) -> Result<()>;
    pub fn all_ids(&self) -> Result<Vec<(MeetingId, i64 /*indexed_mtime*/)>>;
}
```

#### 1.1.14 Search semantics

`query` is sanitised into an FTS5 MATCH expression: split on whitespace, each token quoted with `"` (inner quotes doubled) and suffixed with `*` for prefix matching, joined with implicit AND. Three FTS tables are queried (section 5.6): `segments_fts` (text, speaker_name), `meetings_fts` (title, participants), `frames_fts` (window_title). Hits are grouped per meeting, ordered by meeting `started_at` desc, within a group by `bm25` then `offset_ms`. Up to `limit` hits total (default 50), `total` per group is the full count. `snippet_html` uses `snippet(segments_fts, 0, '<b>', '</b>', '…', 12)` and is HTML-escaped except the `<b>` markers. `kind`: `segment` for segment hits (`speaker` = display name), `title` for meeting hits (`offset_ms = 0`, `speaker = ""`), `frame` for frame hits (`offset_ms` = frame offset, `speaker = ""`, `snippet_html` = highlighted window title).

#### 1.1.15 `problem`

```rust
pub use crate::ipc::{Problem, ProblemCode, ProblemAction, Affects};
impl Problem {
    /// UI-SPEC 2.12 copy, verbatim, keyed by code. `action.command` is the invoke command the frontend should call
    /// ("open_privacy_pane:screen", "open_logs", "open_settings:storage", "open_settings:transcription", "rerun_diarization", "report_issue:ax_adapter").
    pub fn for_code(code: ProblemCode) -> Problem;
}
/// Set of currently raised problems; raise/clear are idempotent and return whether the UI must be told.
pub struct ProblemSet { active: BTreeMap<ProblemCode, (Problem, Option<MeetingId>)> }
impl ProblemSet { pub fn raise(&mut self, code: ProblemCode, meeting: Option<MeetingId>) -> Option<ipc::ProblemRaisedEvent>; pub fn clear(&mut self, code: ProblemCode) -> Option<ipc::ProblemClearedEvent>; pub fn current(&self) -> Option<&Problem> /* highest priority: screen_revoked > disk_full > disk_low > audio_tap > mic_revoked > model_missing > frames_sidecar > ax_adapter > diarization_failed */; }
/// Same as raise but selects an alternative body for codes with several causes: `model_missing` has variants `NotInstalled` (default) and `EngineCrashed` ("Transcription stopped — the speech engine crashed and could not be restarted. Audio is still being recorded."; action "Open Logs" → `open_logs`). The UI-SPEC code set is not extended.
pub enum ProblemVariant { Default, EngineCrashed }
impl ProblemSet { pub fn raise_variant(&mut self, code: ProblemCode, variant: ProblemVariant, meeting: Option<MeetingId>) -> Option<ipc::ProblemRaisedEvent>; }
```

#### 1.1.16 `audio`

```rust
pub const SAMPLE_RATE: u32 = 16_000;
pub fn rms_i16(samples: &[i16]) -> f32;          // sqrt(mean(x^2)) / 32768, so 0..1 scale (matches OpenWhispr's normalised thresholds)
pub fn peak_i16(samples: &[i16]) -> f32;
pub fn rms_f32(samples: &[f32]) -> f32;
pub fn i16_to_f32(src: &[i16], dst: &mut Vec<f32>);   // x / 32768.0
pub fn f32_to_i16(src: &[f32], dst: &mut Vec<i16>);   // clamp, round
pub fn bytes_to_i16_le(bytes: &[u8]) -> Vec<i16>;     // bytemuck, handles odd trailing byte by carrying it (returns remainder via BytesToI16 state struct)
pub struct WavWriter16k { /* hound::WavWriter<BufWriter<File>> */ }
impl WavWriter16k {
    pub fn create(path: &Utf8Path) -> Result<Self>;              // writes header with len 0; finalize patches
    pub fn write(&mut self, samples: &[i16]) -> Result<()>;      // flushes to OS every 1 s of audio (32 000 bytes) so a crash loses <= 1 s
    pub fn data_bytes(&self) -> u64;
    pub fn finalize(self) -> Result<()>;                         // hound finalize (patches header) + fsync
}
```

#### 1.1.17 `logging`

```rust
pub fn init_logging(logs_dir: &Utf8Path, file_stem: &str /* "meetings-tracker" | "meetings-mcp" */, to_stderr: bool) -> Result<tracing_appender::non_blocking::WorkerGuard>;
```

Daily rolling files `meetings-tracker.YYYY-MM-DD.log`, 14 files kept (`tracing_appender::rolling::Builder::max_log_files(14)`), JSON-less human format with target and span, `RUST_LOG` honoured, default `info,mt_capture=debug,mt_transcribe=debug`. `meetings-mcp` logs to stderr only (stdout is the wire) and to `meetings-mcp.<date>.log` in the same dir.

### 1.2 `mt-capture`

Module layout:

```
crates/mt-capture/src/
  lib.rs              Error, Result, re-exports
  constants.rs        every numeric constant of sections 4.1–4.8 (single source of truth)
  supervisor/mod.rs   SidecarProtocol trait, Supervisor<P>, SupervisorEvent, RestartPolicy, StopStrategy
  supervisor/stderr.rs  line splitter tolerant of partial reads and non-JSON lines
  supervisor/signals.rs graceful_stop(child, strategy) (nix SIGTERM/SIGKILL; on non-unix just kill)
  audio_tap.rs        AudioTapProtocol + AudioTapClient (PCM byte stream -> i16 chunks, events)
  tap_watchdog.rs     TapWatchdog (stall 6 s, gone-quiet 180 s, 3 restarts, tick-gap 5 s)
  mic_listener.rs     MicListenerProtocol + MicOwnership (PID/aggregate modes, own-pid exclusion)
  screen_frames.rs    ScreenFramesProtocol + ScreenFramesClient (stdin commands, frame events)
  observer.rs         MeetingObserverProtocol + ObserverClient + ObserverEvent (section 2.3)
  mic.rs              MicSource trait; cpal impl (macos), file/sine fake (all targets)
  activity.rs         ChannelActivity (RMS tails), ActivityMonitor
  auto_end.rs         AutoEndController (verbatim port of meetingAutoEndController)
  detector.rs         TeamsDetector state machine (section 4.2)
  levels.rs           LevelsMeter (20 Hz Levels for the UI)
  session.rs          CaptureSession: wires tap+mic+frames+observer for one meeting; typed channel of CaptureEvent
  permissions.rs      system-audio probe (spawn tap, 60 s), PermissionProbeResult
```

#### 1.2.1 Generic sidecar supervisor

```rust
pub trait SidecarProtocol: Send + 'static {
    /// Sidecar name as in mt_core::paths::SIDECAR_*; resolved through SidecarPaths.
    const NAME: &'static str;
    type Event: Send + std::fmt::Debug + 'static;
    fn argv(&self) -> Vec<std::ffi::OsString>;
    fn env(&self) -> Vec<(std::ffi::OsString, std::ffi::OsString)> { vec![] }   // DYLD_LIBRARY_PATH for the sherpa family
    fn stdin(&self) -> StdinMode;      // Null | Piped
    fn stdout(&self) -> StdoutMode;    // Null | Lines | Bytes
    /// Parse one stderr line. Return None to ignore (non-JSON diagnostics).
    fn parse_stderr(&mut self, line: &str) -> Option<Self::Event>;
    /// Parse one stdout line (only when stdout() == Lines).
    fn parse_stdout(&mut self, line: &str) -> Option<Self::Event> { None }
    /// Classify an event for the readiness gate.
    fn readiness(&self, ev: &Self::Event) -> Readiness;   // Ready | Fatal(String) | Neutral
    fn ready_timeout(&self) -> std::time::Duration;
    fn restart(&self) -> RestartPolicy;
    fn stop(&self) -> StopStrategy;
}
pub enum StdinMode { Null, Piped }
pub enum StdoutMode { Null, Lines, Bytes { read_buf: usize } }
pub enum Readiness { Ready, Fatal(String), Neutral }
#[derive(Clone, Debug)]
pub struct RestartPolicy {
    pub max_restarts: u32,            // within `window`; 0 = never restart
    pub window: Duration,
    pub backoff: &'static [Duration], // per attempt, last value repeats
    pub restart_on_fatal_ready: bool, // false: a Fatal readiness event (e.g. permission_denied) stops the supervisor for good
}
#[derive(Clone, Debug)]
pub enum StopStrategy {
    /// Close stdin, wait `grace`, then SIGTERM, wait `grace`, then SIGKILL. (screen-keyframes)
    CloseStdin { grace: Duration },
    /// SIGTERM, wait `grace`, then SIGKILL. (everything else)
    SigTerm { grace: Duration },
}

#[derive(Debug)]
pub enum SupervisorEvent<E> {
    Spawned { pid: u32, attempt: u32 },
    Ready { pid: u32 },
    Event(E),
    /// Only for StdoutMode::Bytes. Chunks are whatever read() returned; never assume framing.
    Stdout(bytes::Bytes),
    Exited { pid: u32, code: Option<i32>, signal: Option<i32>, during_stop: bool },
    Restarting { attempt: u32, reason: RestartReason, delay: Duration },
    GaveUp { reason: String },            // budget exhausted or Fatal readiness; supervisor is now Stopped
}
#[derive(Debug, Clone)]
pub enum RestartReason { Exited, ReadyTimeout, Requested(String) /* watchdog: "no_audio_delivered", "device_invalidated" */ }

pub struct Supervisor<P: SidecarProtocol> { /* tokio task handle, cmd channel */ }
impl<P: SidecarProtocol> Supervisor<P> {
    pub fn spawn(paths: SidecarPaths, protocol: P) -> (Self, tokio::sync::mpsc::Receiver<SupervisorEvent<P::Event>>);
    pub async fn wait_ready(&self) -> Result<u32 /*pid*/>;           // resolves on Ready, errs on GaveUp/timeout
    pub async fn write_stdin(&self, line: &str) -> Result<()>;        // appends "\n"; Err if StdinMode::Null or child gone
    pub async fn request_restart(&self, reason: &str) -> Result<()>;  // counts against the budget
    pub async fn stop(self) -> Result<ExitStatusSummary>;             // applies StopStrategy, waits, returns how it died
    pub fn pid(&self) -> Option<u32>;
    pub fn state(&self) -> SupervisorState;  // Starting | Ready | Restarting | Stopping | Stopped
}
```

Behaviour contract (tested by section 7.3):

1. `spawn` resolves the binary via `SidecarPaths::resolve(P::NAME)`; a missing binary is `GaveUp` immediately with the path in the message (no retries).
2. Child is `tokio::process::Command` with `kill_on_drop(true)`, `process_group(0)` on unix, `stdin/stdout/stderr` per the modes. stderr is always piped and line-split; lines longer than 64 KiB are truncated with a warning.
3. Readiness: the first event classified `Ready` flips to `Ready`; a `Fatal` before Ready is `GaveUp` if `!restart_on_fatal_ready`, else a restart; no Ready within `ready_timeout` is `RestartReason::ReadyTimeout`.
4. An unexpected exit (not during `stop`) is `Exited { during_stop: false }` followed by `Restarting` or `GaveUp`. The restart budget is a sliding window: attempts whose timestamps fall inside `window` count; the (max_restarts + 1)-th is `GaveUp`.
5. `stop` sets `during_stop` so exits are not counted; it never restarts; it waits at most `2 * grace + 1 s`.
6. Stdout bytes are forwarded as they arrive with a 64 KiB read buffer (one 100 ms tap chunk is 3200 bytes, so one read usually yields one to several chunks).
7. All events carry through a bounded `mpsc(1024)`; if the consumer lags, `Stdout` chunks are dropped (counted, logged every 100) and all other events block. Audio consumers must therefore drain promptly (they do: the tap client hands bytes to a dedicated task).

#### 1.2.2 Audio tap client

```rust
pub struct AudioTapProtocol { pub sample_rate: u32 /*16000*/, pub chunk_ms: u32 /*100*/ }
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TapEvent {
    Start { #[serde(rename = "sampleRate")] sample_rate: u32, channels: u8, #[serde(rename = "bitsPerChannel")] bits_per_channel: u8 },
    Stop,
    Warning { code: String /* device_invalidated | listener_unavailable */, reason: Option<String>, message: Option<String> },
    Error { code: String /* permission_denied | unsupported_os | start_failed | convert_failed | <coreaudio op> */, message: Option<String>, operation: Option<String>, status: Option<i64> },
    #[serde(other)] Unknown,
}
impl SidecarProtocol for AudioTapProtocol {
    const NAME: &'static str = SIDECAR_AUDIO_TAP; type Event = TapEvent;
    // argv: ["--sample-rate","16000","--chunk-ms","100"]; stdin Null; stdout Bytes{64 KiB}
    // readiness: Start -> Ready; Error{code: permission_denied|unsupported_os|start_failed|<op>} before Ready -> Fatal(code); Error{convert_failed} -> Neutral
    // ready_timeout: TAP_START_TIMEOUT_MS = 3_000 (permission probe uses 60 s via PermissionProbe, not this)
    // restart: TAP_RESTART_POLICY = { max_restarts: 3, window: whole session (Duration::MAX), backoff: [0 ms, 1 s, 3 s], restart_on_fatal_ready: false }
    // stop: SigTerm { grace: 5 s }
}

/// Owns the supervisor and turns the byte stream into i16 chunks + feeds the watchdog.
pub struct AudioTapClient { /* ... */ }
pub enum AudioTapOutput { Pcm(Vec<i16>) /* exactly what arrived, 1..n chunks */, Started, Interrupted { reason: String, recovering: bool }, Recovered, Fatal(String) }
impl AudioTapClient {
    pub fn start(paths: SidecarPaths) -> (Self, mpsc::Receiver<AudioTapOutput>);
    pub fn tick(&mut self, now: Instant);      // called by CaptureSession's 1 s ticker; drives TapWatchdog
    pub async fn stop(self) -> Result<()>;
}
```

#### 1.2.3 Tap watchdog (pure state machine, port of `meetingSystemAudioWatchdog.js`)

```rust
pub struct TapWatchdog { /* generation, last_chunk_at, last_audible_at, ever_audible, restarts: Vec<Instant>, restart_in_flight, pending_device_invalidation, recovery_failed, last_tick_at */ }
pub enum WatchdogAction { None, Restart(RestartReason), Interrupted { reason: &'static str, recovering: bool }, Resumed }
impl TapWatchdog {
    pub fn new() -> Self;
    pub fn record_chunk(&mut self, now: Instant, audible: bool);          // audible = rms >= SYSTEM_AUDIBLE_RMS (0.0015)
    pub fn report_device_invalidated(&mut self, now: Instant) -> WatchdogAction;
    pub fn restart_started(&mut self); pub fn restart_finished(&mut self, now: Instant, ok: bool) -> WatchdogAction;
    pub fn tick(&mut self, now: Instant) -> WatchdogAction;
}
```

Constants: `STALL_MS = 6_000`, `GONE_QUIET_MS = 180_000`, `MAX_TAP_RESTARTS = 3`, `TICK_GAP_MS = 5_000`. Rules exactly as `reference/audio-capture.md` 1.8: tick gap > 5 s rebases `last_chunk_at`/`last_audible_at`; no chunk for 6 s → `Restart(no_audio_delivered)`; `device_invalidated` → immediate restart (queued if one is in flight); 4th trigger → `recovery_failed`, `Interrupted{recovering:false}`; audible after `gone_quiet` → `Resumed`. The audio tap Problem (`audio_tap`) is raised when `recovering == false`; the UI-SPEC "auto-retry twice, 5 s apart, before showing" is satisfied by the 3-restart budget with backoff [0, 1 s, 3 s] plus the 6 s stall detection, which is at least 10 s before the user sees anything.

#### 1.2.4 Mic listener client

```rust
pub struct MicListenerProtocol;
#[derive(Debug, Clone, PartialEq)]
pub enum MicListenerLine { CapabilityPid, CapabilityAggregate, MicStart(u32), MicStop(u32), MicActive, MicInactive }
impl SidecarProtocol for MicListenerProtocol {
    const NAME: &'static str = SIDECAR_MIC_LISTENER; type Event = MicListenerLine;
    // argv: []; stdin Null; stdout Lines (parse_stdout parses the five line kinds; unknown lines ignored); stderr ignored
    // readiness: CapabilityPid | CapabilityAggregate -> Ready; ready_timeout 10 s
    // restart: { max_restarts: 5, window: 10 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }
    // stop: SigTerm { grace: 2 s }
}

/// Consumer state: who holds the mic. Replaces OpenWhispr's missing audioActivityDetector.
pub struct MicOwnership { mode: MicMode /* Unknown | Pid | Aggregate */, active_pids: BTreeSet<u32>, aggregate_active: bool, own_pids: BTreeSet<u32> }
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalMicState { pub reliable: bool /* mode == Pid */, pub external_active: bool, pub pids: Vec<u32> }
impl MicOwnership {
    pub fn new(own_pids: impl IntoIterator<Item = u32>) -> Self;   // our pid + every sidecar pid we spawn (added via add_own_pid)
    pub fn add_own_pid(&mut self, pid: u32); pub fn remove_own_pid(&mut self, pid: u32);
    /// Returns Some(state) when the externally visible state changed.
    pub fn apply(&mut self, line: MicListenerLine) -> Option<ExternalMicState>;
    pub fn state(&self) -> ExternalMicState;
}
```

Mapping PIDs to bundle ids is the observer's job (section 2): the detector joins `MicStart(pid)` with the observer's `apps` list (pid → bundle id, including helper pids whose outermost `.app` is Teams). When no observer is running (Linux tests, or helper missing) the detector falls back to "any external pid" with the longer dwell (section 4.2).

#### 1.2.5 Screen frames client

```rust
pub struct ScreenFramesProtocol { pub output_dir: Utf8PathBuf, pub start_epoch_ms: i64, pub interval_ms: u32, pub settle_ms: u32, pub heartbeat_ms: u32 /*60000*/, pub threshold: f64, pub max_long_edge: u32 /*1920*/, pub bundle_ids: Vec<String>, pub exclude_bundle_ids: Vec<String> }
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FramesEvent {
    Ready { #[serde(rename = "outputDir")] output_dir: String },
    PresentingMode { mode: String },
    Frame { path: String, #[serde(rename = "offsetMs")] offset_ms: u64, source: String, reason: String, #[serde(rename = "changeScore")] change_score: Option<f64>, width: u32, height: u32 },
    Error { code: String /* permission_denied | capture_failed | write_failed | start_failed | unsupported_os */, message: Option<String> },
    #[serde(other)] Unknown,
}
impl SidecarProtocol for ScreenFramesProtocol {
    const NAME: &'static str = SIDECAR_SCREEN_KEYFRAMES; type Event = FramesEvent;
    // argv exactly per sidecars.json (section 6.2 of this doc lists it); stdin Piped; stdout Null
    // readiness: Ready -> Ready; Error{start_failed|unsupported_os} -> Fatal; Error{permission_denied} -> Neutral (helper keeps running; client raises Problem screen_revoked)
    // ready_timeout 10 s; restart { max_restarts: 3, window: 30 s, backoff: [0, 2 s, 5 s], restart_on_fatal_ready: false }; stop CloseStdin { grace: 3 s }
}
pub struct ScreenFramesClient { /* supervisor */ }
pub enum PresentingMode { On, Off, Auto }
impl ScreenFramesClient {
    pub fn start(paths: SidecarPaths, p: ScreenFramesProtocol) -> (Self, mpsc::Receiver<SupervisorEvent<FramesEvent>>);
    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()>;   // writes "presenting on|off|auto"
    pub async fn snapshot_now(&self) -> Result<()>;                            // "snapshot"
    pub async fn stop(self) -> Result<()>;
}
```

After the 4th failure in 30 s the client reports `GaveUp`; `CaptureSession` marks `streams.snapshots = false` for the rest of the meeting (UI-SPEC 2.12 "Snapshots unavailable for the rest of this meeting") and raises Problem `frames_sidecar` only if the meeting is still running.

Presenting mode policy (`auto` is UNVERIFIED): the client starts in `Off` (capture the Teams call window) and switches to `On` when the observer reports `windows.presenting_toolbar == true` (section 2.3) or `sharing == "local"`, back to `Off` when it clears. The manual override from the UI (`hud_action`/menu "Snapshot the whole screen") is not in UI-SPEC v1 and is not exposed.

#### 1.2.6 Meeting observer client

See section 2.3 for the protocol and the full `ObserverEvent` enum. Restart policy `{ max_restarts: 5, window: 10 min, backoff: [1 s, 2 s, 5 s, 10 s, 30 s], restart_on_fatal_ready: true }`, stop `CloseStdin { grace: 2 s }`, readiness = the `hello` event, `ready_timeout` 10 s.

#### 1.2.7 Activity monitor (port of `meetingAudioActivityMonitor.js`)

```rust
pub struct ChannelActivity { threshold: f32, tail_ms: u64, pending: bool, last_active_at: Option<Instant>, active: bool }
pub struct ActivityMonitor { pub mic: ChannelActivity, pub system: ChannelActivity }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub struct Activity { pub mic_active: bool, pub system_active: bool }
impl ActivityMonitor {
    pub fn new() -> Self;   // mic: MEETING_MIC_ACTIVITY_RMS = 0.006, tail 2000; system: MEETING_SYSTEM_ACTIVITY_RMS = 0.004, tail 1000
    pub fn record_chunk(&mut self, source: Source, samples: &[i16]);   // sets pending once per tick when rms >= threshold (skips RMS once pending)
    pub fn tick(&mut self, now: Instant) -> Option<Activity>;         // Some on change only
    pub fn reset(&mut self);
}
```

#### 1.2.8 Auto-end controller (verbatim port of `meetingAutoEndController.js`)

```rust
pub const SILENCE_WINDOW_MS: u64 = 60_000; pub const FAST_SILENCE_MS: u64 = 10_000; pub const OWNERSHIP_CONFIRM_MS: u64 = 5_000; pub const OWNERSHIP_MIN_ACTIVE_MS: u64 = 30_000; pub const TICK_GAP_MS: u64 = 5_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)] #[serde(rename_all = "kebab-case")]
pub enum StopReason { MicReleased, Silence, ProcessExit }
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum AutoEndMode { Ownership, Fallback }
pub struct AutoEndSession { /* session_id, mode, external_mic_active, external_mic_active_since, mic_active, system_active, quiet_since, fast_arm_at, ownership_quiet_since, stopped, last_seen_at */ }
pub struct AutoEndController { session: Option<AutoEndSession> }
pub struct BeginArgs { pub reliable: bool, pub external_mic_active: bool, pub mic_active: bool, pub system_active: bool }
impl AutoEndController {
    pub fn new() -> Self;
    pub fn begin_session(&mut self, now: Instant, args: BeginArgs) -> Option<StopReason>;
    pub fn handle_external_mic_state(&mut self, now: Instant, reliable: bool, external_active: bool) -> Option<StopReason>;
    pub fn handle_audio_activity(&mut self, now: Instant, a: Activity) -> Option<StopReason>;
    pub fn handle_meeting_process_exit(&mut self, now: Instant) -> Option<StopReason>;
    pub fn tick(&mut self, now: Instant) -> Option<StopReason>;
    pub fn end_session(&mut self);
    pub fn mode(&self) -> Option<AutoEndMode>;
    /// Grace "Keep Recording": re-arm so the same evidence does not immediately fire again. Implemented as: stopped=false, quiet_since=now,
    /// ownership_quiet_since=None, fast_arm_at=None, and if mode==Ownership && !external_mic_active then mode=Fallback.
    pub fn resume_after_keep(&mut self, now: Instant);
}
```

Transition table is section 4.4; unit tests are the rows of that table.

#### 1.2.9 Microphone source

```rust
pub trait MicSource: Send + 'static {
    /// Starts delivering 16 kHz mono i16 chunks of ~100 ms (1600 samples) to `tx`. Errors on the stream go to `err`.
    fn start(self: Box<Self>, tx: mpsc::Sender<Vec<i16>>, err: mpsc::Sender<MicError>) -> Result<MicHandle>;
}
pub struct MicHandle { /* stop fn */ } impl MicHandle { pub fn stop(self); }
#[derive(Debug, Clone)] pub enum MicError { DeviceGone, Invalidated, PermissionDenied, Other(String) }

#[cfg(target_os = "macos")] pub struct CpalMic;     // default input device at its default config; downmix; rubato SincFixedIn to 16 kHz; rebuild on DeviceNotAvailable/StreamInvalidated and on default-input change (polled every 2 s via cpal default_input_device() name compare: UNVERIFIED that cpal exposes a change listener)
pub struct FakeMic { pub wav: Option<Utf8PathBuf>, pub realtime: bool }   // all targets; plays a 16 kHz wav in 100 ms chunks (looping) or silence
pub fn default_mic() -> Box<dyn MicSource>;  // cfg: CpalMic on macos, FakeMic{None} elsewhere; MT_FAKE_MIC_WAV env selects a file
```

#### 1.2.10 Levels meter

```rust
pub struct LevelsMeter { /* ring of 24 f32, window accumulators */ }
impl LevelsMeter {
    pub fn new() -> Self;
    pub fn push(&mut self, source: Source, samples: &[i16]);
    /// Called at 20 Hz (every 50 ms). mic/system = sqrt(rms_of_window) clamped 0..1 (rms 0..0.25 -> 0..1 range via sqrt(rms*4)); bars = last 24 windows of max(mic, system).
    pub fn sample(&mut self) -> ipc::Levels;
}
```

#### 1.2.11 Capture session

```rust
pub struct CaptureConfig {
    pub meeting_dir: Utf8PathBuf, pub meeting_id: MeetingId, pub started_at: DateTime<Utc>, pub t0: Instant,
    pub sidecars: SidecarPaths, pub snapshots: Option<ScreenFramesProtocol>, pub names: bool /* read_speaker_names && accessibility granted */,
    pub mic: Option<Box<dyn MicSource>>, pub system_audio: bool /* screen permission granted */, pub keep_mic_wav: bool, pub own_bundle_id: String,
}
pub enum CaptureEvent {
    Pcm { source: Source, offset_ms: u64, samples: Vec<i16> },      // consumed by mt-transcribe (via the Tauri crate), the wav writers and LevelsMeter
    FrameKept { entry_raw: FramesEvent /* Frame variant */ },         // Tauri crate converts via mt_core::store::frames
    StreamUp(StreamKind), StreamDown { kind: StreamKind, reason: String, permanent: bool },
    Observer(ObserverEvent),                                          // roster/active speaker/windows forwarded
    Activity(Activity),                                               // from ActivityMonitor at 1 Hz on change
    ExternalMic(ExternalMicState),
    Problem(ProblemCode), ProblemCleared(ProblemCode),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)] pub enum StreamKind { Mic, System, Snapshots, Names }
pub struct CaptureSession { /* tasks, clients, 1 s ticker */ }
impl CaptureSession {
    pub async fn start(cfg: CaptureConfig, shared_mic_listener: Option<Arc<MicListenerShared>>, shared_observer: Option<Arc<ObserverShared>>) -> Result<(Self, mpsc::Receiver<CaptureEvent>)>;
    pub fn levels(&self) -> Arc<parking_lot::Mutex<LevelsMeter>>;
    pub async fn set_presenting(&self, mode: PresentingMode) -> Result<()>;
    pub async fn resume_stream(&mut self, kind: StreamKind) -> Result<()>;   // after a permission re-grant: respawn tap / frames without touching the meeting
    pub async fn stop(self) -> Result<CaptureStats>;                         // stops tap, mic, frames; observer/mic-listener are app-lifetime and shared
}
pub struct CaptureStats { pub streams_seen: StreamsSeen, pub system_wav_bytes: u64, pub mic_wav_bytes: u64, pub frames: u32 }
```

The mic listener and the observer run for the app's lifetime (detection needs them when idle); `MicListenerShared`/`ObserverShared` wrap a supervisor and a `tokio::sync::broadcast` of their events so both the detector (idle) and the session (recording) subscribe.

#### 1.2.12 Teams detector

```rust
pub struct TeamsDetector { state: DetectorState, cfg: DetectorConfig, /* ... */ }
pub struct DetectorConfig { pub bundle_prefixes: Vec<String> /* ["com.microsoft.teams"] */, pub dwell_confirmed_ms: u64, pub dwell_mic_only_ms: u64, pub prompt_auto_dismiss_ms: u64, pub ignore_cooldown_ms: u64, pub resume_window_ms: u64 }
pub enum DetectorInput<'a> {
    ExternalMic(&'a ExternalMicState), Apps(&'a [ObservedApp]), Windows(&'a ObservedWindows), Tick(Instant),
    UserIgnored(&'a CallId), RecordingStarted { call_id: Option<&'a CallId> }, RecordingEnded, PromptShown, PromptTimedOut, SleepGap,
}
pub enum DetectorOutput {
    CallDetected(ipc::DetectedCall), CallTitleUpdated { call_id: CallId, title: String, participant_count: Option<u32> },
    CallEnded { call_id: CallId }, CallIgnored { call_id: CallId }, Rejoined { call_id: CallId } /* same episode resumed inside a grace or resume window */,
}
impl TeamsDetector { pub fn new(cfg: DetectorConfig) -> Self; pub fn step(&mut self, input: DetectorInput) -> Vec<DetectorOutput>; pub fn current_call(&self) -> Option<&ipc::DetectedCall>; pub fn state_name(&self) -> &'static str; }
```

States, inputs and constants: section 4.2.

#### 1.2.13 Permissions probe (system audio)

```rust
pub enum ProbeResult { Granted, Denied, Unknown(String) }
/// Spawns the tap with stdout null, waits up to 60 s for start (Granted) or error.code == permission_denied (Denied), then stops it.
/// Serialised: a probe never runs while a recording session holds the tap.
pub async fn probe_system_audio(paths: &SidecarPaths) -> ProbeResult;
```

Persisted by the Tauri crate in `state/permissions.json` as `{ "system_audio": "granted|denied|unknown", "checked_at": ... }`. UI-SPEC collapses system audio under "Screen Recording"; `get_permissions.screen` is `CGPreflightScreenCaptureAccess() && system_audio != denied`.

#### 1.2.14 Error

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)] Core(#[from] mt_core::Error),
    #[error("sidecar {name} not found at {path}")] SidecarMissing { name: &'static str, path: String },
    #[error("sidecar {name} failed to become ready: {reason}")] NotReady { name: &'static str, reason: String },
    #[error("sidecar {name} gave up: {reason}")] GaveUp { name: &'static str, reason: String },
    #[error("sidecar {name} is not running")] NotRunning { name: &'static str },
    #[error("permission denied: {0}")] PermissionDenied(&'static str),
    #[error("mic: {0:?}")] Mic(MicError),
    #[error("io: {0}")] Io(#[from] std::io::Error),
}
```

### 1.3 `mt-transcribe`

Module layout:

```
crates/mt-transcribe/src/
  lib.rs            Error, Result, re-exports
  constants.rs      section 4.1 constants
  engine.rs         Engine trait, EngineHandle, StreamHandle, EngineEvent, EngineCaps
  gate.rs           Gate: RMS gate (0.001 f32) with hangover; optional Silero hook (trait VadModel, no impl in v1)
  accumulator.rs    SegmentAccumulator (latest-wins per segment id, partials, finals, truncation)
  sherpa/mod.rs     SherpaServer supervisor (both server kinds), port selection, readiness, warm-up, lazy respawn
  sherpa/protocol.rs  SherpaResult (serde), online/offline wire helpers (f32 LE frames, Done/Done!, offline header)
  sherpa/online.rs  SherpaOnlineWs engine
  sherpa/offline.rs SherpaOfflineWs engine (VAD/RMS chunker + one connection per utterance)
  diarize.rs        Diarizer: run sherpa-onnx-diarize on a wav, parse, timeout
  merge.rs          merge_clusters_into_lines, cap_speaker_clusters, speaker suggestions
  models.rs         ModelManager: external discovery, link/copy with progress, engines.json capability probe
```

#### 1.3.1 Engine trait

```rust
#[derive(Clone, Debug)]
pub struct EngineCaps { pub streaming_partials: bool, pub max_concurrent_streams: u8 /* 2 */, pub name: &'static str /* "orukeet/online_ws" */ }
pub struct SourceStream { pub source: Source, pub source_start_ms: u64 /* offset of this stream's first sample within the meeting */ }

pub trait Engine: Send + Sync + 'static {
    fn caps(&self) -> EngineCaps;
    /// Make sure the backend is up (spawns/respawns the server if needed). Idempotent. Awaits readiness (<= 60 s) or errors.
    fn ensure_ready<'a>(&'a self) -> BoxFuture<'a, Result<()>>;
    /// Open a recognizer stream for one audio source. Events arrive on the returned receiver.
    fn open<'a>(&'a self, s: SourceStream) -> BoxFuture<'a, Result<(Box<dyn StreamHandle>, mpsc::Receiver<EngineEvent>)>>;
    fn shutdown<'a>(&'a self) -> BoxFuture<'a, ()>;
}
pub trait StreamHandle: Send + 'static {
    /// 16 kHz mono i16, any length; returns Err(Backpressure) if more than 10 s of audio is queued unsent.
    fn push(&mut self, offset_ms: u64, samples: &[i16]) -> Result<()>;
    /// Send Done and wait for drain (idle-timeout per section 4.6). Resolves with the truncated flag.
    fn finish(self: Box<Self>) -> BoxFuture<'static, FinishOutcome>;
    fn abort(self: Box<Self>);
}
pub struct FinishOutcome { pub truncated: bool, pub segments_emitted: u32 }
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Partial { source: Source, text: String },                     // "" clears
    Segment(mt_core::store::transcript::TranscriptLine),           // speaker_key = placeholder (me for mic, "s?" unresolved -> see 1.3.6); id assigned by the caller? NO: assigned here from a per-source counter seeded by `open`
    StreamError { source: Source, error: String, fatal: bool },
    Drained { source: Source, truncated: bool },
}
```

Segment ids: the accumulator keeps a per-source sequence seeded from `SourceStream` (the caller passes `next_seq` on resume; on a fresh meeting 0). Speaker keys on `EngineEvent::Segment`: mic → `me`; system → the sentinel `SpeakerKey::unresolved()` (`"s?"`), which the Tauri crate's `SpeakerResolver` (section 1.5.4) replaces before the line is written.

#### 1.3.2 Server supervisor (shared by both WS engines)

```rust
pub enum ServerKind { Online, Offline }
pub struct SherpaServerConfig { pub kind: ServerKind, pub models: ModelPaths, pub sidecars: SidecarPaths, pub cores: usize }
pub struct SherpaServerProtocol { /* built from config */ }
impl SidecarProtocol for SherpaServerProtocol {
    const NAME: &'static str = SIDECAR_SHERPA_ONLINE_WS; // or SIDECAR_SHERPA_OFFLINE_WS, chosen at runtime via a `name()` override: the trait gets `fn name(&self) -> &'static str { Self::NAME }` for this one case
    type Event = SherpaServerLine;   // Listening { port } | Fatal(String) | Log(String)
    // argv: section 6.2; env: DYLD_LIBRARY_PATH=<sidecar dir> (harmless on Linux)
    // stdin Null; stdout Lines (log only, parsed for "error"/"Failed" substrings -> Log); stderr: "Listening on:" -> Ready; lines containing "Failed to" / "what():" / "Check failed" before Ready -> Fatal
    // ready_timeout SHERPA_READY_TIMEOUT_MS = 60_000; restart: { max_restarts: 0 } (lazy respawn on next use instead); stop: SigTerm { grace: 5 s }
}
pub struct SherpaServer { /* Mutex<Option<Supervisor>>, port, kind */ }
impl SherpaServer {
    pub fn new(cfg: SherpaServerConfig) -> Self;
    pub async fn ensure_ready(&self) -> Result<u16 /*port*/>;      // spawn if not running; pick first free port 6146..=6169 (nothing accepting on 127.0.0.1, and bindable); wait Listening; warm up (online: 1 s zeros + Done through a full stream; offline: 1 s zeros request); mark engines.json
    pub fn ws_url(&self) -> Option<String>;                         // ws://127.0.0.1:<port>
    pub async fn stop(&self);
    pub fn is_running(&self) -> bool;                               // child alive (try_wait) and ready
}
```

Thread flags: `--num-threads = clamp(floor(cores*0.75), 1, 4)` when `cores >= 10` else `min(3, max(1, cores/2))`, with `--num-work-threads=2` (online) / `3` (offline), satisfying `work_threads * num_threads <= cores` on 8-core machines (3*2=6) and 10+ core machines (4*2=8).

Port scan note (UNVERIFIED whether 1.13.8 binds 0.0.0.0): the scan binds 127.0.0.1 only; if the server fails to start with "address in use" (stderr `Fatal`), the next `ensure_ready` tries the next port (up to 4 attempts).

#### 1.3.3 `SherpaOnlineWs`

```rust
pub struct SherpaOnlineWs { server: Arc<SherpaServer>, caps: EngineCaps }
impl SherpaOnlineWs { pub fn new(server: Arc<SherpaServer>) -> Self; }
impl Engine for SherpaOnlineWs { /* caps.streaming_partials = true; name "orukeet/online_ws" */ }
```

Per stream (`open`): one `tokio_tungstenite::connect_async(ws_url)`; a writer task takes `push` chunks, converts `i16 → f32 LE` into `Message::Binary`, sends immediately (no batching; 100 ms chunks are fine); a reader task parses each `Message::Text` as `SherpaResult` (`text, tokens, timestamps, segment, start_time, is_final`; unknown fields ignored; a non-JSON text other than `Done!` is treated as `{text: <that>, segment: current, is_final: false}` per `parakeetWsResult.js`); feeds `SegmentAccumulator`. `finish`: send `Text("Done")`, arm `FINISH_IDLE_TIMEOUT_MS = 10_000` re-armed by every message; on `Done!` → drained, `truncated=false`; on idle expiry or socket close without `Done!` → flush whatever the accumulator holds as a final segment with `truncated=true`, `Drained{truncated:true}`. Socket error mid-meeting: `StreamError{fatal:false}`, then reconnect once to a fresh stream with `source_start_ms = offset of the next pushed chunk` (the accumulator's `segment` numbering restarts; ids keep counting), while the server supervisor's `ensure_ready` respawns a dead server; if the second attempt fails, `StreamError{fatal:true}` and the stream is dead for the rest of the meeting (Problem `model_missing` is NOT raised; the live row sub-label uses `streams.*`; the meeting notes record "transcription stopped at mm:ss").

Gate: `Gate::should_send(samples) -> bool`: send when `rms_f32 >= 0.001` or within `GATE_HANGOVER_MS = 800` after the last send; gated-out audio is replaced by nothing (the server's own endpointing handles the silence; `start_time` in results is server-stream time, so the accumulator must map it: see 1.3.5).

#### 1.3.4 `SherpaOfflineWs` (fallback, section 0.1)

Same server supervisor with `ServerKind::Offline`. Per source, a chunker collects gated audio into utterances: cut when `GATE_SILENCE_CUT_MS = 700` of gated-out audio follows speech, or when the utterance reaches `OFFLINE_MAX_UTTERANCE_S = 15`; min utterance `0.4 s`. Each utterance is one WebSocket connection: binary `[i32 LE 16000][i32 LE num_bytes][f32 LE samples]` (may be split in 32 000-byte frames), read one JSON text, send `Done`, close. Result `text` (+ `timestamps`/`tokens` when present) becomes one `TranscriptLine` with `offset_ms = utterance_start_ms`. Up to 2 utterances in flight per source (bounded semaphore). `finish` flushes the open utterance and awaits in-flight requests with the same 10 s idle timer. `caps.streaming_partials = false`; a `Partial{text:""}` is emitted when an utterance opens so the UI shows the caret.

#### 1.3.5 Segment accumulator

```rust
pub struct SegmentAccumulator { source: Source, source_start_ms: u64, stream_time_offset_ms: u64 /* audio ms actually SENT (gate drops) */, segments: BTreeMap<u32, SherpaResult>, finalized_upto: u32, next_seq: u32, engine_name: String }
pub enum AccOutput { Partial(String), Final(TranscriptLine) }
impl SegmentAccumulator {
    pub fn new(source: Source, source_start_ms: u64, first_seq: u32, engine_name: &str) -> Self;
    /// Call for every chunk actually sent to the server so server time maps to meeting time.
    pub fn note_sent(&mut self, offset_ms: u64, n_samples: usize);
    pub fn push(&mut self, r: SherpaResult) -> Vec<AccOutput>;
    pub fn flush_truncated(&mut self) -> Option<TranscriptLine>;   // emits the current non-final segment as final with truncated=true, if non-empty
}
```

Mapping: the server's `start_time` is seconds of audio it has received. The accumulator keeps a sorted list of `(sent_stream_ms, meeting_offset_ms)` pairs (one per sent chunk, compacted to the last 600 entries) and maps `start_time*1000` to meeting time by the nearest preceding pair plus delta. `offset_ms = source_start_ms + map(start_time)`, `duration_ms = max(last timestamp*1000 + 300, 200)` for a final; when the next segment arrives its `start_time` tightens the previous `duration_ms` only if the previous line has not yet been emitted (it has, so no: duration is final at emission; the renderer's grouping tolerates it). Latest-wins: every message replaces `segments[segment]`; `is_final` emits `Final` for that segment id once (idempotent on repeats) and clears the partial; a non-final message emits `Partial(text)` only when the text changed. `words` = zip(tokens, timestamps) with `end_ms = next start or start + 200`, tokens' leading `▁`/space stripped into the `t` field, merging sub-word pieces that do not start with a word boundary.

#### 1.3.6 Diarizer

```rust
pub struct DiarizeConfig { pub models: ModelPaths, pub sidecars: SidecarPaths, pub num_clusters: i32 /* -1 */, pub threshold: f32 /* 0.55 */, pub min_on: f32 /* 0.2 */, pub min_off: f32 /* 0.5 */ }
#[derive(Clone, Debug, PartialEq)] pub struct Cluster { pub start_ms: u64, pub end_ms: u64, pub speaker: String /* speaker_00 */ }
pub struct DiarizeOutcome { pub clusters: Vec<Cluster>, pub exit_code: i32, pub elapsed: Duration, pub stderr_tail: String, pub timed_out: bool }
pub struct Diarizer { cfg: DiarizeConfig }
impl Diarizer {
    pub fn new(cfg: DiarizeConfig) -> Self;
    pub fn available(&self) -> bool;   // binary + two models present
    /// wav must be 16 kHz mono PCM16. Timeout = max(60 min, 2 s per audio second + 60 s). Non-zero exit -> empty clusters (not an error). Progress (stderr "progress NN%") is reported <= 2 Hz.
    pub async fn run(&self, wav: &Utf8Path, progress: mpsc::Sender<f32>, cancel: CancellationToken) -> Result<DiarizeOutcome>;
    pub fn parse_stdout(s: &str) -> Vec<Cluster>;  // regex ^(\d+\.?\d*)\s+--\s+(\d+\.?\d*)\s+(speaker_\d+)$ per trimmed line
}
```

Spawned through the generic supervisor (`StdoutMode::Lines`, `RestartPolicy{max_restarts:0}`, `readiness` = first stdout line → Ready, stop `SigTerm{grace: 2 s}`) so it shares resolution, env and logging; the WAV is `meeting_dir/audio/system.wav` written during the meeting (header repaired first if needed).

#### 1.3.7 Merge and suggestions

```rust
pub struct MergeOptions { pub diarized_source: Source /* System */, pub cap: Option<u32> /* MAX_SPEAKER_COUNT = 8 */ }
pub struct MergeResult { pub lines: Vec<TranscriptLine>, pub relabels: Vec<ipc::Relabel>, pub clusters_used: u32 }
/// Pure. For each line with source == diarized_source: pick the cluster with the largest overlap of [offset, offset+duration], else the one
/// nearest the midpoint; map cluster -> SpeakerKey via `speakers.key_for_cluster` unless the line already has speaker_source == ax|user
/// (AX names and user renames win over clusters). Mic lines are forced to `me`. Lines with speaker_source == diarization from an earlier
/// run are re-evaluated (rerun_diarization).
pub fn merge_clusters(lines: &[TranscriptLine], clusters: &[Cluster], speakers: &mut SpeakerTable, opts: &MergeOptions) -> MergeResult;
pub fn cap_speaker_clusters(clusters: Vec<Cluster>, cap: u32) -> Vec<Cluster>;  // keep top-`cap` by total duration; relabel the rest to the longest
/// AX-name-to-cluster reconciliation: if a cluster's segments were mostly (>= 60% of speech ms) labelled with one AX name during the call, the
/// cluster's record is merged into that name's record (source stays ax). Returns the merges applied.
pub fn reconcile_ax_names(lines: &mut [TranscriptLine], speakers: &mut SpeakerTable) -> Vec<(SpeakerKey /*removed*/, SpeakerKey /*kept*/)>;
/// Suggestions for the rename popover (UI-SPEC 2.5): unassigned AX roster names from this meeting first ("this_call"), then recent names by frequency ("recent").
pub fn suggestions(meeting: &MeetingJson, speakers: &SpeakerTable, recent: &[(String, u32)]) -> Vec<ipc::Suggestion>;
```

#### 1.3.8 Model manager

```rust
pub struct ModelManager { paths: ModelPaths, support: AppPaths }
pub enum InstallMode { Symlink, Copy }
impl ModelManager {
    pub fn status(&self) -> ipc::Models;                       // engines: [orukeet{installed, bytes, live:true}, whisper{installed:false, bytes:1_600_000_000}], speaker_models_installed, external, active_engine from Settings
    pub fn find_external(&self) -> Option<ExternalModelSet>;   // section 6.4
    /// Links or copies Orukeet + diarization models. Copy streams with progress (<= 2 Hz) and writes to <name>.part then renames; verifies sizes only.
    pub async fn install_external(&self, mode: InstallMode, progress: mpsc::Sender<ipc::ModelsProgressEvent>, cancel: CancellationToken) -> Result<()>;
    pub async fn download(&self, engine: EngineKind, progress: mpsc::Sender<ipc::ModelsProgressEvent>, cancel: CancellationToken) -> Result<()>;  // v1: Orukeet has no public URL (reference README 5) -> Err(Error::NoDownloadUrl); whisper -> Err(Error::Unsupported("whisper engine is not in v1"))
    pub fn probe_capabilities(&self) -> EngineCapabilities;    // reads state/engines.json
    pub fn record_capability(&self, kind: ServerKind, ok: bool, note: &str) -> Result<()>;
}
```

#### 1.3.9 Error

```rust
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)] Core(#[from] mt_core::Error),
    #[error(transparent)] Capture(#[from] mt_capture::Error),     // supervisor errors (mt-transcribe depends on mt-capture ONLY for the supervisor module; see Cargo deps) 
    #[error("model files missing: {0}")] ModelMissing(String),
    #[error("server not ready: {0}")] ServerNotReady(String),
    #[error("websocket: {0}")] WebSocket(String),
    #[error("backpressure: {queued_ms} ms queued")] Backpressure { queued_ms: u64 },
    #[error("diarization: {0}")] Diarize(String),
    #[error("no download url for {0:?}")] NoDownloadUrl(EngineKind),
    #[error("unsupported: {0}")] Unsupported(&'static str),
    #[error("cancelled")] Cancelled,
}
```

Dependency note: `mt-transcribe` depends on `mt-capture` solely for `mt_capture::supervisor` (the generic sidecar supervisor). This is the one edge in the graph between the two middle crates; it exists so there is exactly one supervisor implementation. `mt-capture` must therefore keep `supervisor` free of audio-specific code.

### 1.4 `mt-mcp` (binary `meetings-mcp`)

```
crates/mt-mcp/src/
  main.rs       arg parsing (--check, --root <dir>, --version), logging, serve(stdio)
  server.rs     MeetingsServer (rmcp ServerHandler + tool_router)
  tools.rs      param structs + handlers
  resources.rs  meeting://{id}/transcript.md and meeting://{id}/frames/{n}.jpg
  check.rs      --check implementation
```

Startup: `root = --root | $MT_STORAGE_ROOT | Settings::load_or_default(AppPaths::discover()).storage_location`. Opens `Index::open_ro(root/meetings.sqlite)`; if the DB is missing or older than the folders (any `meeting.json` mtime newer than the index's `updated_at`), tools fall back to a folder scan for that meeting (read-only; the MCP server never writes). Logging to stderr with `with_ansi(false)` and to the log dir.

Tools (all `annotations(read_only_hint = true, open_world_hint = false)`; params are `schemars::JsonSchema` structs with doc comments):

| Tool | Params | Returns |
| --- | --- | --- |
| `list_meetings` | `from?: String (ISO)`, `to?: String`, `query?: String`, `limit?: u32 (default 50, max 500)` | `Json<Vec<McpMeetingSummary>>` {id, title, started_at, ended_at, duration_ms, participants, frame_count, app, recovered} newest first; `query` filters title/participants via `meetings_fts` |
| `get_meeting` | `id: String`, `from_ms?: u64`, `to_ms?: u64`, `format?: "json"\|"markdown" (default markdown)` | markdown: `ContentBlock::text(transcript.md slice)` with the meeting header; json: `Json<McpMeeting>` {summary, speakers, segments[]} |
| `search_transcripts` | `query: String`, `limit?: u32 (default 20, max 100)`, `from?`, `to?` | `Json<Vec<McpSearchHit>>` {meeting_id, title, started_at, offset_ms, speaker, snippet (plain text with **bold** markers), kind} |
| `get_frames` | `id`, `from_ms?`, `to_ms?` | `Json<Vec<McpFrame>>` {index, offset_ms, mm_ss, window_title, width, height, file} |
| `get_frame` | `id`, `frame: u32` | `[text "frame <n> of <id> at mm:ss — <window_title>", image/jpeg base64]`; the full-size JPEG (<= 1920 px, typically 150–400 KB) |

Errors: unknown id → `CallToolResult::error("no such meeting: <id>")`; bad frame index → tool error; I/O failures → `McpError::internal_error`.

Resources: `list_resources` enumerates up to 200 newest meetings as `meeting://<id>/transcript.md` (`text/markdown`, `with_size`); templates `meeting://{id}/transcript.md` and `meeting://{id}/frames/{n}.jpg`; `read_resource` parses with a hand-written matcher (`meeting://` prefix, split on `/`), returns `ResourceContents::text`/`blob`.

`--check`: opens the index read-only, counts meetings, verifies `meetings_dir` is readable, prints exactly one JSON line to stdout `{"ok":true,"version":"<CARGO_PKG_VERSION>","meetings":142,"root":"<path>"}` or `{"ok":false,"version":"…","error":"<message>"}`, exit 0 either way (the Tauri `check_mcp` command parses it; a non-zero exit or non-JSON output becomes `{ok:false, error:"meetings-mcp did not respond"}`).

`get_info`: `Implementation::new("meetings-mcp", env!("CARGO_PKG_VERSION"))`, capabilities tools+resources, instructions "Read-only access to meetings recorded on this Mac by Meetings Tracker. Transcripts are plain text with speaker names and [mm:ss] offsets; frames are screen-share snapshots aligned to the same clock."

### 1.5 Tauri app crate (`apps/desktop/src-tauri`, package `app`, lib `app_lib`)

```
apps/desktop/src-tauri/src/
  main.rs            app_lib::run()
  lib.rs             run(): plugins (single-instance FIRST, deep-link, global-shortcut, autostart, opener, dialog, clipboard, nspanel, notification), setup(), invoke_handler![...]
  state.rs           AppState (section 1.5.1) + AppState::bootstrap()
  commands/mod.rs    registration list
  commands/library.rs      list_meetings, get_meeting, get_transcript, get_frames, search, get_recent_segments, get_suggestions, set_title, rename_speaker, rerun_diarization, delete_meeting, export_markdown, copy_transcript, copy_text, reveal_in_finder, save_frame
  commands/recording.rs    get_recording_state, start_recording, stop_recording, keep_recording, ignore_call, switch_recording, subscribe_levels, unsubscribe_levels, start_test_recording, hud_action
  commands/settings.rs     get_settings, set_settings, get_ui_state, set_ui_state, get_storage, choose_storage_location, get_appearance
  commands/permissions.rs  get_permissions, request_permission, open_privacy_pane, relaunch
  commands/models.rs       get_models, link_external_models, copy_external_models, download_model, cancel_download, set_active_engine
  commands/mcp.rs          get_mcp_config, check_mcp
  commands/misc.rs         show_main_window, report_issue, open_logs
  events.rs          emit helpers: one fn per event name taking the ipc payload struct; emit_to("hud", ...) for hud://*
  recording/mod.rs   RecordingController: the session FSM (section 4.3), owns CaptureSession + Engine streams + writers
  recording/pipeline.rs   per-meeting tasks: pcm fan-out (engine, wav, levels, activity), segment sink, frame sink
  recording/speakers.rs   SpeakerResolver (active-speaker-at-time -> SpeakerKey), roster collection
  recording/processing.rs ProcessingRunner: finalising -> diarizing -> indexing, journals, retries
  recording/recovery.rs   launch-time recovery (section 3.4)
  detection.rs       DetectionService: owns mic listener + observer (shared), TeamsDetector, prompt timers, on_call policy
  hud.rs             HudController: nspanel creation, show/hide variants, positioning, auto-dismiss timers
  tray.rs            TrayController: icon states, menu rebuild, 1 s timer
  permissions.rs     PermissionsService: 2 s poll, persisted system-audio state, change events, relaunch flag
  windows.rs         window creation/show helpers (main, settings, onboarding), vibrancy, drag region
  shortcuts.rs       global shortcut registration/rebinding
  deeplink.rs        meetingstracker:// handling + single-instance args
  storage.rs         get_storage computation (du of meetings/, cached 30 s), disk thresholds
  appearance.rs      Appearance polling (macos) / defaults
  logging.rs         init via mt_core::logging
  macos/mod.rs       cfg(target_os = "macos") only: tcc.rs (preflight/request), recycle.rs (NSWorkspace.recycle), alert.rs (NSAlert sheets), appearance.rs (accent/dark/reduce-*), displays.rs (display holding a window/pid for HUD placement), process.rs (pid alive)
  platform_stub.rs   non-macOS stand-ins for macos/ (all permissions granted, recycle = move to <storage_root>/.trash, alerts auto-confirm in tests via env MT_AUTO_CONFIRM)
```

#### 1.5.1 AppState

```rust
pub struct AppState {
    pub paths: Arc<RwLock<AppPaths>>,
    pub settings: Arc<RwLock<Settings>>,
    pub ui_state: Arc<RwLock<UiState>>,
    pub index: Arc<Mutex<Index>>,                       // rw connection; single writer
    pub sidecars: SidecarPaths,
    pub models: Arc<ModelManager>,
    pub engine: Arc<RwLock<Option<Arc<dyn Engine>>>>,   // built lazily on first need; swapped by set_active_engine
    pub sherpa: Arc<SherpaServer>,
    pub diarizer: Arc<Diarizer>,
    pub recording: Arc<RecordingController>,
    pub detection: Arc<DetectionService>,
    pub permissions: Arc<PermissionsService>,
    pub problems: Arc<Mutex<ProblemSet>>,
    pub hud: Arc<HudController>,
    pub tray: Arc<TrayController>,
    pub levels_subscribers: AtomicUsize,
    pub downloads: Arc<Mutex<Option<CancellationToken>>>,
    pub started_at: Instant,
}
```

Bootstrap order in `setup()` (section 3.1): logging → paths → settings → index → recovery scan → permissions → detection service → tray → HUD panel → shortcuts → autostart sync → deep-link → `models://found_external` → ready.

#### 1.5.2 Command → crate mapping (every invoke in UI-SPEC 10.2 and 10.3)

| Command | Implementation |
| --- | --- |
| `list_meetings{scope}` | `index.list_meetings(scope, now, tz)`; `count_and_bytes()`; plus the live/detected row is NOT included (the frontend builds it from `get_recording_state`) |
| `get_meeting{id}` | `MeetingStore::open(id)` → `MeetingJson` + `SpeakerStats` → `MeetingDetail{folder_path, has_audio, speakers}`; unreadable → `MeetingDetail{unreadable:true}` from the index row |
| `get_transcript{id,from_ms?,to_ms?}` | `read_transcript` + `filter_range` → `Vec<Segment>`; for the live meeting, reads from the controller's in-memory lines (no disk race) |
| `get_frames{id}` | `FrameIndex::load().to_ipc()` |
| `search{query,scope,limit}` | `index.search` |
| `get_recording_state` | `RecordingController::snapshot()` (section 4.3) + `detection.current_call()` + `problems.current()` |
| `get_recent_segments{id,limit}` | controller in-memory tail |
| `get_suggestions{meeting_id}` | `mt_transcribe::merge::suggestions(meeting, speakers, index.recent_speaker_names(30))` |
| `get_settings` / `set_settings` | `Settings` load/`merge_partial`+`save`; side effects: `launch_at_login` → autostart plugin; `record_shortcut` → re-register; `storage_location` → `AppPaths::with_storage_root` + reopen index + `storage://changed`; `read_speaker_names`/`snapshots_*` apply to the next meeting; emits `settings://changed` |
| `get_permissions` | `PermissionsService::current()` |
| `get_models` | `models.status()` |
| `get_storage` | `storage::compute()` |
| `get_mcp_config` | binary path = `exe_dir/meetings-mcp`; `desktop_json` = the JSON of research/rmcp-server.md 9 with that path; `code_command` = `claude mcp add --transport stdio --scope user meetings -- "<path>"`; `binary_present` |
| `check_mcp` | spawn `meetings-mcp --check` with 10 s timeout, parse the JSON line |
| `get_appearance` | `appearance::current()` |
| `get_ui_state` / `set_ui_state` | load/merge/save `ui-state.json` (debounced by the frontend; the backend writes immediately) |
| `start_recording{call_id?}` | `permissions.screen_granted()` else `Err(InvokeError{code:"screen_permission"})`; `recording.start(StartArgs{app, call_id, title_hint})` |
| `stop_recording` | `recording.stop(StopCause::User)` |
| `keep_recording` | `recording.keep()` |
| `ignore_call{call_id}` | `detection.ignore(call_id)` → `call://ignored` |
| `switch_recording{call_id}` | `recording.stop(StopCause::Switch)` then `start` with the new call; the first meeting goes through normal processing |
| `set_title{id,title}` | `MeetingStore::set_title` (title_source user) → index upsert → `meeting://updated` |
| `rename_speaker{id,speaker_key,name,segment_id?}` | `MeetingStore::rename_speaker` (segment_id: only that line gets a new/user key; else `SpeakerTable::rename` + rewrite lines) → re-render md → index `replace_segments` → `meeting://speakers_updated` + `meeting://updated` |
| `rerun_diarization{id}` | `ProcessingRunner::run(id, from: Diarizing, force: true)` |
| `delete_meeting{id}` | native NSAlert (macos) → `recycle(folder)` → `index.delete_meeting` → `meeting://deleted`; returns `{deleted}` |
| `export_markdown{id}` | save panel (dialog plugin) → `mt_core::export::export_markdown_bundle(meeting_dir, dest)` |
| `copy_transcript{id,for_claude}` | clipboard ← `render_transcript_md(opts{inline_frames: for_claude})` (for_claude=false drops image lines and the header) |
| `copy_text{text}` | clipboard |
| `reveal_in_finder{id}` | opener plugin `reveal_item_in_dir` |
| `save_frame{id,index}` | copy JPEG to `~/Downloads/<title or "Meeting"> — mm-ss.jpg` (dedupe with ` (2)`), return path |
| `request_permission{kind:microphone}` | `macos::tcc::request_microphone` (AVCaptureDevice) → `permission://changed` on callback |
| `open_privacy_pane{kind}` | opener `x-apple.systempreferences:com.apple.preference.security?Privacy_{Microphone|ScreenCapture|Accessibility}` |
| `relaunch` | `app.restart()` after the recording controller confirms idle (else `Err("recording")`) |
| `link_external_models` / `copy_external_models` | `models.install_external(Symlink|Copy)` with `models://progress` |
| `download_model{engine}` / `cancel_download` | `models.download` (v1 returns the `NoDownloadUrl` error, which the UI shows as the row text "Copy from OpenWhispr or place the files in models/") |
| `set_active_engine{engine}` | settings + rebuild `engine` on next meeting |
| `choose_storage_location` | open-folder panel → `set_settings{storage_location}` path; refuses while recording |
| `subscribe_levels` / `unsubscribe_levels` | refcount; the 20 Hz emitter task runs while `> 0 && recording` |
| `show_main_window{meeting_id?}` | show+focus `main`; if `meeting_id`, emit `ui://open_meeting` after the window reports `ready` (the frontend invokes `get_recording_state` first; emission is delayed 100 ms if the window was just created) |
| `hud_action{variant,action}` | section 1.5.5 dispatch table |
| `start_test_recording` | `recording.start_test()` (section 4.3, Test state) |
| `report_issue{code}` | opener `https://github.com/<repo>/issues/new?title=<code>&body=<versions+last 50 log lines url-encoded, capped 6 KB>` |
| `open_logs` | opener reveal `logs_dir` |

Invoke errors are serialised as `{ "code": "<snake>", "message": "<human>" }` (`InvokeError` implements `serde::Serialize`); codes: `screen_permission`, `recording`, `not_found`, `unreadable`, `busy`, `cancelled`, `io`, `internal`.

#### 1.5.3 RecordingController

```rust
pub enum StartArgs { Teams { call: ipc::DetectedCall }, Manual, Test }
pub enum StopCause { User, Switch, Grace, DiskFull, Quit, Fatal(String) }
impl RecordingController {
    pub async fn start(&self, args: StartArgs) -> Result<ipc::RecordingStartedEvent>;
    pub async fn stop(&self, cause: StopCause) -> Result<()>;          // Recording|Grace -> Finishing
    pub async fn keep(&self) -> Result<()>;                              // Grace -> Recording
    pub async fn on_call_ended(&self, call_id: &CallId, reason: StopReason);   // Recording -> Grace (if call matches)
    pub async fn on_call_rejoined(&self, call_id: &CallId);              // Grace -> Recording; or Processing/Ready within RESUME_WINDOW -> Recording (resume)
    pub fn snapshot(&self) -> ipc::RecordingState;
    pub async fn resume_stream(&self, kind: StreamKind);                 // permission re-granted
    pub async fn on_sleep_wake(&self, slept_for: Duration);              // UI-SPEC row 13
    pub fn recent_segments(&self, n: usize) -> Vec<ipc::Segment>;
    pub fn adopt_call(&self, call: &ipc::DetectedCall);                  // manual recording + Teams call starts: app becomes teams, title updates (UI-SPEC 3 "Manual recording")
}
```

The FSM is section 4.3. Per-meeting pipeline (`recording/pipeline.rs`): `CaptureEvent::Pcm` fans out to (a) the engine stream for that source (through `Gate`), (b) `WavWriter16k` (system always, mic if keep_audio), (c) `LevelsMeter`, (d) `ActivityMonitor`; `EngineEvent::Segment` → `SpeakerResolver` → `TranscriptWriter::append` → `index.append_segment` → `transcript://segment`; `EngineEvent::Partial` → `transcript://partial` (rate-limited to 10 Hz per source, last value wins); `CaptureEvent::FrameKept` → `process_new_frame` (spawn_blocking) → `FrameIndex::upsert`+save → `frames://kept`; journal heartbeat every 5 s.

#### 1.5.4 SpeakerResolver

Holds the observer's `active_speaker` timeline for the current meeting: `Vec<(offset_ms, Option<String>)>`. For a system segment `[a, b)`, the name active for the largest share of `[a, b)` wins if that share `>= 0.5` and the name is non-null; else the key stays `SpeakerKey::unresolved()`... which must never reach disk: unresolved system lines get `speakers.allocate(Diarization, None)` **once per contiguous run of unresolved segments separated by less than 3 s** (so a 10-minute monologue with AX off is one "Speaker 1", not ten). When diarization runs later it re-labels every `speaker_source == diarization` line; AX/user lines are kept. Roster names (`roster` events) are stored on `MeetingJson.roster` for participants and suggestions.

#### 1.5.5 HUD, tray, windows, permissions, shortcuts, autostart, single instance, deep link, logging

HUD (`hud.rs`): one `tauri-nspanel` panel labelled `hud`, created hidden at setup with `can_become_key_window: false`, `is_floating_panel: true`, `PanelLevel::Status`, style `nonactivating_panel | borderless`, collection `can_join_all_spaces | full_screen_auxiliary | stationary | ignores_cycle`, 360×76, `HudWindow` vibrancy, `content_protected(true)` so it never appears in our own snapshots. `show(variant, payload)` positions it 12 px below the menu bar and 12 px from the right edge of the display that contains the Teams call window (observer `windows.call_window.bounds` → `macos::displays::display_for_rect`), else the main display; emits `hud://show{variant, call?, meeting?, problem?, auto_dismiss_ms}`; `order_front_regardless()`. Auto-dismiss timers: A 20 s, B 4 s, C 8 s, D none, E 20 s; the frontend reports hover pause through `hud_action{action:"hover"}`/`"unhover"` (added to the `action` enum as non-UI-SPEC extras the HUD page uses; harmless if unused). `hud_action` dispatch: `(A, primary) → start_recording(call)`, `(A, secondary) → ignore_call`, `(A′, primary) → open_privacy_pane(screen)`, `(B, primary) → stop_recording`, `(C, primary) → show_main_window(meeting)`, `(D, primary) → problem.action.command`, `(E, primary) → switch_recording`, `(E, secondary|close|timeout) → hide`, `(*, close) → hide` (+ for A: counts as timeout, not ignore).

Tray (`tray.rs`): `TrayIconBuilder::with_id("main")`, template glyph; five icon states as five pre-rendered PNGs (`icons/tray/{idle,detected,recording,processing,problem}@2x.png`, the dotted ones non-template); `title` = `mm:ss` while recording and `show_menu_bar_timer`; a 1 s `tokio::time::interval` task updates title and, while the menu is open, the disabled status items (`MenuItem::set_text`). Menu rebuilt on state change via `tray.set_menu(Some(menu))`. Item ids: `status_1..status_5`, `primary`, `secondary`, `recent_<id>`, `open`, `settings`, `quit`. `quit` while recording → NSAlert "Stop recording and quit?" → `stop(Quit)` → wait for Finishing (not Processing: processing is abandoned and `.processing.json` makes the next launch resume it) → exit.

Windows (`windows.rs`): `main` from `tauri.conf.json` (section 6.2 config), `settings` and `onboarding` created on demand with `WebviewWindowBuilder` and fixed sizes; `CloseRequested` on `main` → `prevent_close` + hide; Dock click (`RunEvent::Reopen`) → show main. Vibrancy via config `windowEffects` with `window-vibrancy` as the runtime fallback if the config key is rejected (UNVERIFIED key names, research/tauri2-macos.md 1a).

Permissions (`permissions.rs`): `PermissionsService::poll()` every 2 s while any window is visible or a recording is live (else every 10 s): `microphone = AVCaptureDevice.authorizationStatus == authorized`, `screen = CGPreflightScreenCaptureAccess() && system_audio != denied`, `accessibility = AXIsProcessTrusted()`; `screen_needs_relaunch` = the persisted state at launch was false and it is now true (macOS applies SCK grants after relaunch). Emits `permission://changed` on change and feeds the controller (`resume_stream` / Problem `screen_revoked`|`mic_revoked`) and the detector (A′ ↔ A).

Shortcuts (`shortcuts.rs`): `tauri-plugin-global-shortcut`; `record_shortcut` default `Control+Alt+Super+R` → `idle: start manual`, `detected: start(call)`, `recording: stop`, `grace: keep`; `Control+Alt+Super+M` → show main + `ui://focus_search`.

Autostart: `tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--background"]))`; `--background` suppresses showing `main` at launch; toggle synced from `settings.launch_at_login` at setup and on change; disabled (no-op, logged) when `!tauri::is_dev()` is false.

Single instance: first plugin; callback forwards `args` to `deeplink::handle_args` and shows `main`.

Deep link: scheme `meetingstracker` (`tauri-plugin-deep-link`, `desktop.schemes`); `meetingstracker://open_meeting/<id>?t=<ms>` → `show_main_window{meeting_id}` + `ui://open_meeting{meeting_id, offset_ms}`. The MCP `get_meeting` output includes the link in its header so Claude can hand the user a clickable jump.

Logging: `mt_core::logging::init_logging(logs_dir, "meetings-tracker", is_dev)` at the top of `run()`; `tauri-plugin-log` is removed. Panics are logged via `std::panic::set_hook` before the runtime starts; the recording journal makes them recoverable.

Sleep/wake: `macos::power` registers for `NSWorkspaceWillSleepNotification`/`DidWake` (objc2-app-kit); on wake the controller gets `on_sleep_wake(slept_for)`: if a recording was live, the detector is queried: call window still present (observer) or Teams still holds the mic → continue (segments keep their clock; a `notes` line records the gap); else `stop(Grace)` with `ended_at = sleep timestamp`.

### 1.6 Where macOS-only code lives

| Module | API | Crate |
| --- | --- | --- |
| `app_lib::macos::tcc` | `microphone_status() -> MicStatus`, `request_microphone(cb)`, `screen_recording_granted() -> bool`, `request_screen_recording() -> bool`, `accessibility_trusted() -> bool`, `request_accessibility() -> bool` | Tauri |
| `app_lib::macos::recycle` | `recycle(path) -> Result<()>` via `NSWorkspace.recycleURLs` | Tauri |
| `app_lib::macos::alert` | `confirm_sheet(window, title, body, ok_label, destructive) -> bool` (NSAlert `beginSheetModalForWindow`, awaited through a oneshot) | Tauri |
| `app_lib::macos::appearance` | `current() -> Appearance` (NSColor.controlAccentColor, NSApp.effectiveAppearance, NSWorkspace.accessibilityDisplayShouldReduceMotion/Transparency/IncreaseContrast), `watch(cb)` (distributed notification `AppleInterfaceThemeChangedNotification`, `AppleColorPreferencesChangedNotification`, `NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification`) | Tauri |
| `app_lib::macos::displays` | `display_for_rect(CGRect) -> Option<DisplayFrame>`, `main_display() -> DisplayFrame`, `menu_bar_height()` | Tauri |
| `app_lib::macos::power` | sleep/wake observer | Tauri |
| `app_lib::macos::process` | `pid_alive(u32) -> bool` (`kill(pid, 0)`), `own_pid()` | Tauri (Linux: same via nix) |
| `mt_capture::mic::CpalMic` | the only `cfg(target_os = "macos")` in the three libraries | mt-capture |

Everything else about macOS is a sidecar.

---

## 2. Native helpers

### 2.1 Copied from OpenWhispr unchanged except renames

| Source on the Mac (`~/Documents/GitHub/dev-agent-workspace/openwhispr/`) | Destination | Renames (string literals only; no behaviour change) | Build |
| --- | --- | --- | --- |
| `resources/macos-audio-tap.swift` | `native/audio-tap/macos-audio-tap.swift` | `openwhispr-audio-tap` → `meetings-tracker-audio-tap`; `OpenWhispr Audio Tap` → `Meetings Tracker Audio Tap`; `com.openwhispr.audio-tap.` → `com.mihirshilpi.meetingstracker.audio-tap.` | `xcrun swiftc -O -target arm64-apple-macos14.2 macos-audio-tap.swift -o ../../apps/desktop/binaries/macos-audio-tap-aarch64-apple-darwin -framework CoreAudio -framework AudioToolbox -framework AVFoundation -framework Foundation` |
| `resources/macos-screen-keyframes.swift` | `native/screen-frames/macos-screen-keyframes.swift` | `com.openwhispr.screen-keyframes` → `com.mihirshilpi.meetingstracker.screen-keyframes` (both queue labels) | `xcrun swiftc -O -target arm64-apple-macos14.0 … -framework ScreenCaptureKit -framework CoreGraphics -framework ImageIO -framework UniformTypeIdentifiers -framework Foundation` |
| `resources/macos-mic-listener.swift` | `native/mic-listener/macos-mic-listener.swift` | none needed | `xcrun swiftc -O -target arm64-apple-macos14.0 … -framework CoreAudio -framework Foundation`; keep the `-D MIC_LISTENER_STATE_TEST` fixture mode compiling (it is the spec for `MicOwnership` tests) |

Their protocols are fixed by `reference/sidecars.json` and restated in sections 1.2.2, 1.2.4, 1.2.5. `scripts/build-native.sh` (owned by WP7) builds all four helpers into `apps/desktop/binaries/` and `codesign --force --sign "${MT_SIGN_IDENTITY:--}"` each.

### 2.2 New helper: `macos-meeting-observer`

Purpose: everything about Teams that needs AppKit, CoreGraphics or Accessibility, in one process, emitting NDJSON. It never records anything. It is the only component that knows what a "Teams window" or an "AX tile" is; the Rust side treats its output as data.

Source: `native/meeting-observer/macos-meeting-observer.swift` (single file, ~900 lines budget) plus `native/meeting-observer/teams-adapter.json` (the data-driven string tables, embedded at build time with `-D` or read next to the binary; see 2.2.7). Frameworks: `AppKit`, `ApplicationServices` (AX), `CoreGraphics`, `Foundation`. Build: `xcrun swiftc -O -target arm64-apple-macos14.0 macos-meeting-observer.swift -o …/macos-meeting-observer-aarch64-apple-darwin -framework AppKit -framework ApplicationServices -framework CoreGraphics -framework Foundation`.

Permissions: none for `apps`; Screen Recording for window titles (`kCGWindowName`, attributed to the parent app); Accessibility for `roster`/`active_speaker`. The helper reports what it has in `hello` and in `error` events and keeps running with whatever works.

#### 2.2.1 CLI

```
macos-meeting-observer
  [--bundle-prefixes com.microsoft.teams]      comma list; default "com.microsoft.teams"
  [--self-pid <pid>]                           our app pid; excluded from `apps` and used to attribute sidecars
  [--apps-interval-ms 1000]                    NSWorkspace scan interval (notifications are also subscribed; the scan is the reconcile)
  [--windows-interval-ms 1000]                 CGWindowList poll while a watched app is running (0 = off)
  [--ax-interval-ms 1000]                      active-speaker poll while a call window exists and AX is enabled
  [--roster-interval-ms 5000]                  roster walk interval
  [--ax on|off]                                initial AX mode (default on if trusted)
  [--ax-timeout-ms 600]                        AXUIElementSetMessagingTimeout
  [--ax-max-depth 32] [--ax-max-nodes 4000]
  [--adapter <path/to/teams-adapter.json>]     overrides the embedded table
  --dump-ax [--dump-depth 40] [--dump-out <path>]   debug: set enablement attrs, wait 2 s, dump the whole AX tree of every watched pid to stdout (or file) as NDJSON {type:"ax_node",...}; exit 0
  --probe                                      debug: print one `hello`, one `apps`, one `windows`, exit 0
  --version
```

stdin (line commands): `ax on`, `ax off`, `dump` (one-off AX dump to stderr as NDJSON `ax_node` lines), `windows now`, `roster now`. EOF → exit 0. SIGTERM/SIGINT → exit 0.

#### 2.2.2 Output: NDJSON on stdout (one object per line; `v: 1` on every line; `ts` = epoch ms)

```jsonc
{"type":"hello","v":1,"ts":…,"version":"0.1.0","ax_trusted":true,"screen_recording":true,"bundle_prefixes":["com.microsoft.teams"],"adapter_version":"2026-10-31"}

// Watched apps. Emitted on change and on every apps-interval reconcile only if changed. `apps` is the full current set.
{"type":"apps","v":1,"ts":…,"apps":[{"bundle_id":"com.microsoft.teams2","pid":4812,"name":"Microsoft Teams","helper_pids":[4830,4841],"launched_at":…}]}

// Windows of watched apps. Emitted on change (any field of any window) and at most once per windows-interval. Full set each time.
{"type":"windows","v":1,"ts":…,"owner_pid":4812,"call_window":{"id":9123,"title":"Weekly sync | Microsoft Teams","meeting_name":"Weekly sync","bounds":{"x":120,"y":80,"w":1440,"h":900},"layer":0,"on_screen":true}|null,
 "main_window":{"id":9001,"title":"Chat | Microsoft Teams",…}|null,
 "compact_window":{…}|null, "popout_windows":[{…}], "presenting_toolbar":{"id":9200,"bounds":{…},"layer":25}|null,
 "sharing":"none"|"local"|"unknown", "all":[{"id":…,"title":…,"bounds":…,"layer":…,"on_screen":…,"class":"main|call|compact|popout|toolbar|stub|chat_popout|unknown"}]}

// Roster (People pane and/or tiles). Full set, deduped, emitted on change and at most once per roster-interval.
{"type":"roster","v":1,"ts":…,"source":"tiles"|"people_pane"|"both","participants":[{"name":"Priya Natarajan","muted":true,"speaking":false,"role":null},{"name":"Jon Doe","muted":false,"speaking":true,"role":"Organizer"}],"count":2,"truncated":false}

// Active speaker. Emitted on change only (null when nobody). `confidence`: "ax_speaking_suffix" (tile said ", speaking") or "ax_single_unmuted" (exactly one unmuted non-self tile) or "none".
{"type":"active_speaker","v":1,"ts":…,"name":"Jon Doe"|null,"confidence":"ax_speaking_suffix"|"ax_single_unmuted"|"none","available":true}

// Capability/degradation signal. `available:false` means AX produced no tiles for >= 10 s while a call window existed.
{"type":"ax_status","v":1,"ts":…,"available":false,"reason":"not_trusted"|"empty_tree"|"timeout"|"no_webarea"|"disabled","web_area_pid":4830|null}

// Errors, deduped by code (re-emitted when the code changes or every 60 s).
{"type":"error","v":1,"ts":…,"code":"ax_not_trusted"|"ax_timeout"|"cgwindow_no_titles"|"adapter_invalid"|"internal","message":"…"}

{"type":"heartbeat","v":1,"ts":…,"uptime_ms":…}   // every 5 s
```

#### 2.2.3 (a) App watching

`NSWorkspace.shared.notificationCenter` observers for `didLaunchApplicationNotification` / `didTerminateApplicationNotification`, plus an initial and periodic (`apps-interval`) scan of `NSWorkspace.shared.runningApplications`. An app is watched when `bundleIdentifier.hasPrefix(any bundle prefix)`. Each watched app is refcounted by bundle id **separately** (teams2 and classic Teams are two entries). `helper_pids`: all running processes (via `proc_listpids`/`sysctl KERN_PROC_ALL`) whose executable path lies under the app's `bundleURL` (this is how the mic-holding `Microsoft Teams WebView` helper pid maps to `com.microsoft.teams2`; `research/teams-detection-and-ax.md` section 1). `self-pid` and its children are never listed.

#### 2.2.4 (b) Window classification

`CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)` filtered to `kCGWindowOwnerPID ∈ {app pid} ∪ helper_pids`. Per window: `id, title (kCGWindowName, may be nil without Screen Recording), bounds, layer, on_screen`. Classification (from `research/teams-detection-and-ax.md` section 2, all rows UNVERIFIED on current new Teams except the side-huddle skip list; the string tables live in `teams-adapter.json`):

```
area        = w*h
is_stub     = area < 10_000 || w < 200 || h < 200
is_toolbar  = layer > 0 && h <= 120 && w >= 200                                   // Teams' "You're presenting" bar (UNVERIFIED)
is_main     = layer == 0 && (title == "Microsoft Teams" || title startsWith one of main_prefixes)
is_chat_pop = layer == 0 && title matches /^[^,|]+, [^,|]+( \| Microsoft Teams)?$/
is_compact  = layer == 0 && !is_stub && area < 320*240*4 && title in compact_titles (UNVERIFIED; default ["Microsoft Teams Call in progress"])
is_call     = layer == 0 && !is_stub && !is_main && !is_chat_pop && !is_compact && (title ?? "") != ""
popout      = second and later is_call windows by area (largest is the call window)
meeting_name= title.strip_suffix(" | Microsoft Teams")
```

If titles are unavailable (`cgwindow_no_titles`), `call_window` is the largest layer-0 window with `w >= 320 && h >= 240` and `title: null`, `meeting_name: null` (same rule as the keyframes helper, so detection still works, only the title is missing). `sharing`: `"local"` when `presenting_toolbar != nil`, else `"none"`; `"unknown"` without titles.

#### 2.2.5 (c) AX tree: roster and active speaker

Setup per watched pid (and each helper pid; the first that yields an `AXWebArea` is `web_area_pid`): `AXUIElementCreateApplication(pid)`, `AXUIElementSetAttributeValue(app, "AXEnhancedUserInterface", true)`, `…("AXManualAccessibility", true)`, `AXUIElementSetMessagingTimeout(app, ax-timeout)`; wait 2 s; request `AXRole` on the windows to flip Chromium into basic mode; re-assert the two attributes before every walk. Walk from the call window's AX element (matched by `kCGWindowNumber` via `_AXUIElementGetWindow` when available, else by title/position) breadth-first, depth ≤ `ax-max-depth`, nodes ≤ `ax-max-nodes`, `AXVisibleChildren` when `AXChildren` > 64. The walk runs on a dedicated thread; the main run loop never blocks on AX.

Tile detection (adapter-driven): a node is a *tile* when `role ∈ tile_roles` (default `["AXMenuItem","AXGroup","AXButton"]`) and its label (first non-empty of `AXDescription`, `AXTitle`, descendant `AXStaticText.AXValue`, `AXHelp`) matches `^(?<name>.+?)(?<states>(, (muted|unmuted|speaking|not speaking|Context menu|pinned|spotlighted))*)$` with at least one state suffix OR the node sits under a container whose description contains one of `gallery_markers` (default `["Gallery","Participants","video"]`). The roster from the People pane: an `AXOutline`/`AXList` whose description contains `"Attendees"`/`"In this meeting"`, rows parsed with the same regex plus `, (Organizer|Presenter|Attendee)` role suffix. Self is excluded when the label contains `"(You)"` or matches `self_markers`.

Active speaker: `name` of the single tile with the `speaking` suffix; if several, the one whose label changed most recently; if none have the suffix and exactly one non-self tile is `unmuted` while all others are `muted`, that one with `confidence: "ax_single_unmuted"`; else `null`. Emitted on change, debounced 300 ms, at most 1 Hz.

Degradation: if a call window exists and 10 consecutive AX polls yield zero tiles and zero roster rows, emit `ax_status{available:false, reason}` once, back off the AX poll to every 10 s, and keep trying; emit `ax_status{available:true}` when tiles reappear.

#### 2.2.6 Polling intervals and CPU budget

| What | Interval | Condition |
| --- | --- | --- |
| NSWorkspace scan | 1 s | always (notifications fire immediately) |
| CGWindowList | 1 s | while any watched app runs; 3 s when no call window has been seen for 60 s |
| AX active speaker | 1 s | while a call window exists, AX on and available |
| AX roster | 5 s | same |
| heartbeat | 5 s | always |

Target: < 2 % of one core while a call is on (Hyprnote/side-huddle operate in this range).

#### 2.2.7 `teams-adapter.json`

```json
{ "version": "2026-10-31",
  "bundle_prefixes": ["com.microsoft.teams"],
  "owner_name_contains": ["teams"],
  "title_suffix": " | Microsoft Teams",
  "main_prefixes": ["Chat","Calendar","Activity","Calls","OneDrive","Teams NRC","Viva","Engage","Copilot","Apps"],
  "compact_titles": ["Microsoft Teams Call in progress"],
  "toolbar": { "min_layer": 1, "max_height": 120, "min_width": 200 },
  "call_window_min": { "w": 320, "h": 240 },
  "tile_roles": ["AXMenuItem","AXGroup","AXButton"],
  "state_suffixes": ["muted","unmuted","speaking","not speaking","Context menu","pinned","spotlighted"],
  "role_suffixes": ["Organizer","Presenter","Attendee"],
  "gallery_markers": ["Gallery","Participants","video"],
  "roster_markers": ["Attendees","In this meeting"],
  "self_markers": ["(You)"],
  "control_labels": { "leave": ["Hang up","Leave"], "mute": ["Mute microphone","Unmute microphone"] } }
```

A Teams UI change is a change to this file (shipped as a Tauri resource `resources/teams-adapter.json`, passed with `--adapter`), not a rebuild.

#### 2.2.8 What is UNVERIFIED, and how the app degrades

| Claim | If false | Degradation in the app |
| --- | --- | --- |
| Call window title is the meeting name with ` \| Microsoft Teams` suffix | `meeting_name` wrong/null | Title stays "Microsoft Teams"; user renames (UI-SPEC Voice-Memos-style title edit) |
| Main window titles start with the rail item | main misclassified as call | Only affects `title`; detection still needs the mic signal, so no false prompt; a wrong "call window present" only shortens the dwell from 10 s to 3 s |
| Compact-view title | compact classified as call | harmless (counts as "still in call") |
| Presenting toolbar layer/size | `sharing` never `local` | snapshots keep capturing the Teams window (shared content is inside it unless popped out); no display capture of a local share. Checklist M-7 |
| Chromium exposes tiles with `, speaking` suffix and updates live | no `active_speaker` | `speaker://active{available:false}`; segments get "Speaker N" from runs (1.5.4) then diarization clusters; rename popover with roster/recent suggestions |
| Roster readable from tiles/People pane | empty `roster` | `participants` derived from speakers only; suggestions fall back to recent names |
| Helper pid → outermost `.app` mapping via executable path | mic pid unattributed | detector uses the mic-only dwell (10 s) and `app: "teams"` only if a watched app is running at all; otherwise the call is still detected as `app: "teams"` when any Teams app runs and some external pid holds the mic (documented heuristic) |
| AX enablement attributes make Chromium build the tree | empty tree | same as no tiles; `ax_status{reason:"empty_tree"}`; UI shows the one-time "Speaker names from Teams aren't available right now" banner (Problem `ax_adapter`, raised post-meeting only) |

### 2.3 Observer events as seen by Rust

```rust
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ObserverEvent {
    Hello { version: String, ax_trusted: bool, screen_recording: bool, adapter_version: String },
    Apps { apps: Vec<ObservedApp> },
    Windows(ObservedWindows),
    Roster { source: String, participants: Vec<Participant>, count: u32, truncated: bool },
    ActiveSpeaker { name: Option<String>, confidence: String, available: bool },
    AxStatus { available: bool, reason: Option<String>, web_area_pid: Option<u32> },
    Error { code: String, message: Option<String> },
    Heartbeat { uptime_ms: u64 },
    #[serde(other)] Unknown,
}
#[derive(Debug, Clone, serde::Deserialize)] pub struct ObservedApp { pub bundle_id: String, pub pid: u32, pub name: String, pub helper_pids: Vec<u32>, pub launched_at: Option<i64> }
#[derive(Debug, Clone, serde::Deserialize)] pub struct ObservedWindows { pub owner_pid: u32, pub call_window: Option<WindowInfo>, pub main_window: Option<WindowInfo>, pub compact_window: Option<WindowInfo>, pub popout_windows: Vec<WindowInfo>, pub presenting_toolbar: Option<WindowInfo>, pub sharing: String, pub all: Vec<WindowInfo> }
#[derive(Debug, Clone, serde::Deserialize)] pub struct WindowInfo { pub id: u32, pub title: Option<String>, pub meeting_name: Option<String>, pub bounds: Bounds, pub layer: i32, pub on_screen: bool, pub class: Option<String> }
#[derive(Debug, Clone, Copy, serde::Deserialize)] pub struct Bounds { pub x: f64, pub y: f64, pub w: f64, pub h: f64 }
#[derive(Debug, Clone, serde::Deserialize)] pub struct Participant { pub name: String, pub muted: Option<bool>, pub speaking: Option<bool>, pub role: Option<String> }

pub struct MeetingObserverProtocol { pub bundle_prefixes: Vec<String>, pub self_pid: u32, pub ax: bool, pub adapter_path: Option<Utf8PathBuf> }
impl SidecarProtocol for MeetingObserverProtocol { const NAME: &'static str = SIDECAR_MEETING_OBSERVER; type Event = ObserverEvent; /* stdout Lines; readiness: Hello -> Ready; stdin Piped */ }
pub struct ObserverClient { /* supervisor + broadcast */ }
impl ObserverClient {
    pub fn start(paths: SidecarPaths, p: MeetingObserverProtocol) -> Self;
    pub fn subscribe(&self) -> tokio::sync::broadcast::Receiver<ObserverEvent>;
    pub fn latest(&self) -> ObserverSnapshot;   // last apps/windows/roster/active_speaker/ax_status, for late subscribers
    pub async fn set_ax(&self, on: bool) -> Result<()>;
    pub async fn stop(self) -> Result<()>;
}
```

---

## 3. Runtime data flows

Legend: `→` call/await, `⇒` event to the frontend (`events.rs`), `[F]` file write, `(fsm)` state change in section 4.

### 3.1 Launch

```
main() → app_lib::run()
  init_logging [F logs/meetings-tracker.<date>.log]
  tauri::Builder: single_instance (first) → deep_link → global_shortcut → autostart → opener → dialog → clipboard → nspanel → notification
  setup():
    AppPaths::discover → Settings::load_or_default → paths.with_storage_root(settings.storage_location) → ensure_dirs → purge tmp/
    Index::open_rw(db) → migrate (fsm: schema v0→v1)
    recovery::run (section 3.4)                                      ⇒ meeting://recovered per recovered meeting
    PermissionsService::new → first poll (persisted system_audio state) 
    SherpaServer::new (not started), ModelManager::new → status; if !orukeet_installed: Problem model_missing is NOT raised at launch; only at record time
    ModelManager::find_external                                       ⇒ models://found_external (if present and not installed)
    DetectionService::start: ObserverClient (ax = settings.read_speaker_names && accessibility), MicListenerShared; TeamsDetector::new (fsm: Idle)
    TrayController::build (Idle glyph); HudController::create (hidden panel); shortcuts.register; autostart.sync(settings.launch_at_login)
    windows: if !settings.onboarding_complete → create `onboarding`; else if !args.contains("--background") → show `main`
    if settings.engine == orukeet && orukeet_installed: spawn task → sherpa.ensure_ready() (pre-warm; errors logged only)   // UI-SPEC 2.11 "Model loading at launch (2–4 s)"
  RunEvent::Reopen → show main; RunEvent::ExitRequested while recording → NSAlert → stop(Quit) → wait Finishing → exit
```

### 3.2 Teams call: detected → prompt → recording → grace → finished → processing → ready

```
MicListenerShared: "MIC_START 4830"            → MicOwnership.apply → ExternalMicState{reliable:true, pids:[4830]}
ObserverClient: apps{teams2 pid 4812 helpers [4830,…]}; windows{call_window: "Weekly sync | Microsoft Teams"}
DetectionService: TeamsDetector.step(ExternalMic) → Candidate{since, confirmed: call_window present}       (fsm 4.2)
  tick 1 s … dwell reached (3 s confirmed / 10 s mic-only) → DetectorOutput::CallDetected{call_id, app: teams, title: "Weekly sync", participant_count: roster.count?, in_progress_at_launch}
  on_call policy (settings.on_call):
    Ask     → HudController.show(A, call) [20 s timer, hover pauses]      ⇒ call://detected{while_recording:false, can_record: screen_granted, blocked_reason?}  ⇒ hud://show{A}
              tray: Detected (accent dot)
    Always  → RecordingController.start(Teams{call}) → (below) ; HUD B for 4 s
    Never   → ⇒ call://detected; tray Detected; no HUD
  if !screen_granted → HUD A′ (no timer); PermissionsService change → A′ becomes A with timer reset
HUD "Record" / row Record / menu / ⌃⌥⌘R → hud_action{A, primary} → start_recording{call_id}
RecordingController.start:
  (fsm 4.3 Idle → Starting) started_at=now, t0=Instant::now(), id=MeetingId::new(started_at)
  [F meetings/<id>/meeting.json (title from call, app teams, streams unknown)] [F .recording.json state=recording] [F state/active.json]
  engine = Engine::ensure_ready() (already warm; if not installed → streams.names/system still start; Problem model_missing ⇒ problem://raised; transcription skipped)
  CaptureSession::start(cfg{snapshots if settings.snapshots_enabled && screen_granted; names if read_speaker_names && ax_trusted; mic if mic_granted; system_audio if screen_granted})
     → spawns macos-audio-tap (3 s readiness), ScreenFramesClient (ready), subscribes observer+mic listener, FakeMic/CpalMic
  engine.open(SourceStream{mic, source_start_ms}) ; engine.open(system) → two WS connections
  (fsm Starting → Recording)                                             ⇒ recording://started{meeting_id, started_at, app, call_id, streams}  ⇒ hud://show{B} (4 s)  tray Recording + timer
  ActivityMonitor.reset; AutoEndController.begin_session(reliable, external_mic_active, mic_active:false, system_active:false)
  index.upsert_meeting (so list_meetings shows it after finish; the live row is from get_recording_state)
Per 100 ms, per source:   CaptureEvent::Pcm → Gate → StreamHandle.push → WS binary f32 ; WavWriter16k.write ; LevelsMeter.push ; ActivityMonitor.record_chunk
Per 50 ms (if subscribed):                                              ⇒ recording://levels
Per server tick:          SherpaResult → SegmentAccumulator → Partial                                  ⇒ transcript://partial (≤10 Hz)
                                                             → Final TranscriptLine → SpeakerResolver → [F transcript.jsonl append+fsync] → index.append_segment  ⇒ transcript://segment
Observer active_speaker → SpeakerResolver timeline                                                     ⇒ speaker://active{name, available}
Observer windows.meeting_name first non-"Microsoft Teams" → MeetingStore.set_title(ax_window) [F meeting.json]  ⇒ meeting://updated
Observer roster → MeetingJson.roster (debounced 5 s) [F meeting.json]
Frames: FramesEvent::Frame → process_new_frame (thumb+phash) → FrameIndex.upsert [F frames/frames.json] → index.replace_frames  ⇒ frames://kept
Observer windows.sharing == local → ScreenFramesClient.set_presenting(On) / none → Off
Every 1 s: AudioTapClient.tick (watchdog) ; ActivityMonitor.tick → Activity → AutoEndController.handle_audio_activity ; AutoEndController.tick
Every 5 s: [F .recording.json heartbeat, last_segment_offset_ms, wav bytes]
Problems mid-call (section 3.6) ⇒ problem://raised ⇒ hud://show{D}

Teams leaves: MIC_STOP 4830 → ExternalMicState{external_active:false} → AutoEndController.handle_external_mic_state → (ownership mode, held ≥ 30 s)
  … system quiet 5 s → tick → StopReason::MicReleased → RecordingController.on_call_ended(call_id, reason)
  (fsm Recording → Grace{ends_at = now + 60 s}) [F .recording.json state=grace]                        ⇒ call://ended{call_id}  ⇒ recording://grace{meeting_id, ends_at}
  capture and transcription continue during grace (nothing stops)
  Keep Recording → keep() → (fsm Grace → Recording) AutoEndController.resume_after_keep                ⇒ recording://grace_cancelled
  Rejoin (MIC_START by Teams within grace) → detector Rejoined → on_call_rejoined → (fsm Grace → Recording)  ⇒ recording://grace_cancelled
  Grace elapses (or Stop) → stop(Grace|User):
    (fsm Grace → Finishing) ended_at=now [F .recording.json state=finishing]
    StreamHandle.finish() ×2 (Done, ≤10 s idle each, in parallel) → remaining Finals written; truncated flags noted
    CaptureSession.stop → tap SIGTERM/5 s, frames stdin close, mic stop ; WavWriter16k.finalize ×n
    [F meeting.json ended_at, duration_ms, streams, truncated] ; remove .recording.json ; clear state/active.json
    (fsm Finishing → Processing{finalising})                                                            ⇒ recording://finished{meeting_id, ended_at, duration_ms}  ⇒ meeting://processing{finalising}
    tray Processing (grey dot)
ProcessingRunner.run(id, from: Finalising):
  [F .processing.json stage=finalising]
  finalising: render transcript.md [F], index.replace_segments/frames, participants
  diarizing (if settings.diarize && diarizer.available() && system.wav has ≥ 10 s of audible audio): [F .processing.json stage=diarizing]  ⇒ meeting://processing{diarizing, progress}
     Diarizer.run(audio/system.wav) → clusters → cap_speaker_clusters(8) → merge_clusters → reconcile_ax_names → [F transcript.jsonl rewrite] [F meeting.json speakers, diarization]
                                                                                                        ⇒ meeting://speakers_updated{speakers, relabels}
     failure/timeout → Problem diarization_failed (banner only, dismissible) ; meeting.json diarization.status=failed
  indexing: [F transcript.md re-render] index.replace_segments, upsert_meeting, set_folder_bytes ; delete audio/*.wav unless keep_audio ; remove .processing.json
  (fsm Processing → Idle)                                                                               ⇒ meeting://ready{MeetingSummary}  ⇒ storage://changed  ⇒ hud://show{C} (8 s, unless main shows this meeting)  tray Idle
  RESUME_WINDOW: for 60 s after finished, a Rejoined for the same call_id (same meeting_name) → RecordingController.resume(id) (section 4.3)   ⇒ recording://resumed
```

### 3.3 Manual recording

```
"Record Now" / ⌃⌥⌘R idle / menu → start_recording{} → RecordingController.start(Manual)
  same as 3.2 from "RecordingController.start" with app: manual, title: null (UI shows "Recording"), call_id: None
  AutoEndController.begin_session(reliable, external_mic_active:false,…) → Fallback mode: stops after 60 s of silence on both channels, or 10 s after all meeting apps quit (if any was running)
  A Teams call detected while recording manual → detector emits CallDetected{while_recording:true} → RecordingController.adopt_call(call): app=teams, call_id, title from meeting_name  ⇒ meeting://updated ; NO prompt, NO HUD E (UI-SPEC 3 "Manual recording")
  (HUD E "New call while recording" is shown only when the current recording already has a *different* call_id)
```

### 3.4 Crash during recording and recovery at next launch

```
During recording the durable state is: meeting.json (start), transcript.jsonl (fsync per segment), frames/frames.json (atomic per frame), frames/*.jpg (helper writes directly),
audio/system.wav (header says 0 bytes; data flushed every 1 s), .recording.json (heartbeat 5 s), state/active.json.
Process dies (panic, kill -9, power loss). Sidecars: kill_on_drop + process_group → SIGKILL'd with us on panic; on power loss nothing survives anyway.
Next launch → recovery::run:
  items = scan_for_recovery(paths, index, pid_alive)
  for UnfinishedRecording{id, journal}:
     if journal.pid alive && pid != ours → log "another instance is recording", skip (single-instance makes this unreachable in practice)
     else:
       (lines, torn) = read_transcript ; if torn → drop the torn tail (it was never fsynced) ; notes += "recovered at launch; last segment at mm:ss"
       repair_wav_header(audio/system.wav) and mic.wav if present
       ended_at = max(journal.last_heartbeat, started_at + last_segment_end) ; duration_ms ; recovered = true ; truncated = true
       [F meeting.json] ; remove .recording.json ; clear state/active.json if it points here
       ProcessingRunner.run(id, from: Finalising) in the background (diarization still runs if the wav is ≥ 10 s)   ⇒ meeting://recovered{MeetingSummary{recovered:true, processing: finalising}} then ⇒ meeting://ready
  for UnfinishedProcessing{id, stage, attempt}: if attempt >= 3 → mark diarization failed, finish indexing only; else ProcessingRunner.run(id, from: stage) with attempt+1
  for Unindexed{id}: index.upsert from meeting.json + replace_segments/frames
  for Unreadable{id, reason}: index.upsert_meeting(unreadable=true) → UI shows "This meeting's files can't be read"
  for Orphan{id}: index.delete_meeting
Also: `tmp/` purged; any `.tmp-*` files inside meeting folders deleted (half-written atomic targets).
The UI row shows the "Recovered" chip (MeetingSummary.recovered); transcript is intact up to the last fsynced segment.
```

### 3.5 Permission revoked mid-call

```
Screen Recording revoked (user toggles it off in System Settings):
  macos-audio-tap: keeps running but delivers zeros?  (UNVERIFIED; on 14.x the tap usually dies with device_invalidated or goes silent)
  macos-screen-keyframes: next capture → error{permission_denied} (deduped)
  PermissionsService poll (2 s): screen false                                      ⇒ permission://changed{screen:false}
  RecordingController: streams.system=false, streams.snapshots=false ; tap stopped (if still alive) ; frames client stopped
     Problem screen_revoked raised (meeting_id)                                   ⇒ problem://raised  ⇒ hud://show{D "Screen Recording was turned off" / "Recording your microphone only."}  tray Problem (orange dot)
     mic + transcription of mic continue; AutoEndController: handle_external_mic_state(reliable: still true) — ownership mode still valid; but `systemActive` will stay false, so a MIC_STOP ends the call after 5 s as before
  Re-granted (poll sees true; macOS 14/15 may require relaunch for SCK: screen_needs_relaunch=true):
     if !needs_relaunch: resume_stream(System) → spawn tap again ; resume_stream(Snapshots) → spawn frames with the same --start-epoch-ms (offsets stay aligned) ; engine.open(system, source_start_ms = now offset)
        Problem cleared                                                           ⇒ problem://cleared{screen_revoked}  HUD D title → "Back to full recording" 3 s
     else: Problem stays with action "Relaunch" (relaunch refused while recording → the HUD body says "after this meeting")
Microphone revoked: cpal stream errors (PermissionDenied/DeviceGone) → streams.mic=false → Problem mic_revoked ("Microphone access is off…") ; system continues ; on re-grant resume_stream(Mic)
Accessibility revoked: observer emits ax_status{available:false, reason: not_trusted} → streams.names=false ⇒ speaker://active{available:false} ; no Problem during the call (UI-SPEC: no banner during recording); post-meeting nudge logic unchanged
```

### 3.6 Problem routing (all mid-recording faults)

| Trigger | Problem | Streams | Recording |
| --- | --- | --- | --- |
| Tap watchdog `recovering:false` (4th restart or Fatal) | `audio_tap` | system=false | continues |
| Frames client GaveUp | `frames_sidecar` | snapshots=false | continues |
| `free_bytes < 2 GB` (checked every 5 s) | `disk_low` | snapshots paused (frames client stopped; resumed if space returns above 2.5 GB) | continues |
| `free_bytes < 200 MB` | (Saved HUD title "Saved what fit") | — | `stop(DiskFull)` |
| Engine not installed at start | `model_missing` | transcription off; mic/system wavs still written if keep_audio; snapshots on | continues |
| Diarization failure | `diarization_failed` | — | post-processing only |
| Observer `ax_status{available:false}` during a call, then meeting ends with all speakers unnamed | `ax_adapter` (post-meeting, once per launch) | — | — |

---

## 4. State machines, timers and constants

Every FSM in this section is a pure Rust type with `fn step(&mut self, input) -> Vec<Output>` and an injected `Instant`/`DateTime` so tests never sleep. Timers are expressed as deadlines stored in the state and evaluated on `Tick`; the owning task drives `Tick` once per second (detector, recording controller, auto-end) or per 100 ms chunk (watchdog, gate). All constants live in one module per crate (`mt_capture::consts`, `mt_transcribe::consts`, `app_lib::consts`) and are re-exported from `mt_core::consts` where the frontend copy must match (UI-SPEC values marked ✔).

### 4.1 Constants table (single source of truth)

| Constant | Value | Where | Why |
| --- | --- | --- | --- |
| `DETECT_DWELL_CONFIRMED_MS` | 3 000 ✔ | mt-capture detector | Teams owns the mic **and** observer sees a call window → prompt after 3 s (UI-SPEC "~3 s") |
| `DETECT_DWELL_MIC_ONLY_MS` | 10 000 | detector | mic ownership without a visible call window (observer down / AX off) → 10 s (reference note) |
| `PROMPT_AUTO_DISMISS_MS` | 20 000 ✔ | detector + HUD | HUD A timer; after it the call is treated as Ignored-by-timeout (recordable later from tray) |
| `IGNORE_COOLDOWN_MS` | 600 000 | detector | "Not now": no re-prompt for this `call_id` until the episode ends or 10 min, whichever first |
| `CALL_END_CONFIRM_MS` | 5 000 | detector | mic released → wait 5 s (mute/unmute flicker, device switch) before `CallEnded` |
| `RESUME_WINDOW_MS` | 60 000 | controller + detector | same call episode re-detected within 60 s of finish → resume the meeting folder (`resumed_count += 1`) |
| `GRACE_MS` | 60 000 | controller | auto-end evidence → Grace with Keep Recording; `ends_at = now + 60 s` |
| `SILENCE_WINDOW_MS` | 60 000 | auto-end | verbatim port |
| `FAST_SILENCE_MS` | 10 000 | auto-end | after external mic released, silence confirms quickly |
| `OWNERSHIP_CONFIRM_MS` | 5 000 | auto-end | mic released for 5 s → `MicReleased` |
| `OWNERSHIP_MIN_ACTIVE_MS` | 30 000 | auto-end | ownership must have been held 30 s before release counts |
| `TICK_GAP_MS` | 5 000 | auto-end | sleep gap heuristic: a tick gap > 5 s resets quiet timers |
| `JOURNAL_HEARTBEAT_MS` | 5 000 | controller | `.recording.json` rewrite cadence |
| `LEVELS_HZ` | 20 ✔ | pipeline | `recording://levels` cadence (50 ms) |
| `ACTIVITY_MIC_RMS` / `ACTIVITY_SYSTEM_RMS` | 0.006 / 0.004 (f32 RMS) | ActivityMonitor | chunk counts as active |
| `ACTIVITY_MIC_TAIL_MS` / `ACTIVITY_SYSTEM_TAIL_MS` | 2 000 / 1 000 | ActivityMonitor | hangover before `active=false` |
| `AUDIBLE_RMS` | 0.0015 | TapWatchdog | distinguishes "tap running but silent" from "tap delivering audio" |
| `TAP_STALL_MS` | 6 000 | TapWatchdog | no PCM chunk for 6 s while tap claims started → restart |
| `TAP_GONE_QUIET_MS` | 180 000 | TapWatchdog | was audible, then 180 s of pure digital silence → one probing restart (device invalidated silently) |
| `TAP_MAX_RESTARTS` / `TAP_RESTART_WINDOW_MS` | 3 / 600 000 | TapWatchdog | 4th restart inside 10 min → `Interrupted{recovering:false}` → Problem `audio_tap` |
| `TAP_BACKOFF_MS` | `[0, 1 000, 3 000]` | TapWatchdog | delay before restart n (n = 1,2,3) |
| `TAP_READY_TIMEOUT_MS` | 15 000 | AudioTapProtocol | no `started` within 15 s → `ReadyTimeout` restart |
| `FRAMES_MAX_RESTARTS` / `FRAMES_RESTART_WINDOW_MS` | 3 / 30 000 | ScreenFramesClient | then `GaveUp` → Problem `frames_sidecar` |
| `FRAMES_READY_TIMEOUT_MS` | 20 000 | ScreenFramesProtocol | first `ready` line |
| `OBSERVER_MAX_RESTARTS` / window | 5 / 300 000 | ObserverClient | then observer off for this launch (names/title degrade; detection falls back to mic-only dwell) |
| `MIC_LISTENER_MAX_RESTARTS` / window | 5 / 300 000 | MicOwnership | then `reliable=false` forever this launch (auto-end `Fallback`) |
| `SHERPA_READY_TIMEOUT_MS` | 60 000 | SherpaServer | model load; first `Listening on` / TCP accept |
| `SHERPA_PORT_RANGE` | 6146..=6169 | SherpaServer | first loopback port nothing accepts on and that binds (not OpenWhispr's 6006..=6029) |
| `SHERPA_MAX_RESTARTS` / window | 2 / 600 000 | SherpaServer | then `EngineEvent::Unavailable` → Problem `model_missing` with the engine-crashed body variant (UI-SPEC has no separate code; `Problem::for_code` takes the variant from `ProblemSet::raise_variant`), affects transcription only |
| `WS_CONNECT_TIMEOUT_MS` | 5 000 | SherpaOnlineWs | per stream open |
| `FINISH_IDLE_TIMEOUT_MS` | 10 000 | SegmentAccumulator | after `Done` sent, no frame for 10 s → emit pending partial with `truncated=true` |
| `FINISH_HARD_TIMEOUT_MS` | 30 000 | StreamHandle | absolute cap on `finish()` |
| `GATE_RMS` / `GATE_HANGOVER_MS` | 0.001 / 800 | Gate | RMS gating before WS |
| `OFFLINE_CUT_SILENCE_MS` / `OFFLINE_SOFT_UTTERANCE_MS` + `OFFLINE_SOFT_CUT_SILENCE_MS` / `OFFLINE_MAX_UTTERANCE_MS` | 600 / 6 000 + 300 / 15 000 | SherpaOfflineWs | utterance segmentation for the fallback engine |
| `MAX_SPEAKER_COUNT` | 8 ✔ | merge_clusters | clusters beyond 8 by speech time fold into "Speaker 8" |
| `DIARIZE_THRESHOLD` / `MIN_ON` / `MIN_OFF` | 0.55 / 0.2 s / 0.5 s | Diarizer | sherpa-onnx-diarize args |
| `DIARIZE_TIMEOUT` | `max(60 min, 2 s × audio_s + 60 s)` | Diarizer | kill → `diarization_failed` |
| `DISK_LOW_BYTES` / `DISK_RESUME_BYTES` | 2 GiB / 2.5 GiB | controller | snapshots paused / resumed |
| `DISK_FULL_BYTES` | 200 MiB | controller | stop(DiskFull) |
| `DISK_CHECK_MS` | 5 000 | controller | statvfs on meetings dir |
| `PERMISSION_POLL_ACTIVE_MS` / `IDLE_MS` | 2 000 ✔ / 10 000 | permissions | windows visible or recording / otherwise |
| `HUD_A_MS` (Detected) | 20 000 ✔ | HUD | auto-dismiss = prompt timeout |
| `HUD_B_MS` (Started) | 4 000 ✔ | HUD | |
| `HUD_C_MS` (Saved) | 8 000 ✔ | HUD | |
| `HUD_D_MS` (Problem during recording) | none ✔ | HUD | stays until cleared or user dismisses |
| `HUD_E_MS` (New call while recording) | 20 000 ✔ | HUD | auto-dismiss = Keep recording |
| `HUD_A_PRIME_MS` (Blocked) | none ✔ | HUD | stays until dismissed or Screen Recording granted (then becomes A with the timer reset) |
| `HUD_D_CLEARED_MS` | 3 000 | HUD | "Back to full recording" after a Problem clears |
| `TRAY_TIMER_MS` | 1 000 ✔ | tray | `mm:ss` title |
| `SLEEP_GAP_DETECT_MS` | 10 000 | controller | monotonic gap between 1 s ticks > 10 s ⇒ treat as sleep |
| `THUMB_W × THUMB_H` | 192 × 120 | frames | letterboxed JPEG q80 |
| `RECENT_SEGMENTS_RING` | 50 | controller | `get_recording_state.recent` |
| `SPEAKER_SUGGESTIONS_MAX` | 6 | suggestions | per unnamed speaker |

### 4.2 `TeamsDetector`

Inputs arrive from three sources: `MicOwnership` (mic-listener), `ObserverClient` (apps/windows/ax), and the controller/HUD (user actions). The detector never spawns anything; it only classifies.

```
States
  Idle           no Teams mic ownership, or Teams not running
  Candidate      Teams holds the mic (external_active && pid ∈ teams pids). Fields: since, confirmed_at: Option<Instant>, call_id
  Detected       prompt is (or should be) showing. Fields: call_id, prompt_shown_at, title, participant_count
  Ignored        user said "Not now" or prompt timed out. Fields: call_id, until (now + IGNORE_COOLDOWN_MS)
  InCall         recording is attached to this call_id (any mode). Fields: call_id, mic_lost_at: Option<Instant>
  Cooldown       episode over; keeps call_id for RESUME_WINDOW_MS so a quick rejoin maps to the same meeting. Fields: call_id, until

Derived predicates (re-evaluated on every input)
  teams_running   = apps contains bundle_id starting with any bundle_prefix (main app, not helpers)
  teams_has_mic   = mic.reliable && mic.pids ∩ teams_pids ≠ ∅        (aggregate mode: teams_running && mic.external_active)
  call_window     = windows.call_window.is_some()                      (observer; None when observer unavailable)
  episode_evidence= teams_has_mic || call_window                      (either keeps an episode alive)

Transitions
  Idle       --teams_has_mic-------------------------------------> Candidate{since=now, call_id=CallId::new()}
  Idle       --call_window && !teams_has_mic-----------------------> Idle   (window alone never starts; pre-join lobby has a window but no mic)
  Candidate  --!teams_has_mic------------------------------------> Idle   (released before dwell; no output)
  Candidate  --Tick: call_window && now-since >= DWELL_CONFIRMED--> Detected   out: CallDetected{call_id, app:"teams", title: windows.meeting_name|title, participant_count, detected_at}
  Candidate  --Tick: !call_window && now-since >= DWELL_MIC_ONLY--> Detected   out: CallDetected{title: None}
  Candidate  --Settings.on_call == Always (checked by controller)--> the controller calls start() immediately on CallDetected; detector still goes Detected → InCall via RecordingStarted
  Detected   --RecordingStarted{call_id==this}--------------------> InCall
  Detected   --UserIgnored(call_id)-------------------------------> Ignored{until=now+IGNORE_COOLDOWN}   out: CallIgnored
  Detected   --PromptTimedOut (Tick ≥ prompt_shown_at+PROMPT_AUTO_DISMISS)--> Ignored{until=now+IGNORE_COOLDOWN}   out: CallIgnored (HUD already hid itself)
  Detected   --!episode_evidence for CALL_END_CONFIRM_MS----------> Cooldown{until=now+RESUME_WINDOW}   out: CallEnded
  Detected   --Windows(title changed)-----------------------------> Detected   out: CallTitleUpdated
  Ignored    --!episode_evidence for CALL_END_CONFIRM_MS----------> Idle   (episode over; cooldown lifted because the next mic grab is a new call)
  Ignored    --Tick ≥ until && episode_evidence-------------------> Candidate{since=now, same call_id}   (re-prompt after 10 min of the same long call)
  Ignored    --RecordingStarted{call_id}--------------------------> InCall   (user hit Record from tray/shortcut while ignored)
  InCall     --Windows(title changed)-----------------------------> InCall   out: CallTitleUpdated   (controller updates meeting.title if title_source != user)
  InCall     --!episode_evidence: set mic_lost_at=now if None-----> InCall
  InCall     --Tick: mic_lost_at && now-mic_lost_at >= CALL_END_CONFIRM--> Cooldown{until=now+RESUME_WINDOW}   out: CallEnded{call_id}
  InCall     --episode_evidence returns before confirm------------> InCall{mic_lost_at=None}
  InCall     --RecordingEnded (user stopped / finished)-----------> Cooldown{until=now+RESUME_WINDOW} if episode_evidence else Idle
  Cooldown   --teams_has_mic (same episode)-----------------------> InCall if controller.snapshot().status ∈ {grace, processing, ready-within-window}   out: Rejoined{call_id}
                                                                   Candidate{since=now, NEW call_id} otherwise (controller declined the resume)
  Cooldown   --Tick ≥ until---------------------------------------> Idle
  any        --SleepGap-------------------------------------------> re-evaluate predicates from scratch on next input; timers (dwell, confirm) restart from now; Ignored.until and Cooldown.until are left as-is (wall-clock semantics)
  any        --Apps: !teams_running-------------------------------> if InCall: CallEnded immediately (process exit, no confirm wait, reason ProcessExit); else Idle

Notes
  * CallId is minted at Candidate entry and kept through Ignored/InCall/Cooldown, so "Not now" suppression, the HUD, meeting.json.call_id and the resume logic all agree on one id.
  * `CallDetected.title` comes from the observer's `meeting_name` (AX title tile) falling back to the cleaned window title; None when unknown. Title updates after start flow through CallTitleUpdated.
  * `participant_count` is roster.len() when the roster is available, else None.
  * The detector does not know about Settings.on_call; the controller does: Ask → show HUD A; Always → start(); Never → log only (tray still shows "Teams call detected — Record").
```

Unit tests (section 7.2): one test per arrow above, plus "mute/unmute flicker does not end a call" (mic lost for 2 s), "pre-join lobby never prompts", "second meeting in the same Teams process gets a new call_id after Cooldown expires".

### 4.3 Recording FSM (`RecordingController`)

```
States                                  ipc::RecordingState.status
  Idle                                   idle
  Starting{args}                         idle (events fire at Recording entry)
  Recording{m}                           recording
  Grace{m, ends_at, reason}              grace
  Finishing{m, cause}                    finishing
  Processing{m, stage}                   processing   stage ∈ finalising | diarizing | indexing
  (Ready is not a controller state: after Processing the controller is Idle; "resume" looks at index.last_meeting + RESUME_WINDOW)
  Test{...}                              recording (meeting_id "test", never journaled or indexed, 15 s cap)

Per-meeting context m: meeting_id, dir, app, call_id, started_at, start_epoch_ms, writer, wavs, frame_index, speaker_table, resolver, capture: CaptureSession, streams: {mic, system, snapshots, names}, engine streams, auto_end, journal, resumed_count

Transitions
  Idle       --start(args)-------------------------------------> Starting
     Starting: 1 mint MeetingId (or reuse within resume) ; 2 mkdir -p dir/{frames,thumbs,audio} ; 3 write meeting.json (ended_at=null) ; 4 write .recording.json + state/active.json ;
               5 engine.ensure_ready() (bounded 60 s; failure ⇒ Problem model_missing (engine-crashed variant when the model is present but the server failed), continue without transcription) ;
               6 CaptureSession::start(cfg) (tap, mic, frames; each failure ⇒ stream=false + Problem, never fatal unless BOTH mic and system fail: then Error::Capture → back to Idle with HUD "Couldn't start recording") ;
               7 auto_end.begin_session(BeginArgs from current MicOwnership/Activity) ; 8 emit recording://started ; HUD B ; tray recording ; detector.RecordingStarted
  Starting   --ok--------------------------------------------------> Recording
  Starting   --fatal------------------------------------------------> Idle (journal removed, folder deleted if empty)
  Recording  --stop(User|Switch|Quit|DiskFull|Fatal)----------------> Finishing{cause}
  Recording  --on_call_ended(call_id==m.call_id, reason)------------> Grace{ends_at=now+GRACE_MS, reason}   emit recording://grace{meeting_id, ends_at} ; NO HUD (UI-SPEC row 7: live row + menu bar status block show the countdown) ; detector stays InCall→Cooldown
  Recording  --on_call_ended(other call_id)-------------------------> Recording (ignored, logged)
  Recording  --auto_end → Some(StopReason) (ownership/silence)------> Grace (same as above; reason = StopReason)          [manual recordings: auto_end runs only in Fallback mode and only if a Teams call was adopted]
  Recording  --Tick: disk < DISK_FULL----------------------------------> Finishing{DiskFull}  (HUD C title "Saved what fit")
  Recording  --Tick: journal heartbeat every 5 s ; disk check every 5 s ; levels 20 Hz from pipeline ; tray mm:ss
  Recording  --adopt_call(call) (manual → Teams call detected)---------> Recording{app=teams, call_id, title if none}  emit meeting://updated
  Recording  --CallTitleUpdated---------------------------------------> Recording (title_source != user ⇒ update title; emit meeting://updated)
  Recording  --on_sleep_wake(slept)-----------------------------------> if detector still has episode_evidence: Recording (streams re-primed: tap restart, frames restart, engine streams re-opened with source_start_ms=now) else Grace{reason: Silence}
  Grace      --keep()--------------------------------------------------> Recording   auto_end.resume_after_keep(now) ; emit recording://grace_cancelled{meeting_id} (UI-SPEC 10.5; no new recording://started) ; HUD hides
  Grace      --on_call_rejoined(call_id)--------------------------------> Recording   (same as keep, plus `notes += "rejoined"`)
  Grace      --Tick ≥ ends_at-------------------------------------------> Finishing{Grace}
  Grace      --stop(User)-----------------------------------------------> Finishing{User}  (Stop in the live row / RecordingPill / tray / shortcut)
  Grace      --stop(Quit)-----------------------------------------------> Finishing{Quit}
  Finishing  (always completes; never blocks on sidecars longer than FINISH_HARD_TIMEOUT)
     1 capture.stop(): tap CloseStdin → wait exit 2 s → SIGTERM ; frames stdin "stop\n" + EOF → wait 3 s (last frame flush) → SIGTERM ; mic stop
     2 engines: for each source stream finish() (Done, wait ≤10 s idle/30 s hard) → final segments appended (truncated flag) → system wav / mic wav headers finalised
     3 meeting.json: ended_at, duration_ms, streams, frame_count, truncated ; journal.state=finishing
     4 emit recording://finished{meeting_id, ended_at, duration_ms} ; tray processing (grey dot) ; detector.RecordingEnded   (HUD C comes later, at meeting://ready)
  Finishing  --done-----------------------------------------------------> Processing{finalising}   write .processing.json{stage:finalising, attempt:1} ; remove .recording.json ; clear active.json
  Processing{finalising}: render transcript.md ; delete audio/mic.wav unless keep_audio ; compute folder_bytes            → Processing{diarizing}   emit meeting://processing{stage, progress:null}
  Processing{diarizing}:  if settings.diarization && streams.system && system.wav duration ≥ 20 s && diarization model present:
                             Diarizer::run(system.wav) (blocking task, timeout) → merge_clusters → reconcile_ax_names → rewrite_transcript → speaker_table → emit meeting://speakers_updated{speakers, relabels} ; progress from the diarizer stderr → meeting://processing{progress} ≤ 2 Hz
                          else diarization.status = skipped (reason recorded in notes)
                          failure/timeout ⇒ Problem diarization_failed (action rerun_diarization), status failed; continue                                → Processing{indexing}
  Processing{indexing}:   Index.upsert_meeting + replace_segments + replace_frames ; delete audio/system.wav unless keep_audio ; remove .processing.json ; emit meeting://ready{meeting_id, ...MeetingSummary} ; storage://changed ; HUD C for 8 s unless `main` is visible and showing this meeting
  Processing  --done-------------------------------------------------------> Idle   (get_recording_state now reports idle; no event beyond meeting://ready) ; tray idle (or problem) ; suggestions computed lazily on get_meeting
  Processing  --start(args) requested-------------------------------------> queued: Processing continues in its task; the new recording starts immediately in a fresh context (Processing is not a controller state that blocks Starting; `status` reports the NEW recording). Max one background processing job per meeting; further meetings queue FIFO.
  Idle/Processing --on_call_rejoined(call_id) with index.last.call_id==call_id && now - last.ended_at < RESUME_WINDOW && !last.user_renamed_or_deleted
                                                                           -> Starting{resume of last meeting} (emits recording://resumed{meeting_id} instead of recording://started): reopen folder, TranscriptWriter::open appends, offsets continue from (now - original start_epoch_ms) (gap is real wall time) ; resumed_count += 1 ; frames helper restarted with the ORIGINAL --start-epoch-ms ; meeting.json.ended_at=null ; .recording.json rewritten ; any background Processing for this meeting is cancelled at its next stage boundary and re-run after the resumed recording finishes
  Idle       --start(Test)------------------------------------------------> Test: mic only, no tap/frames/journal/index; 10 s cap (UI-SPEC) or stop(); emits the normal transcript://partial|segment events with meeting_id "test", then test://done{segments}; folder in tmp/, deleted after
  any        --stop(Quit) during app exit---------------------------------> Finishing (steps 1–4) is awaited by the Tauri `ExitRequested` handler for ≤ 15 s; Processing runs synchronously for finalising only (transcript.md), diarizing/indexing are deferred to next launch via .processing.json (RecoveryItem::UnfinishedProcessing)

Stop-cause → recording://finished.reason mapping: User→"user", Switch→"user", Grace→the StopReason kebab-case (mic-released|silence|process-exit), DiskFull→"disk_full", Quit→"quit", Fatal(s)→"error".
```

### 4.4 Auto-end transition table (port of `meetingAutoEndController.js`)

Session fields: `mode`, `external_mic_active`, `external_mic_active_since`, `mic_active`, `system_active`, `quiet_since`, `fast_arm_at`, `ownership_quiet_since`, `stopped`, `last_seen_at`. `quiet := !mic_active && !system_active`.

| # | Event | Pre-condition | Effect | Returns |
| --- | --- | --- | --- | --- |
| 1 | `begin_session{reliable, ext, mic, sys}` | — | mode = reliable ? Ownership : Fallback; ext fields set; `external_mic_active_since = ext ? now : None`; `quiet_since = quiet ? now : None`; others None; stopped=false; last_seen_at=now | None |
| 2 | `handle_external_mic_state{reliable:false}` | mode==Ownership | mode=Fallback; ownership_quiet_since=None | None |
| 3 | `handle_external_mic_state{reliable:true, active:true}` | — | mode=Ownership (upgrade allowed); external_mic_active=true; since = since ?? now; ownership_quiet_since=None; fast_arm_at=None | None |
| 4 | `handle_external_mic_state{reliable:true, active:false}` | mode==Ownership && was active && now-since ≥ OWNERSHIP_MIN_ACTIVE | external_mic_active=false; ownership_quiet_since=now; fast_arm_at = now | None (confirm in tick) |
| 5 | same as 4 | was active && now-since < OWNERSHIP_MIN_ACTIVE | external_mic_active=false; since=None (short grab, probably a device test); no timers | None |
| 6 | `handle_audio_activity{mic,sys}` | — | update; if quiet && quiet_since None → quiet_since=now; if !quiet → quiet_since=None, fast_arm_at=None (audio resumed after release ⇒ someone is still talking; keep going) | None |
| 7 | `handle_meeting_process_exit` | !stopped | stopped=true | `Some(ProcessExit)` |
| 8 | `tick` | now - last_seen_at > TICK_GAP (sleep) | quiet_since = quiet ? now : None; ownership_quiet_since = ownership_quiet_since.map(\|_\| now); fast_arm_at=None; last_seen_at=now | None |
| 9 | `tick` | mode==Ownership && ownership_quiet_since && now-oqs ≥ OWNERSHIP_CONFIRM && !external_mic_active | stopped=true | `Some(MicReleased)` |
| 10 | `tick` | fast_arm_at && quiet_since && now-quiet_since ≥ FAST_SILENCE | stopped=true | `Some(Silence)` |
| 11 | `tick` | mode==Fallback && quiet_since && now-quiet_since ≥ SILENCE_WINDOW | stopped=true | `Some(Silence)` |
| 12 | `tick` | mode==Ownership && external_mic_active | quiet timers ignored (someone owns the mic ⇒ in call even if silent) | None |
| 13 | any after stopped | stopped | no-op | None |
| 14 | `resume_after_keep` | — | stopped=false; quiet_since=now; ownership_quiet_since=None; fast_arm_at=None; if mode==Ownership && !external_mic_active → mode=Fallback | — |
| 15 | `end_session` | — | session=None | — |

Row 9 is the normal Teams hang-up path (`mic-released` within ~5 s). Row 11 is the "left the call but Teams kept the mic" and the manual-recording path (60 s of silence). Row 14 guarantees that after Keep Recording a silent room still ends after a further 60 s, not immediately.

### 4.5 Tap watchdog (`TapWatchdog`, per `AudioTapClient`)

```
Fields: generation, started: bool, last_chunk_at, last_audible_at, ever_audible, restarts: VecDeque<Instant>, restart_in_flight, interrupted: bool
Inputs:  Started | Chunk{rms} | Error{code, fatal} | Exited | Tick(now)

Started            → started=true; last_chunk_at=now; if interrupted → out Resumed (clears Problem audio_tap if raised with recovering:true) ; restart_in_flight=false
Chunk{rms}         → last_chunk_at=now; if rms ≥ AUDIBLE_RMS → last_audible_at=now, ever_audible=true
Error{fatal:true}  → out Interrupted{reason: code, recovering:false}  (permission_denied, unsupported_os)  ⇒ Problem audio_tap (or screen_revoked when code==permission_denied), no restart
Error{fatal:false} → logged; wait for Exited or stall
Exited             → request_restart(reason: Exited)
Tick: started && now-last_chunk_at ≥ TAP_STALL_MS            → request_restart("no_audio_delivered")
Tick: ever_audible && now-last_audible_at ≥ TAP_GONE_QUIET_MS → request_restart("device_invalidated")  (once per 180 s window; ever_audible reset so it fires at most once per quiet period)
Tick: !started && now-spawned_at ≥ TAP_READY_TIMEOUT_MS      → request_restart(ReadyTimeout)

request_restart(reason):
   prune restarts older than TAP_RESTART_WINDOW_MS
   if restarts.len() >= TAP_MAX_RESTARTS → out Interrupted{reason, recovering:false} ; stop supervising ; (Problem audio_tap; streams.system=false; system wav keeps header-correct)
   else n=restarts.len(); restarts.push(now); out Interrupted{reason, recovering:true} (first time only; HUD D "System audio hiccup" is NOT shown for recovering restarts, only logged + streams.system=false until Started)
        ; schedule respawn after TAP_BACKOFF_MS[n] with a new generation; chunks from old generations are dropped
```

Gaps in system audio are not padded in `system.wav` (segments carry wall offsets from the meeting clock, so transcript timing stays correct; wav duration may be shorter than the meeting). `meeting.json.notes` records each interruption.

### 4.6 Transcription stream lifecycle (`SherpaOnlineWs::open` → `StreamHandle`)

```
Connecting  --ws connected ≤ 5 s----------> Streaming        else Err(Engine::Connect) ⇒ stream absent; Problem model_missing (engine-crashed variant) if server also down
Streaming   --push(pcm)-------------------> Gate; send f32 LE binary; stream_time_offset_ms += sent_ms
Streaming   --recv text {text, segment, tokens, timestamps, start?}--> SegmentAccumulator::on_result: same segment ⇒ Partial (latest wins; replaces previous partial text) ; segment advanced ⇒ previous segment Final(TranscriptLine{offset = source_start_ms + mapped start, truncated:false})
Streaming   --recv "Done"/"Done!"---------> only after finish(): Finished
Streaming   --ws closed / error----------> Reconnecting: one reconnect attempt per stream (≤ 5 s); on success the accumulator keeps its state and current segment number is bumped (server restarts numbering at 0 → mapped via base offset); on failure ⇒ EngineEvent::StreamLost{source}; pipeline continues writing wav; a later ensure_ready re-opens the stream
finish()    --send text "Done"-----------> Finishing: await final results until FINISH_IDLE_TIMEOUT (10 s since last frame) or FINISH_HARD_TIMEOUT (30 s)
Finishing   --"Done" received------------> Finished{truncated:false}: pending partial (if any) emitted as Final
Finishing   --idle/hard timeout----------> Finished{truncated:true}: pending partial emitted as Final with truncated=true; meeting.truncated=true
```

Server-side (`SherpaServer`): `ensure_ready` is idempotent and serialised with a mutex; `Supervisor` readiness = first `Listening`/`Started` log line **or** successful TCP connect to the port (whichever first, polled every 250 ms); restart budget 2 / 10 min; after budget `EngineEvent::Unavailable` and `engines.json.last_failure` is written so the next launch tries the offline server first if the online one failed twice in a row.

### 4.7 Sidecar supervisor contract (all protocols)

```
Spawning   --spawn ok------------------> WaitingReady{deadline = now + ready_timeout}
Spawning   --spawn error (ENOENT, EACCES)--> Fatal{SpawnFailed}  (no restart: a missing binary never comes back)   ⇒ Problem per client table (section 3.6)
WaitingReady --Readiness::Ready--------> Running   out: Ready
WaitingReady --Readiness::Fatal(msg)---> Fatal{msg} (no restart)
WaitingReady --deadline----------------> Exiting{ReadyTimeout} → kill → budget check
Running    --line/bytes----------------> out: Event(E) (protocol.parse)
Running    --child exited--------------> budget check: within policy ⇒ Restarting{after=backoff[n]} out: Restarting{n, reason} ; else Fatal{BudgetExhausted} out: GaveUp
Running    --stop()--------------------> Stopping: StopStrategy (CloseStdin{wait} → SIGTERM{wait} → SIGKILL) ; out: Stopped{code}
Restarting --after elapsed-------------> Spawning (generation += 1)
any        --drop----------------------> kill_on_drop + process group kill (sidecars that spawn children, e.g. sherpa, are started in their own process group)
```

Budget = `restarts_in_window < max_restarts` with `window` sliding; `backoff` indexed by the restart ordinal within the window, last value repeated. Tests in section 7.3 verify every arrow with `mt-fakes` binaries.

### 4.8 HUD and prompt timers (Tauri side)

Variants are exactly UI-SPEC 2.7: `detected` (A), `blocked` (A′), `recording` (B), `saved` (C), `problem` (D), `newCall` (E). Grace has **no** HUD (UI-SPEC: "countdown HUD never adopted"); it is shown in the live row, the RecordingPill and the menu bar status block.

| Variant | Shown on | Hides on | Timer | Buttons → command |
| --- | --- | --- | --- | --- |
| A `detected` | `call://detected` && on_call==Ask && can_record | Record / Not now / timer / `call://ended` | 20 s (hover pauses) then `detector.PromptTimedOut` | Record → `start_recording{call_id}`; Not now → `ignore_call{call_id}` |
| A′ `blocked` | `call://detected` && !screen granted | ✕ / `call://ended` / permission granted (→ A, timer reset) | none | Open System Settings → `open_privacy_pane{screen}` |
| B `recording` | `recording://started` (incl. Always-record path) | timer / Stop | 4 s | Stop → `stop_recording` |
| C `saved` | `meeting://ready` unless `main` shows that meeting | timer / Open | 8 s | Open → `show_main_window{meeting_id}` |
| D `problem` | `problem://raised` while recording (and the main window is not frontmost, UI-SPEC 2.12) | `problem://cleared` (+3 s "Back to full recording") / ✕ | none | action.command |
| E `newCall` | `call://detected{while_recording:true}` with a different `call_id` than the live meeting | Switch / Keep recording / timer / `call://ended` | 20 s (= Keep recording) | Switch → `switch_recording{call_id}`; Keep recording → hide (the new call stays in detector state `Ignored` until it ends) |

Only one HUD is visible at a time; priority D > E > A′ > A > C > B (a higher-priority event replaces the current HUD; a lower one is dropped, except C which is queued and shown after D/E hide). Position: 12 px below the menu bar, 12 px from the right edge of the display containing the Teams call window (else the main display), re-evaluated at each show. The HUD is never key; clicks do not activate the app. `hud://hide` is emitted on every hide so the page can run its exit animation; the panel is ordered out 200 ms later.

### 4.9 Degradation ladder

| Lost component | Detection | Recording | Transcript | Names | Snapshots |
| --- | --- | --- | --- | --- | --- |
| mic-listener (budget) | observer-only: Candidate requires call_window; dwell 3 s; call end = window gone 5 s | auto-end Fallback (60 s silence) | — | — | — |
| observer (budget / AX untrusted) | mic-only dwell 10 s, no title | auto-end Ownership still works | — | speakers = diarization clusters; post-meeting rename UI; `ax_adapter` nudge once/launch | display capture instead of window capture (`PresentingMode::Auto` → display) |
| both | none (manual + shortcut only) | — | — | — | — |
| audio tap (budget/perm) | — | mic-only | mic-only | — | continues (SCK perm shared: if perm revoked, frames die too → `screen_revoked`) |
| frames helper | — | — | — | — | off; Problem `frames_sidecar` |
| sherpa online | — | wavs still written | offline engine if present else none; Problem `model_missing` (engine-crashed variant when models are present) | diarization still runs on system.wav | — |
| diarization | — | — | — | all system segments "Speaker 1" (s1), rename UI | — |
| SQLite index corrupt | — | — | folders are truth; `index.sqlite` deleted and rebuilt at launch (RecoveryItem::Unindexed for all) | — | — |

---

## 5. On-disk formats

All JSON is written by `serde_json::to_vec_pretty` through `store::atomic::atomic_write` (write `<name>.tmp-<pid>-<rand>`, fsync file, rename, fsync directory). Readers use `#[serde(default)]` on every optional field and ignore unknown fields (no `deny_unknown_fields` anywhere), so a newer app can read older folders and an older `meetings-mcp` can read newer ones. Timestamps are RFC 3339 UTC with millisecond precision. Offsets are integer milliseconds from `started_at` of the **first** start of the meeting (resumes continue the same clock).

### 5.1 `meeting.json` (schema_version 1)

```json
{
  "schema_version": 1,
  "id": "2026-10-31T14-02-11Z-k7m2qz",
  "title": "Q4 planning sync",
  "title_source": "ax_window",
  "app": "teams",
  "started_at": "2026-10-31T14:02:11.412Z",
  "ended_at": "2026-10-31T14:47:03.009Z",
  "duration_ms": 2691597,
  "call_id": "call-0192f3a0-7c1e-7b6a-9f0e-1a2b3c4d5e6f",
  "speakers": [
    { "key": "me", "name": "Me",            "source": "mic",         "colour_index": 0, "cluster": null,         "ax_name": null },
    { "key": "s1", "name": "Priya Natarajan","source": "ax",          "colour_index": 1, "cluster": "speaker_00", "ax_name": "Priya Natarajan" },
    { "key": "s2", "name": null,            "source": "diarization", "colour_index": 2, "cluster": "speaker_01", "ax_name": null },
    { "key": "s3", "name": "Tom Reilly",    "source": "user",        "colour_index": 3, "cluster": "speaker_02", "ax_name": "Tom R. (Guest)" }
  ],
  "participants": ["Priya Natarajan", "Tom Reilly", "Speaker 1", "Me"],
  "roster": ["Priya Natarajan", "Tom R. (Guest)", "Mihir Shilpi"],
  "streams": { "mic": true, "system": true, "snapshots": true, "names": true },
  "frame_count": 37,
  "recovered": false,
  "truncated": false,
  "engine": "orukeet",
  "engine_mode": "online_ws",
  "diarization": { "status": "done", "clusters": 3, "ran_at": "2026-10-31T14:48:40.100Z", "elapsed_ms": 61230 },
  "resumed_count": 0,
  "notes": ["tap restart #1 at 00:12:40 (no_audio_delivered), recovered in 1.1 s"]
}
```

Field rules:

- `title`: `null` until the observer provides one or the user renames; `title_source` ∈ `none | ax_window | user`; once `user`, observer updates are ignored. The UI shows `null` as "Untitled meeting" (UI-SPEC 2.1) — the backend never writes that string.
- `speakers`: every key that appears in `transcript.jsonl` must have a record; `me` always exists. `cluster` links a key to the diarizer's label so re-running diarization can keep user names (`reconcile` matches by cluster overlap ≥ 0.6, then by name).
- `participants`: derived on every save by `SpeakerTable::participants` — named speakers first by speech time desc, then unnamed "Speaker N" by speech time, then roster-only names (silent attendees) alphabetical, then "Me". Capped at 40; the index stores this list.
- `streams`: "ever delivered at least one chunk/frame/name" flags; drive the UI's provenance footer.
- `duration_ms` while recording = `now - started_at`, refreshed with the journal heartbeat so a crashed meeting has an approximate duration before recovery.
- `engine` ∈ `orukeet | none`; `engine_mode` records which server produced the text.
- `diarization.status` ∈ `none` (never attempted), `done`, `failed`, `skipped` (reason in `notes`: `"diarization skipped: system audio < 20 s"`, `"… disabled in settings"`, `"… model missing"`).

### 5.2 `transcript.jsonl` — one `TranscriptLine` per line

```json
{"id":"s-000123","offset_ms":1234500,"duration_ms":4120,"source":"system","speaker_key":"s1","speaker":"Priya Natarajan","speaker_source":"ax","text":"Let's move the launch to the second week of November.","words":[{"t":"Let's","start_ms":1234500,"end_ms":1234780},{"t":"move","start_ms":1234780,"end_ms":1234960}],"engine":"orukeet/online_ws","truncated":false}
{"id":"m-000017","offset_ms":1239100,"duration_ms":2210,"source":"mic","speaker_key":"me","speaker":"Me","speaker_source":"mic","text":"Works for me, I'll update the plan.","words":[],"engine":"orukeet/online_ws","truncated":false}
```

Rules:

- `id` is `<m|s>-<6-digit ordinal per source>`; ordinals never reuse within a meeting (resume continues from the last ordinal found in the file).
- One JSON object per line, `\n` terminated, UTF-8, no pretty printing; `fsync` after every append. A torn final line (crash) is dropped by `read_jsonl_tolerant` and reported as `torn_tail=true` (recovery logs it; nothing else).
- The file is **append-only during recording**. Diarization and speaker rename rewrite it atomically (`rewrite_transcript`) with lines sorted by `(offset_ms, source)`; `speaker` is refreshed to the current display name on rewrite.
- `words` may be empty (engine gave no timestamps); when present `start_ms`/`end_ms` are meeting offsets, not stream-relative.
- `speaker_source` is the source of the **key assignment** for this line (`ax` = resolver, `diarization` = cluster merge, `user` = rename moved it, `mic` = own microphone). The frontend only uses `speaker_key` + the `speakers` table.
- `ipc::Segment` is `TranscriptLine` minus `speaker/speaker_source/words/engine/truncated`, plus `is_final: true` (serialised `"final"`).

### 5.3 `frames/frames.json` (version 2)

```json
{
  "version": 2,
  "meeting_id": "2026-10-31T14-02-11Z-k7m2qz",
  "start_epoch_ms": 1793282531412,
  "hash_alg": "thumb64x36-delta24",
  "frames": [
    { "offset_ms": 0,       "file": "frame-000000000.jpg", "thumb": "thumbs/frame-000000000.jpg", "source": "teams_window", "reason": "first",
      "change_score": null, "width": 1728, "height": 1117, "window_title": "Q4 planning sync | Microsoft Teams", "app": "Microsoft Teams", "phash": "qsPwwcHJyMg=" },
    { "offset_ms": 61230,   "file": "frame-000061230.jpg", "thumb": "thumbs/frame-000061230.jpg", "source": "teams_window", "reason": "change",
      "change_score": 0.21, "width": 1728, "height": 1117, "window_title": "Q4 planning sync | Microsoft Teams", "app": "Microsoft Teams", "phash": "qsPwwcHJyMk=" },
    { "offset_ms": 902010,  "file": "frame-000902010.jpg", "thumb": "thumbs/frame-000902010.jpg", "source": "display", "reason": "source_switch",
      "change_score": null, "width": 2560, "height": 1440, "window_title": null, "app": null, "phash": "AAD///8AAAA=" }
  ]
}
```

Rules: `frames` sorted by `offset_ms` ascending, unique; `file`/`thumb` are relative to `frames/`; `offset_ms = helper_epoch_ms - start_epoch_ms` (the helper is started with `--start-epoch-ms = start_epoch_ms` so names match); `ipc::Frame.index` = position in this array; `reason` ∈ `first | source_switch | manual | change | heartbeat` (heartbeat = `--heartbeat-ms` 300 000 forced frame so a static slide deck still has one frame per 5 min); `source` ∈ `teams_window | display`. A frame listed here whose `.jpg` is missing is dropped at load with a warning (`FrameIndex::load` validates existence).

### 5.4 `transcript.md`

```markdown
# Q4 planning sync

- **When:** 2026-10-31 14:02 – 14:47 UTC (44 min 51 s)
- **App:** Microsoft Teams
- **Participants:** Priya Natarajan, Tom Reilly, Speaker 1, Me
- **Snapshots:** 37 · **Transcript:** 412 segments · **Speaker names:** Teams roster + voice clustering
- **Folder:** `~/Library/Application Support/MeetingsTracker/meetings/2026-10-31T14-02-11Z-k7m2qz`

## Transcript

![00:00](frames/frame-000000000.jpg)

**[00:00] Me** — Morning everyone, let's get started.

**[00:14] Priya Natarajan** — Thanks. First item is the launch date. We're tracking three blockers…

![01:01](frames/frame-000061230.jpg)

**[01:02] Priya Natarajan** — This slide has the dependency chart.

**[01:30] Speaker 1** — The vendor contract is still with legal.

**[20:34] Tom Reilly** — I can take the legal follow-up. _(partial — transcription cut off)_
```

Rendering rules (`render_transcript_md`, deterministic, pure):

1. Header: `# <title>` (`Untitled meeting` when null). Metadata list: `When` as `YYYY-MM-DD HH:MM – HH:MM UTC (<h> h <m> min <s> s)` (hours omitted when 0; `(recording)` instead of end time while live); `App`: `Microsoft Teams | Manual recording`; `Participants` = `meeting.participants`; `Snapshots`/`Transcript` counts; `Speaker names` provenance: `Teams roster` / `voice clustering` / `Teams roster + voice clustering` / `none`; `Folder` absolute path; `Recovered after crash` and `Resumed N time(s)` lines when applicable; `Truncated` line when `meeting.truncated`.
2. `## Transcript`, then groups: consecutive lines with equal `(speaker_key, source)` and inter-line gap `< 15 000 ms` are joined with a space into one paragraph; group timestamp = first line's `offset_ms` as `[mm:ss]` or `[h:mm:ss]`.
3. Before a group, if `frames.frame_at(group.offset_ms)` differs from the frame emitted for the previous group (by `offset_ms`), emit `![<mm:ss of the frame>](frames/<file>)` on its own line (only when `inline_frames`). Frames whose offset falls after the last group are appended at the end under `## Later snapshots`.
4. A group containing any `truncated=true` line ends with ` _(partial — transcription cut off)_`.
5. Speaker display name: `SpeakerTable::display_name`; text is Markdown-escaped for `*_[]<>` only at line starts and for `]` `)` inside link text; no other transformation (no capitalisation fixes).
6. Trailing newline; LF line endings; file rewritten atomically at finish and after every relabel/rename.

`copy_transcript(for_claude=true)` renders the same with `inline_frames=false` and prefixes a one-line context header `Meeting "<title>" (<date>, <duration>) — transcript follows.`; `for_claude=false` omits the metadata list.

### 5.5 `settings.json` and `ui-state.json`

```json
{
  "schema_version": 1,
  "on_call": "ask",
  "record_shortcut": "Control+Alt+Super+R",
  "show_menu_bar_timer": true,
  "launch_at_login": true,
  "snapshots_enabled": true,
  "snapshot_interval_s": 5,
  "snapshot_sensitivity": 3,
  "read_speaker_names": true,
  "diarize": true,
  "engine": "orukeet",
  "keep_audio": false,
  "storage_location": "/Users/mihir/Library/Application Support/MeetingsTracker",
  "onboarding_complete": true,
  "accessibility_nudge_dismissed": false
}
```

Exactly the fields and defaults of UI-SPEC 10.4 (`SettingsFile { schema_version, #[serde(flatten)] settings }`). `engine: "whisper"` is accepted and stored but v1 has no whisper engine: `EngineKind::Whisper` resolves to the same Orukeet engines with a logged warning (the Settings UI greys the option; UI-SPEC keeps the enum). `storage_location` is the meetings root (`<storage_location>/meetings`, `<storage_location>/meetings.sqlite`); changing it moves nothing — the old root keeps its meetings and the index is rebuilt from the new root (UI-SPEC Storage pane explains this). Unknown fields are preserved on save (`#[serde(flatten)] extra: serde_json::Map`). A bad file is moved to `settings.json.bad-<unix_ts>` and defaults are used; a Problem is not raised (logged; onboarding is not re-shown because `onboarding_complete` is also mirrored in `ui-state.json`).

`ui-state.json` is frontend-owned opaque JSON (`{"sidebar_scope":"week","last_meeting":"…","splitter":0.32,"onboarding_done":true}`), read/written by `get_ui_state`/`set_ui_state`, size-capped at 64 KiB, atomically written, never validated by the backend beyond "is a JSON object".

### 5.6 SQLite index (`meetings.sqlite`, schema version 1)

`PRAGMA journal_mode=WAL; synchronous=NORMAL; foreign_keys=ON; busy_timeout=5000; user_version=1`.

```sql
CREATE TABLE IF NOT EXISTS schema_version (version INTEGER NOT NULL);

CREATE TABLE IF NOT EXISTS meetings (
  id              TEXT PRIMARY KEY,                  -- MeetingId
  folder          TEXT NOT NULL,                     -- absolute path at index time
  title           TEXT,                              -- NULL when untitled
  title_source    TEXT NOT NULL DEFAULT 'none',
  app             TEXT NOT NULL,                     -- teams | manual
  call_id         TEXT,
  started_at      TEXT NOT NULL,                     -- RFC3339 UTC
  started_at_unix INTEGER NOT NULL,                  -- seconds; for scope filters
  ended_at        TEXT,
  duration_ms     INTEGER NOT NULL DEFAULT 0,
  participants    TEXT NOT NULL DEFAULT '[]',        -- JSON array, display order
  frame_count     INTEGER NOT NULL DEFAULT 0,
  segment_count   INTEGER NOT NULL DEFAULT 0,
  recovered       INTEGER NOT NULL DEFAULT 0,
  truncated       INTEGER NOT NULL DEFAULT 0,
  unreadable      INTEGER NOT NULL DEFAULT 0,        -- meeting.json could not be parsed
  processing      TEXT,                              -- finalising | diarizing | indexing | NULL
  folder_bytes    INTEGER NOT NULL DEFAULT 0,
  indexed_mtime   INTEGER NOT NULL DEFAULT 0,        -- max mtime (ns) of meeting.json/transcript.jsonl/frames.json at index time
  speakers_json   TEXT NOT NULL DEFAULT '[]'         -- SpeakerRecord[] for get_meeting without touching the folder
);
CREATE INDEX IF NOT EXISTS meetings_started ON meetings(started_at_unix DESC);

CREATE TABLE IF NOT EXISTS segments (
  meeting_id   TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  seg_id       TEXT NOT NULL,                        -- "s-000123"
  offset_ms    INTEGER NOT NULL,
  duration_ms  INTEGER NOT NULL,
  source       TEXT NOT NULL,                        -- mic | system
  speaker_key  TEXT NOT NULL,
  speaker_name TEXT NOT NULL,                        -- display name at index time (rename ⇒ replace_segments)
  text         TEXT NOT NULL,
  PRIMARY KEY (meeting_id, seg_id)
);
CREATE INDEX IF NOT EXISTS segments_meeting_offset ON segments(meeting_id, offset_ms);

-- external-content FTS over segments (rowid of segments is the content rowid)
CREATE VIRTUAL TABLE IF NOT EXISTS segments_fts USING fts5(
  text, speaker_name UNINDEXED, meeting_id UNINDEXED,
  content='segments', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS segments_ai AFTER INSERT ON segments BEGIN
  INSERT INTO segments_fts(rowid, text, speaker_name, meeting_id) VALUES (new.rowid, new.text, new.speaker_name, new.meeting_id);
END;
CREATE TRIGGER IF NOT EXISTS segments_ad AFTER DELETE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, speaker_name, meeting_id) VALUES ('delete', old.rowid, old.text, old.speaker_name, old.meeting_id);
END;
CREATE TRIGGER IF NOT EXISTS segments_au AFTER UPDATE ON segments BEGIN
  INSERT INTO segments_fts(segments_fts, rowid, text, speaker_name, meeting_id) VALUES ('delete', old.rowid, old.text, old.speaker_name, old.meeting_id);
  INSERT INTO segments_fts(rowid, text, speaker_name, meeting_id) VALUES (new.rowid, new.text, new.speaker_name, new.meeting_id);
END;

CREATE TABLE IF NOT EXISTS frames (
  meeting_id   TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
  idx          INTEGER NOT NULL,                     -- position in frames.json
  offset_ms    INTEGER NOT NULL,
  file         TEXT NOT NULL,
  window_title TEXT,
  PRIMARY KEY (meeting_id, idx)
);
CREATE VIRTUAL TABLE IF NOT EXISTS frames_fts USING fts5(
  window_title, meeting_id UNINDEXED, content='frames', content_rowid='rowid', tokenize='unicode61 remove_diacritics 2'
);
CREATE TRIGGER IF NOT EXISTS frames_ai AFTER INSERT ON frames BEGIN
  INSERT INTO frames_fts(rowid, window_title, meeting_id) VALUES (new.rowid, new.window_title, new.meeting_id); END;
CREATE TRIGGER IF NOT EXISTS frames_ad AFTER DELETE ON frames BEGIN
  INSERT INTO frames_fts(frames_fts, rowid, window_title, meeting_id) VALUES ('delete', old.rowid, old.window_title, old.meeting_id); END;

-- meetings_fts is a contentless-delete table fed explicitly (title + participants text), rowid = meetings.rowid
CREATE VIRTUAL TABLE IF NOT EXISTS meetings_fts USING fts5(
  title, participants, meeting_id UNINDEXED, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2'
);
```

Write paths (all in one transaction each): `upsert_meeting` = `INSERT … ON CONFLICT(id) DO UPDATE` + delete/insert its `meetings_fts` row (participants joined by `", "`); `replace_segments` = `DELETE FROM segments WHERE meeting_id=?` then batch insert (triggers maintain FTS); `append_segment` = single insert (live path; `segment_count += 1`); `replace_frames` likewise. `delete_meeting` = `DELETE FROM meetings` (cascades) + `meetings_fts` delete. Live search during recording works because `append_segment` runs on every final segment (throttled: batched every 1 s). The index is **never** the source of truth: `rebuild()` drops all rows and re-walks `meetings/`.

Scope filters (`SidebarScope`): `today` = `started_at_unix >= local_midnight(now)`, `week` = `>= local_midnight(now) - 6 days`, `all` = everything; `processing` rows (`processing IS NOT NULL`) are always included and surface in the "Processing" section regardless of scope; `unreadable` rows are included with `unreadable=true`.

### 5.7 Journals and state files

`.recording.json` (inside the meeting folder):

```json
{ "schema_version": 1, "meeting_id": "2026-10-31T14-02-11Z-k7m2qz", "pid": 48213, "started_at": "2026-10-31T14:02:11.412Z",
  "app": "teams", "call_id": "call-0192f3a0-7c1e-7b6a-9f0e-1a2b3c4d5e6f", "state": "recording",
  "last_heartbeat": "2026-10-31T14:30:05.000Z", "last_segment_offset_ms": 1672900,
  "system_wav_bytes": 53532800, "mic_wav_bytes": 0, "streams": { "mic": true, "system": true, "snapshots": true, "names": false } }
```

`state/active.json`: `{ "meeting_id": "…", "pid": 48213, "started_at": "…" }` — a pointer so recovery does not need to scan every folder first (it still scans, as a fallback, when the pointer is stale or missing).

`.processing.json`: `{ "stage": "diarizing", "started_at": "…", "attempt": 1 }` — `attempt ≥ 3` ⇒ recovery skips that stage, marks it failed in `meeting.json.notes`, and continues with the next stage (so a diarizer that crashes the app can never block indexing).

`state/permissions.json`: `{ "system_audio": "granted", "checked_at": "…", "screen_needs_relaunch": false }`.

`state/engines.json` (section 6.4):

```json
{ "probed_at": "2026-10-31T13:58:00.000Z", "app_version": "0.1.0",
  "online_ws":  { "present": true, "model_ok": true, "started_ms": 8120, "last_failure": null },
  "offline_ws": { "present": true, "model_ok": true, "started_ms": 6400, "last_failure": null },
  "diarize":    { "present": true, "model_ok": true, "last_failure": null },
  "onnxruntime": { "path": "…/Contents/MacOS/libonnxruntime.dylib", "version": "1.28.2" } }
```

### 5.8 Recovery decision table (acts on `scan_for_recovery`)

| Found | Condition | Action |
| --- | --- | --- |
| `.recording.json` | pid alive and ≠ ours | another instance is recording (should be impossible with single-instance; log, skip) |
| `.recording.json` | pid dead / == ours | `repair_wav_header(audio/*.wav)`; `meeting.json.ended_at = last_heartbeat`, `recovered=true`, `notes += "recovered at launch …"`; remove journal; run Processing from `finalising` (transcript.md from whatever is in jsonl, diarization on repaired wav if ≥ 20 s, index) |
| `.processing.json` | any | re-run from `stage`, `attempt += 1` |
| folder, no index row | — | index it (`Unindexed`) |
| folder, `indexed_mtime` older than files | — | re-index |
| folder, `meeting.json` unparseable | — | `upsert_meeting(unreadable=true)` with title from folder name; UI shows the row greyed with "Can't read this meeting" |
| index row, no folder | — | delete row |
| `.tmp-*` files anywhere | older than 1 h | delete |

---

## 6. Sidecar and model resolution, bundling

### 6.1 Resolution order (`mt_core::paths::SidecarPaths::discover`)

```
1. $MT_SIDECAR_DIR                          tests and CI: directory containing binaries named exactly `<name>` (no target suffix); mt-fakes puts its bins here
2. <exe_dir>                                bundled app: `Meetings Tracker.app/Contents/MacOS/` — Tauri copies every `externalBin` there as `<name>` (suffix stripped)
3. <repo>/apps/desktop/binaries/            `cargo tauri dev` / `cargo run`: files are named `<name>-aarch64-apple-darwin`; `host_suffix` = "-aarch64-apple-darwin" on macOS arm64, "" elsewhere
   <repo> is found by walking up from exe_dir until a directory containing `Cargo.toml` with `[workspace]` (max 6 levels); failing that, `$CARGO_MANIFEST_DIR/../../apps/desktop/binaries` at compile time via option_env!
```

`SidecarPaths::resolve(name) -> Result<Utf8PathBuf>` tries `<dir>/<name>` then `<dir>/<name><host_suffix>`, requires the file to be executable (chmod 0o755 is applied if the owner bit is missing and the dir is writable), and on macOS checks the Mach-O header (`0xfeedfacf`, cputype `0x0100000c` arm64; a fat binary is accepted if it has an arm64 slice) — a mismatch is `Error::Settings("sidecar <name> is not arm64")` and surfaces as a startup Problem (`model_missing` variant text "Helper binaries are missing or built for the wrong architecture") rather than a crash. `resolve_all()` is called once at launch and its result is logged as one line per sidecar (`found`/`missing`), which is the first thing to look at in a bug report.

`libonnxruntime.dylib` is **not** resolved by Rust: the three sherpa executables find it through `@loader_path`/`@executable_path` (same directory) or `DYLD_LIBRARY_PATH`. The supervisor sets `DYLD_LIBRARY_PATH=<sidecar dir>` on sherpa processes only (not on the Swift helpers), so both layouts (dev `binaries/` with suffixed executables and the bundle's `Contents/MacOS/`) work with the dylib placed in the same directory as the executables. In dev the file is `apps/desktop/binaries/libonnxruntime.dylib` (plus `libonnxruntime.1.28.2.dylib`, with the unversioned name a symlink to the versioned one when `scripts/fetch-sherpa.sh` detects that layout, exactly as OpenWhispr's download script does).

### 6.2 Exact argv per sidecar

All paths absolute; `CWD` = the sidecar directory; `stdin`/`stdout`/`stderr` modes as the protocol states (section 1.2). Environment is inherited minus `DYLD_*` (then re-added for sherpa as above) plus `MT_MEETING_ID` for log attribution.

| Sidecar | argv (after the binary) | stdin | stdout | stderr |
| --- | --- | --- | --- | --- |
| `macos-audio-tap` | `--sample-rate 16000 --chunk-ms 100` | null | PCM16 LE mono (3200 B / chunk) | JSON lines |
| `macos-mic-listener` | *(none)* | null | text lines (`CAPABILITY …`, `MIC_START <pid>`, `MIC_STOP <pid>`, `MIC_ACTIVE`, `MIC_INACTIVE`) | free text (logged) |
| `macos-screen-keyframes` | `--output-dir <meeting>/frames --start-epoch-ms <start_epoch_ms> --interval-ms <interval_s*1000> --settle-ms <min(1500, interval_ms)> --heartbeat-ms 300000 --threshold <sensitivity map> --max-long-edge 1920 --bundle-id com.microsoft.teams2,com.microsoft.teams --exclude-bundle-id com.mihirshilpi.meetingstracker` (presenting mode is not a flag: the Rust client writes `presenting on|off|auto` on stdin following the observer's `presenting_toolbar`/`sharing` — section 1.2.5) | piped: `presenting on|off|auto\n`, `snapshot\n`, then EOF (= stop) | nothing (never written) | NDJSON events |
| `macos-meeting-observer` | `--bundle-prefixes com.microsoft.teams --self-pid <our pid> --apps-interval-ms 1000 --windows-interval-ms 1000 --ax-interval-ms 1000 --roster-interval-ms 5000 --ax <on|off per settings.read_speaker_names> --adapter <dir>/teams-adapter.json` | piped (`ax on\n`, `ax off\n`, `dump\n`; EOF = quit) | NDJSON events | free text (logged) |
| `sherpa-onnx-online-ws` | `--tokens=<orukeet>/tokens.txt --encoder=<orukeet>/encoder.int8.onnx --decoder=<orukeet>/decoder.int8.onnx --joiner=<orukeet>/joiner.int8.onnx --port=<port> --num-threads=<N> --num-work-threads=2 --loop-interval-ms=2 --end-tail-padding=0.6 --warm-up=0 --max-batch-size=4 --enable-endpoint=true --rule1-min-trailing-silence=2.4 --rule2-min-trailing-silence=1.2 --rule3-min-utterance-length=20` | null | log (free text, scanned for readiness) | log |
| `sherpa-onnx-ws` (offline fallback) | `--tokens=… --encoder=… --decoder=… --joiner=… --model-type=nemo_transducer --port=<port> --num-threads=<N> --num-work-threads=3 --max-batch-size=2` | null | log | log |
| `sherpa-onnx-diarize` | `--segmentation.pyannote-model=<models>/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx --embedding.model=<models>/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx --clustering.num-clusters=-1 --clustering.cluster-threshold=0.55 --min-duration-on=0.2 --min-duration-off=0.5 --num-threads=<N> <meeting>/audio/system.wav` | null | `start -- end speaker_NN` lines | progress / log |
| `meetings-mcp` (not a sidecar; launched by Claude) | `[--root <storage_root>] [--check]` | MCP stdio | MCP stdio | tracing (also file log) |

Flags marked in `research/sherpa-onnx.md` as upstream defaults (`--enable-endpoint`, rule1/rule2/rule3) are passed explicitly so a future sherpa upgrade cannot silently change endpointing; `--rule3-min-utterance-length=20` caps a segment at 20 s of continuous speech, which keeps "latest wins" partials bounded. `--model-type=nemo_transducer` is UNVERIFIED for Orukeet on the offline server (checklist M-1); if the offline server rejects it, the flag is dropped by `SherpaServerProtocol::offline_args` and the probe records the working combination in `engines.json`.

### 6.3 Tauri bundling (`apps/desktop/src-tauri/tauri.conf.json` additions)

```jsonc
{
  "productName": "Meetings Tracker",
  "identifier": "com.mihirshilpi.meetingstracker",
  "app": {
    "windows": [
      { "label": "main", "title": "Meetings Tracker", "width": 1180, "height": 760, "minWidth": 900, "minHeight": 600,
        "visible": false, "titleBarStyle": "Overlay", "hiddenTitle": true, "trafficLightPosition": { "x": 16, "y": 18 } }
    ],
    "macOSPrivateApi": true,                  // needed for transparent/vibrancy windows (HUD, sidebar material)
    "security": { "csp": "default-src 'self'; img-src 'self' asset: http://asset.localhost data:; style-src 'self' 'unsafe-inline'; connect-src ipc: http://ipc.localhost",
                  "assetProtocol": { "enable": true, "scope": ["$APPDATA/**", "$HOME/Library/Application Support/MeetingsTracker/**"] } }
  },
  "bundle": {
    "active": true,
    "targets": ["app", "dmg"],
    "macOS": {
      "minimumSystemVersion": "14.2",
      "entitlements": "entitlements.plist",
      "hardenedRuntime": true,
      "signingIdentity": null,                 // set in CI via APPLE_SIGNING_IDENTITY
      "files": {
        "../MacOS/libonnxruntime.dylib": "../binaries/libonnxruntime.dylib",
        "../MacOS/libonnxruntime.1.28.2.dylib": "../binaries/libonnxruntime.1.28.2.dylib",
        "../MacOS/teams-adapter.json": "../../../native/meeting-observer/teams-adapter.json"
      },
      "infoPlist": "Info.plist"
    },
    "externalBin": [
      "../binaries/macos-audio-tap",
      "../binaries/macos-mic-listener",
      "../binaries/macos-screen-keyframes",
      "../binaries/macos-meeting-observer",
      "../binaries/sherpa-onnx-online-ws",
      "../binaries/sherpa-onnx-ws",
      "../binaries/sherpa-onnx-diarize",
      "../../../target/release/meetings-mcp"   // copied by scripts/build-native.sh to binaries/meetings-mcp-aarch64-apple-darwin; see note
    ],
    "resources": { "../../../native/meeting-observer/teams-adapter.json": "teams-adapter.json" }
  },
  "plugins": {
    "deep-link": { "desktop": { "schemes": ["meetingstracker"] } }
  }
}
```

Notes: `externalBin` entries are without the target suffix; Tauri appends `-aarch64-apple-darwin` when looking up the file and strips it when copying to `Contents/MacOS/`. `meetings-mcp` is built by cargo, then `scripts/build-native.sh` copies `target/<profile>/meetings-mcp` to `apps/desktop/binaries/meetings-mcp-aarch64-apple-darwin` so it ships beside the app (`Contents/MacOS/meetings-mcp`), which is the path the Settings "Claude" pane shows and the `get_mcp_config` command returns for the user to paste into `~/Library/Application Support/Claude/claude_desktop_config.json` (and that the `--check` command verifies). The dylib goes to `Contents/MacOS/` (not `Resources/`) through `bundle.macOS.files` so dyld finds it beside the sherpa executables without an rpath patch; `teams-adapter.json` is copied to both `MacOS/` (what the observer reads via `--adapter`) and `Resources/` (what `tauri::path` resolves for the "Report issue" bundle dump).

`Info.plist` (merged by Tauri):

```xml
<key>NSMicrophoneUsageDescription</key><string>Meetings Tracker records your side of a meeting from the microphone.</string>
<key>NSAudioCaptureUsageDescription</key><string>Meetings Tracker captures the other participants' audio from Microsoft Teams.</string>
<key>NSAccessibilityUsageDescription</key><string>Meetings Tracker reads participant names and the meeting title from the Microsoft Teams window.</string>
<key>LSUIElement</key><false/>
<key>LSMinimumSystemVersion</key><string>14.2</string>
<key>NSSupportsAutomaticTermination</key><false/>
<key>NSSupportsSuddenTermination</key><false/>
```

`entitlements.plist`: `com.apple.security.device.audio-input` true, `com.apple.security.cs.allow-unsigned-executable-memory` false, `com.apple.security.cs.disable-library-validation` **true** (sherpa executables load a dylib signed with a different identity in dev; in release both are signed by the same identity and this can be set false), no App Sandbox (process taps, SCK window capture and AX all require unsandboxed), `com.apple.security.automation.apple-events` false. The same entitlements are applied to every `externalBin` by Tauri's signing step; `scripts/build-native.sh` ad-hoc signs (`codesign --force --sign -`) everything in `binaries/` for dev, because 1.13.x upstream sherpa binaries ship with an invalid arm64 signature and dyld kills unsigned loads.

Capabilities (`capabilities/default.json`): windows `main`, `settings`, `onboarding`, `hud`; permissions `core:default`, `core:window:allow-set-focus`, `core:window:allow-show`, `core:window:allow-hide`, `core:window:allow-start-dragging`, `opener:allow-open-path` scoped to `$HOME/Library/Application Support/MeetingsTracker/**` and `$HOME/Library/Logs/MeetingsTracker/**`, `opener:allow-open-url` for `x-apple.systempreferences:*` and `https://*`, `global-shortcut:default`, `autostart:default`, `deep-link:default`, `os:default`, `shell:allow-open` **not** granted (sidecars are spawned by Rust, never by the webview), `nspanel:default`. The frontend never spawns processes or reads files directly: everything goes through the `invoke` commands in section 1.5.2.

### 6.4 Models: discovery, linking, capability probe

Layout under `<support_dir>/models/` (section 1.1.4 `ModelPaths`):

```
models/
  orukeet-v0.1.0/            tokens.txt  encoder.int8.onnx  decoder.int8.onnx  joiner.int8.onnx   (+ optional bpe.model, config.json; ignored)
  diarization/
    sherpa-onnx-pyannote-segmentation-3-0/model.onnx
    3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx
    silero_vad.onnx                                                                              (not used in v1; copied if present)
  .models.json               { "orukeet": {"source": "symlink"|"copy", "from": "<path>", "linked_at": "...", "bytes": N}, "diarization": {...} }
```

Discovery (`ModelManager::discover_external`) looks, in order, at: `$MT_MODELS_FROM` (tests), `~/.cache/openwhispr/parakeet-models/orukeet-v0.1.0/` (Orukeet) and `~/.cache/openwhispr/diarization-models/` (diarization), then `/Applications/OpenWhispr.app/Contents/Resources/bin/diarization-models/`, then `/Users/mihirshilpi/Documents/GitHub/dev-agent-workspace/openwhispr/resources/bin/diarization-models/` (the development checkout named in `reference/packaging-and-binaries.md`), accepting a directory only if all required files exist and have non-zero size. The result is shown by onboarding as "Found speech models from OpenWhispr (1.1 GB) — Link / Copy / Download later" (UI-SPEC onboarding step 3).

Linking (`ModelManager::install(set, mode, progress)`): `Symlink` creates `models/orukeet-v0.1.0 -> <external dir>` (directory symlink; fast, zero bytes; breaks if OpenWhispr's cache is cleared, which the capability probe detects at next launch and reports as `model_missing` with action "Open Settings → Transcription"); `Copy` copies file by file into `models/.tmp-<rand>/` with progress events (`models://progress {done_bytes, total_bytes, file}`), fsyncs, then renames into place. Download is **out of scope for v1** (UI shows the two k2-fsa / Hugging Face URLs from `reference/packaging-and-binaries.md` and a "Choose folder…" picker instead); the `ModelManager::download` signature exists but returns `Error::Settings("download not available in this version")`.

Capability probe (`ModelManager::probe_capabilities`, run at launch in the background and after any model change; result → `state/engines.json`, section 5.7): for each of online/offline servers, `present` = sidecar resolves, `model_ok` = all model files exist and `tokens.txt` has ≥ 100 lines; if both are true and the previous probe is older than 7 days or the app version changed, the server is actually started once with the real argv on a free port and must reach readiness within 60 s (`started_ms` recorded; failure → `last_failure` with the stderr tail). `diarize.model_ok` = both model files exist and are ≥ 1 MiB. `onnxruntime.version` is read with `otool -L` on the sherpa binary when available (dev only) or from the `.sherpa-onnx-darwin-arm64.json` marker that `scripts/fetch-sherpa.sh` writes beside the binaries. The engine actually used for a meeting is: online if `online_ws.present && model_ok && last_failure == null`, else offline under the same rule, else none (`Problem model_missing`).

### 6.5 `scripts/` (owned by WP7)

| Script | Does |
| --- | --- |
| `scripts/build-native.sh` | `swiftc -O` each `native/*/*.swift` with the framework lines from `reference/packaging-and-binaries.md` §6 plus `-framework AppKit -framework ApplicationServices -framework CoreGraphics` for the observer, `-target arm64-apple-macos14.2`, output to `apps/desktop/binaries/<name>-aarch64-apple-darwin`; copies `target/<profile>/meetings-mcp`; `codesign --force --sign "${MT_SIGN_IDENTITY:--}"` everything; prints a table of sizes and `otool -L` for sherpa |
| `scripts/fetch-sherpa.sh` | downloads `sherpa-onnx-v1.13.8-osx-universal2-shared-no-tts.tar.bz2`, extracts the three executables, renames to `sherpa-onnx-{online-ws,ws,diarize}-aarch64-apple-darwin`, `lipo -thin arm64`, downloads `onnxruntime-osx-arm64-1.28.2.tgz`, verifies sha256 from `scripts/checksums.txt`, puts `libonnxruntime.1.28.2.dylib` + symlink beside them, writes `.sherpa-onnx-darwin-arm64.json`, ad-hoc signs |
| `scripts/dev-check.sh` | runs `resolve_all` via `cargo run -p app --bin mt-doctor` (a tiny binary in the Tauri crate: prints sidecar/model/permission status as JSON; also what the Settings "Diagnostics" button runs) |
| `scripts/ci-linux.sh` | `cargo fmt --check && cargo clippy --workspace --all-targets -D warnings && cargo test --workspace` with `MT_SIDECAR_DIR` pointing at the built `mt-fakes` bins |
| `scripts/ci-macos.sh` | the above plus `cargo tauri build --debug`, then `scripts/smoke-macos.sh` (launches the app with `MT_SMOKE=1`, which records 10 s from the fake mic and exits 0 if a meeting folder is produced) |

---

## 7. Testing strategy

Principle: every crate's `cargo test` passes on Linux with no macOS APIs, no network and no model files. macOS behaviour is exercised through fake sidecars that speak the exact byte protocols of the real ones, and through a short on-Mac checklist for the things only hardware can prove.

### 7.1 `mt-fakes` (workspace member `crates/mt-capture/tests/fakes`)

A test-support crate (`publish = false`, `[[bin]]` per fake) whose binaries are named **exactly** like the sidecars so `SidecarPaths::discover` with `MT_SIDECAR_DIR=<target>/debug/` finds them. Each fake is driven by a *scenario*: either CLI flags or a JSON script file named by `MT_FAKE_SCRIPT` (per-binary: `MT_FAKE_SCRIPT_AUDIO_TAP`, …). Scenarios are deterministic and time-scaled by `MT_FAKE_TIME_SCALE` (default 1.0; tests use 0.05 so a "60 s" scenario runs in 3 s).

| Fake binary | Protocol reproduced | Scenario knobs |
| --- | --- | --- |
| `macos-audio-tap` | JSON lines on stderr (`started`, `error{code,fatal}`, `stopped`), PCM16 on stdout at `--sample-rate/--chunk-ms` | `--source sine:440 \| wav:<path> \| silence \| script`; script steps: `start_after_ms`, `emit_chunks{n, rms}`, `stall_ms`, `error{code, fatal}`, `exit{code}`, `ignore_sigterm` |
| `macos-mic-listener` | `CAPABILITY PID\|AGGREGATE`, `MIC_START <pid>`, `MIC_STOP <pid>`, `MIC_ACTIVE/INACTIVE` | script: `cap`, `start{pid, at_ms}`, `stop{pid, at_ms}`, `exit{at_ms}` |
| `macos-screen-keyframes` | NDJSON on stderr (`ready`, `frame{...}`, `presenting_mode`, `error`), writes real JPEGs (solid colour + offset text, `image` crate) into `--output-dir` with `frame-<offset9>.jpg` names using `--start-epoch-ms`; honours stdin `presenting`, `snapshot`, EOF | script: `frame{at_ms, source, reason, title}`, `crash{at_ms}`, `ready_delay_ms` |
| `macos-meeting-observer` | NDJSON on stdout: `hello`, `apps`, `windows`, `roster`, `active_speaker`, `ax_status`, `error`; honours `ax on/off`, `dump` | script: timeline of events; `--teams-pid`; `--ax-untrusted` |
| `sherpa-onnx-online-ws` | binds `--port`, prints `Started! Listening on 127.0.0.1:<port>` style line, accepts WS connections, for every N bytes received emits a result frame (`{"text","segment","tokens","timestamps","start"}`) following a scripted transcript (`--transcript <file>`: one line per segment, with `partial_steps`), answers `Done` with `Done!`; options `--never-done` (truncation path), `--crash-after-ms`, `--refuse-port` | |
| `sherpa-onnx-ws` | offline variant: one result per connection then close | |
| `sherpa-onnx-diarize` | prints `start -- end speaker_NN` lines from `--script` (or derives alternating speakers from wav length), `progress NN%` on stderr, `--exit-code`, `--hang` (timeout path) | |

Fixture files (`crates/mt-capture/tests/fixtures/`, `crates/mt-transcribe/tests/fixtures/`): `tone-16k-5s.wav`, `speech-like-16k-30s.wav` (synthesised, RMS envelope resembling speech), `teams-call-10min.observer.json`, `teams-call-10min.miclistener.json`, `sherpa-results-10min.jsonl` (captured once on a Mac from the real server and checked in, so the parser is tested against real frames), `diarize-10min.txt`, `ax-dump-teams-26.json` (a real `--dump-ax` tree, anonymised, for the observer's own Swift tests).

### 7.2 Unit tests per crate (names are the required test modules)

`mt-core`
- `ids`: parse/format round-trip, rejection of `..`, `/`, overlong; ordering by time.
- `store::atomic`: crash-simulation (write tmp then abort) leaves the old file intact; `AppendLog` fsync per line; `read_jsonl_tolerant` drops exactly one torn tail.
- `store::meeting_json` / `speakers`: `SpeakerTable::rename` merge semantics, display numbering stability, `participants` ordering, serde of a v1 file with unknown extra fields.
- `store::transcript`: append → read → rewrite order; `filter_range`.
- `store::markdown`: golden test `tests/golden/transcript-10min.md` from fixtures (grouping, frame insertion, truncation marker, h:mm:ss).
- `store::frames`: `upsert` keeps sort/unique, `frame_at`, `process_new_frame` thumbnail dimensions 192×120 letterboxed and phash length.
- `store::journal`: `scan_for_recovery` decision table (section 5.8) with a temp tree per row; `repair_wav_header` on a header-zero wav.
- `index`: schema creates on empty file; `migrate` idempotent; FTS triggers (insert/update/delete then search); scope filters across a local-midnight boundary (tz offset ±); `search` snippet escaping (`<script>` in text stays escaped, `<b>` markers kept); prefix tokens; `rebuild` equals incremental.
- `settings`: defaults equal UI-SPEC 10.4; `merge_partial` returns changed names; bad JSON → `.bad-*` backup; unknown fields preserved.
- `problem`: `for_code` copy snapshot test against `tests/golden/problems.json`; `ProblemSet` idempotence.

`mt-capture`
- `supervisor` (section 7.3).
- `audio_tap`: chunk framing across arbitrary read boundaries (feed 1..4000-byte slices), `Interrupted` sequencing, generation filtering.
- `watchdog`: table of section 4.5 (stall, gone-quiet once, budget exhaustion with sliding window, backoff indices, ready timeout).
- `mic_listener`: parser; `MicOwnership` Pid vs Aggregate; own pids excluded; `ExternalMicState.reliable` flips after 5 restarts.
- `screen_frames`: event parsing, `GaveUp` after 4th failure in 30 s, `presenting` command echo, offset→file naming.
- `observer`: every event variant from fixtures, `Unknown` tolerance, `ax_status` propagation.
- `activity`: thresholds and tails with synthetic RMS sequences.
- `auto_end`: one test per row of section 4.4 (15 tests) plus two scenarios (Teams hang-up; left-call-kept-mic).
- `detector`: one test per arrow of section 4.2 plus the three named scenarios.
- `levels`: 24-bar output range and 20 Hz decimation.
- `session`: with fakes, a 30 s (scaled) `CaptureSession` yields pcm for both sources, 3 frames, `streams_seen` all true, `stop()` returns within the stop budgets.

`mt-transcribe`
- `ws_online::parse_result`: every frame of `sherpa-results-10min.jsonl` parses; unknown fields ignored.
- `accumulator`: latest-wins per segment, segment advance emits Final, sent-time mapping with gated gaps, idle timeout emits `truncated=true`, reconnect renumbering.
- `gate`: RMS threshold + hangover; no send on pure silence; hangover carries 800 ms.
- `sherpa_server`: readiness by log line and by TCP connect; port scan skips occupied ports (bind one in the test); restart budget → `Unavailable`; thread-flag computation for 8/10/12/16 cores.
- `offline`: utterance cutter (600 ms, 300 ms once 6 s long, 15 s) on the speech-like fixture.
- `diarize`: `parse_stdout` on `diarize-10min.txt`; timeout path with `--hang`; exit code non-zero ⇒ empty clusters; progress ≤ 2 Hz.
- `merge`: `merge_clusters` majority overlap, `cap_speaker_clusters` folds to 8, `reconcile_ax_names` by cluster overlap then by name, user names survive re-run, `suggestions` ordering (this_call first, then recent by meeting count).
- `models`: discovery with `MT_MODELS_FROM`, symlink vs copy install into a temp support dir, `.models.json` marker, probe without sidecars → `present=false` not an error.

`mt-mcp`
- `tools`: against a temp storage root built by the integration fixture (section 7.4): `list_meetings` filters, `get_meeting` markdown slice vs json, `search_transcripts` snippets, `get_frames` range, `get_frame` returns image content with the right MIME; unknown id → tool error not panic.
- `check`: `--check` prints exactly one JSON line and exits 0 on a good root, 2 on a missing root.
- `resources`: list ≤ 200, read template URIs, `frames/{n}.jpg` out of range → resource error.
- `schema`: `tools/list` output snapshot (`tests/golden/tools-list.json`) so tool schemas cannot drift silently.

Tauri crate (`app_lib`, Linux-buildable without the `tauri` runtime for pure logic): `recording::fsm` (section 4.3 arrows as a table-driven test with a fake clock and mocked `CaptureSession`/`Engine` traits), `recording::processing` (stage retries, `attempt ≥ 3` skip), `recording::recovery` (the decision table end to end on a temp tree), `detection` (policy `ask/always/never` × `can_record`), `hud` priority/queue rules (section 4.8) as a pure `HudQueue` type, `tray` title formatting, `deeplink` URL parsing, `storage` thresholds, `speakers::SpeakerResolver` share rule. Tauri runtime code (windows, panel, tray, plugins) is thin and covered by the on-Mac checklist only.

### 7.3 Supervisor contract tests (`crates/mt-capture/tests/supervisor.rs`)

Uses a dedicated fake `mt-fake-sidecar` bin (also in `mt-fakes`) with flags `--ready-after-ms`, `--exit-after-ms`, `--exit-code`, `--ignore-sigterm`, `--never-ready`, `--spawn-child` (to prove process-group kill), `--fatal-ready`. One test per arrow of section 4.7:

1. spawn ok → `Ready` within ready_timeout;
2. ENOENT → `Fatal{SpawnFailed}` with no restart;
3. `--never-ready` → `ReadyTimeout` → restart (counted) → budget → `GaveUp`;
4. `--fatal-ready` → `Fatal`, no restart;
5. exit code 1 ×3 within window → three `Restarting{n}` with backoff `[0,1,3]`×scale measured within ±30 %, 4th → `GaveUp`;
6. exits spread beyond the window → never `GaveUp`;
7. `stop()` with `CloseStdin{grace}` on a cooperative fake exits 0 inside grace; with `--ignore-sigterm` escalates to SIGKILL and reports `Stopped{code: -9}`;
8. drop while running kills the child **and** its `--spawn-child` grandchild (checked via `/proc` or `kill -0`);
9. `Lines` mode splits on `\n` only, tolerates a 1 MiB line, and `Bytes` mode delivers exact chunk sizes;
10. events from a previous generation after a restart are not delivered.

### 7.4 Integration test: a complete meeting folder on Linux (`crates/mt-capture/tests/full_meeting.rs` + `apps/desktop/src-tauri/tests/full_meeting.rs`)

The Tauri-crate variant builds a `RecordingController` with real `mt-core`, `mt-capture` (fakes via `MT_SIDECAR_DIR`), `mt-transcribe` (fake sherpa servers), `FakeMic{wav: speech-like}` and `platform_stub`, under `MT_SUPPORT_DIR=<tempdir>` and `MT_FAKE_TIME_SCALE=0.05`, then:

1. feeds the scripted observer/mic-listener timeline for a 10-minute Teams call (compressed to ~30 s wall time): Teams grabs the mic at t=5 s, window appears, roster of 3 names, active speaker alternates, one tap stall at t=3 min, Teams releases the mic at t=10 min;
2. asserts the event sequence on the controller's event channel: `call://detected` (title "Q4 planning sync", participant_count 3) → `recording://started` → ≥ 40 `transcript://segment` (both sources) → ≥ 5 `frames://kept` → `problem://raised{audio_tap}`? **no** (one recovering restart must not raise) → `recording://grace` → (auto) `recording://finished` → `meeting://processing{finalising}` → `{diarizing}` → `meeting://speakers_updated` → `{indexing}` → `meeting://ready`;
3. asserts the folder: `meeting.json` validates against `schemars` schema of `MeetingJson` and has `streams` all true, `frame_count == frames.json.len()`, `participants` begins with the two AX names; `transcript.jsonl` lines are sorted, every `speaker_key` exists in `speakers`, no `s?` key; `transcript.md` equals the golden rendering of the same inputs (deterministic because fakes are scripted); `frames/*.jpg` + `thumbs/*.jpg` counts match; `audio/system.wav` absent (keep_audio=false) and present when the test is re-run with `keep_audio=true` with a valid header and duration ±2 %; no `.recording.json`/`.processing.json`/`.tmp-*` left; `meetings.sqlite` returns the meeting in `list_meetings(All)` and `search("launch")` finds ≥ 1 hit;
4. runs `meetings-mcp --root <tempdir> --check` and `meetings-mcp` over stdio with an rmcp client (`list_meetings`, `get_meeting`, `get_frame 0`) against the folder;
5. crash variant: kill the controller task between heartbeats (simulated by dropping it without `stop()`), start a new controller on the same support dir → `scan_for_recovery` yields `UnfinishedRecording`, recovery produces `recovered: true`, repaired wav, `meeting://recovered`, then normal processing;
6. resume variant: after `meeting://ready`, replay `MIC_START` for the same Teams pid within the (scaled) 60 s → `recording://resumed`, `resumed_count == 1`, segment ids continue, offsets strictly increase.

The `mt-capture` variant stops at step 3's capture-level assertions (pcm counts, frames, streams_seen) without transcription.

### 7.5 CI commands

```
cargo build -p mt-fakes                                   # produces target/debug/{macos-audio-tap,…}
MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all -- --check
cargo doc --workspace --no-deps -D warnings              # public API docs are part of the contract
```

On Linux the Tauri crate compiles with `--no-default-features` (feature `desktop` off) which excludes the `tauri`-dependent modules behind `#[cfg(feature = "desktop")]` and tests only the pure logic listed in 7.2; the macOS CI job builds with defaults and runs `cargo tauri build --debug` plus `scripts/smoke-macos.sh`.

### 7.6 On-Mac checklist (things fakes cannot prove; each item is a line in `docs/MAC-CHECKLIST.md` with a date and macOS version when ticked)

| # | Check | Pass criterion |
| --- | --- | --- |
| M-1 | Orukeet v0.1.0 on `sherpa-onnx-online-ws` 1.13.8 | `ensure_ready` in < 20 s on M-series; partials arrive < 1 s after speech; if the online server rejects the model, confirm `sherpa-onnx-ws` + `--model-type=nemo_transducer` works and set `engines.json` accordingly |
| M-2 | `macos-audio-tap --sample-rate 16000` with Teams in a call | PCM is Teams' remote audio only (own voice absent), no drift vs wall clock over 30 min (|offset error| < 300 ms) |
| M-3 | `macos-mic-listener` CAPABILITY mode on macOS 14.2+ and 15 | `PID` mode; `MIC_START <teams pid>` within 1 s of joining; `MIC_STOP` within 1 s of leaving |
| M-4 | Observer window classification on Teams `com.microsoft.teams2` current build | call window detected within 1 s of join, `meeting_name` equals the Teams title, pre-join lobby **not** classified as call |
| M-5 | Observer AX roster + active speaker | with AX granted: roster names match the participant pane; active speaker changes within 1 s; with AX denied: `ax_status{available:false}`, no crash |
| M-6 | `AXEnhancedUserInterface` / `AXManualAccessibility` on Electron Teams | roster appears only after the attribute is set; observer sets it and verifies; Teams UI shows no visible side effects |
| M-7 | ScreenCaptureKit window capture of Teams + display fallback + `--exclude-bundle-id` | frames show the Teams window, our HUD never appears in display frames |
| M-8 | Permission revocation mid-call (Screen Recording off in System Settings) | tap `permission_denied` within 10 s, frames helper exits, Problem `screen_revoked`, mic continues, re-grant path (with/without relaunch) |
| M-9 | HUD panel never steals focus from Teams | typing in Teams chat continues while HUD A/E shows; clicks on HUD buttons work without activating us |
| M-10 | Tray title timer and icon states, dark/light menu bar | glyph legible in both; `mm:ss` updates every second; no flicker |
| M-11 | Autostart LaunchAgent + `--background` | app launches hidden at login; single-instance redirects a second launch; deep link opens the meeting |
| M-12 | Sleep/wake during a recording | after a 2 min sleep: streams re-prime, no duplicate segments, `notes` records the gap |
| M-13 | Diarization on a real 30 min meeting | completes within timeout; cluster count plausible (±1 of real speakers); names reconcile with AX roster |
| M-14 | Signing & Hardened Runtime | notarised build launches on a clean Mac; sidecars run (`disable-library-validation` requirement confirmed or removed) |
| M-15 | `meetings-mcp` from Claude Desktop | `--check` ok; `list_meetings` and `get_frame` return in Claude; image renders |
| M-16 | Disk-full behaviour | with a small APFS volume as storage root: snapshots pause at 2 GiB, recording stops at 200 MiB with "Saved what fit", folder is valid |

---

## 8. Work breakdown (7 parallel packages)

All packages start from the **shared up-front files** (8.0), which are written first by whoever runs this spec (one PR, no review latency) and then frozen: changes go through a spec revision, never a drive-by edit. Every package owns a disjoint set of files; cross-package needs are satisfied by the signatures in section 1, by `mt-fakes`, or by a stub behind a trait. Each package ships with its unit tests from section 7.2 and must pass `scripts/ci-linux.sh` alone.

### 8.0 Shared, written up front

| File | Content |
| --- | --- |
| `Cargo.toml` (workspace) | members (+ `crates/mt-capture/tests/fakes` as `mt-fakes`), `edition = "2024"`, `rust-version = "1.90"`, the dependency table of Appendix A |
| `crates/*/Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml` | exactly Appendix A |
| `crates/mt-core/src/ipc.rs` | exactly Appendix B |
| `crates/mt-core/src/ids.rs`, `consts.rs`, `error.rs`, `paths.rs` | the signatures of 1.1.1–1.1.4 and the constants of 4.1 (bodies may be `todo!()` for one day at most; WP1 fills them) |
| `crates/mt-capture/src/supervisor.rs` *trait and enums only* | `SidecarProtocol`, `Supervisor` API surface (1.2.1) so WP3 can compile against it while WP2 implements it |
| `crates/mt-transcribe/src/engine.rs` | `Engine`, `StreamHandle`, `EngineEvent` (1.3.1) |
| `apps/desktop/src-tauri/src/events.rs` | one `emit_*` fn per UI-SPEC 10.5 event with the Appendix B payload types |
| `docs/BACKEND-SPEC.md` | this file |

### 8.1 WP1 — `mt-core`

Owns `crates/mt-core/**` except `ipc.rs`. Deliverables: everything in section 1.1, sections 5.1–5.8 formats, goldens under `crates/mt-core/tests/golden/`. Acceptance: `cargo test -p mt-core` green; `cargo doc` clean; golden `transcript-10min.md` reviewed by WP6 (frontend) for readability. Interfaces consumed by others: `MeetingStore`-level functions in `store::*`, `Index`, `Settings`, `Problem`, `AppPaths/SidecarPaths/ModelPaths`, `WavWriter16k`, `init_logging`.

### 8.2 WP2 — `mt-capture`

Owns `crates/mt-capture/**` including `tests/fakes` (the `mt-fakes` crate) and `tests/fixtures`. Deliverables: section 1.2 (supervisor, tap client + watchdog, mic listener + ownership, frames client, observer client, activity, auto-end, mic sources, levels, `CaptureSession`, detector, probe), FSMs 4.2/4.4/4.5/4.7, tests 7.2 (mt-capture rows), 7.3, 7.4 capture variant. First milestone (day 2): `mt-fakes` bins + `Supervisor`, because WP3 and WP5 need them. Rust client for the observer is here; the Swift observer itself is WP7.

### 8.3 WP3 — `mt-transcribe`

Owns `crates/mt-transcribe/**`. Deliverables: section 1.3 (SherpaServer, SherpaOnlineWs, SherpaOfflineWs, Gate, SegmentAccumulator, Diarizer, merge/reconcile/suggestions, ModelManager), lifecycle 4.6, model layout 6.4, tests 7.2 (mt-transcribe rows) using the WP2 fake sherpa bins (until they exist, an in-crate `tests/fake_ws_server.rs` using `tokio-tungstenite` serves the same frames). Acceptance includes the `sherpa-results-10min.jsonl` parser test and the M-1 checklist item done once on a Mac.

### 8.4 WP4 — `mt-mcp`

Owns `crates/mt-mcp/**`. Deliverables: section 1.4, `--check`, resources, golden `tools-list.json`, tests 7.2 (mt-mcp rows). Depends only on `mt-core` (read-only index + folder readers); develops against a fixture storage root generated by `mt-core`'s `tests/fixture_builder.rs` (WP1 provides `pub fn build_fixture_root(dir) -> MeetingId` in a `#[cfg(feature = "test-util")]` module by day 2).

### 8.5 WP5 — Tauri backend

Owns `apps/desktop/src-tauri/src/**` except `events.rs` (frozen) and `macos/**` (WP7), plus `tauri.conf.json`, `capabilities/default.json`, `Info.plist`, `entitlements.plist`, `build.rs`. Deliverables: sections 1.5–1.6 (AppState, every command of UI-SPEC 10.2/10.3, RecordingController + pipeline + processing + recovery, DetectionService, HUD, tray, windows, permissions polling, shortcuts, autostart, single instance, deep link, logging, sleep/wake, `mt-doctor` bin), FSMs 4.3/4.8, data flows of section 3, tests 7.2 (Tauri rows) and 7.4 full variant. The `platform_stub` module is WP5's so Linux builds never depend on WP7.

### 8.6 WP6 — Frontend

Owns `apps/desktop/src/**`, `apps/desktop/index.html`, `hud.html`, `vite.config.ts`, `package.json`. Builds against UI-SPEC and the TypeScript types generated from Appendix B (`apps/desktop/src/ipc.ts`, hand-written to match; a `schemars`→TS check script `scripts/check-ipc-types.mjs` compares field names at CI time). Out of scope for this document beyond the IPC contract; included here so file ownership is complete.

### 8.7 WP7 — Native helpers and scripts

Owns `native/**` (`audio-tap/`, `mic-listener/`, `screen-frames/` copied verbatim with renames; `meeting-observer/` new, including `teams-adapter.json` and `swift test`-style assertions on `ax-dump-teams-26.json`), `apps/desktop/src-tauri/src/macos/**` (TCC, recycle, alert, appearance, displays, power, process; thin objc2 wrappers with the signatures in 1.6), `scripts/**` (6.5), `docs/MAC-CHECKLIST.md`, and the Mac CI job. First milestone: observer `hello`/`apps`/`windows` events (no AX) and `build-native.sh`, so WP2's fixtures can be re-recorded from the real helper.

### 8.8 Integration order

1. Day 0: 8.0 shared files land. All WPs branch.
2. Day 2: WP2 `mt-fakes` + `Supervisor`; WP1 `fixture_builder`; WP7 `build-native.sh` + observer skeleton.
3. Day 5: WP1 complete; WP3 streams against fake sherpa; WP5 `RecordingController` compiles against real `mt-core` + `mt-capture`.
4. Day 8: 7.4 integration test green on Linux (WP5 + WP2 + WP3 + WP1); WP4 green against fixture root.
5. Day 10: first on-Mac run of the checklist M-1…M-8 (WP7 + WP5); fixtures re-recorded from real sidecars; spec revision if any protocol detail differs.
6. Day 12+: M-9…M-16, signing, DMG.

Anything discovered on the Mac that contradicts this document is fixed **in the document first** (a dated entry under "Revisions" at the top), then in code.

---

## Appendix A — `Cargo.toml` per crate (written up front)

Workspace root (`/Cargo.toml`) — replaces the current file:

```toml
[workspace]
resolver = "2"
members = [
  "crates/mt-core",
  "crates/mt-capture",
  "crates/mt-capture/tests/fakes",     # package name mt-fakes
  "crates/mt-transcribe",
  "crates/mt-mcp",
  "apps/desktop/src-tauri",
]

[workspace.package]
version = "0.1.0"
edition = "2024"
license = "MIT"
rust-version = "1.90"

[workspace.dependencies]
# shared
anyhow = "1"
thiserror = "2"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tokio = { version = "1", features = ["full"] }
tokio-util = { version = "0.7", features = ["rt"] }
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter", "fmt", "json"] }
tracing-appender = "0.2"
chrono = { version = "0.4", features = ["serde"] }
uuid = { version = "1", features = ["v7", "serde"] }
camino = { version = "1", features = ["serde1"] }
directories = "6"
parking_lot = "0.12"
futures = "0.3"
bytes = "1"
bytemuck = "1"
tempfile = "3"
fs2 = "0.4"
regex = "1"
base64 = "0.22"
schemars = "1"
# storage / media
rusqlite = { version = "0.41", features = ["bundled"] }
image = { version = "0.25", default-features = false, features = ["jpeg"] }
image_hasher = "3"
hound = "3.5"
# capture
nix = { version = "0.30", features = ["signal", "process"] }
cpal = { version = "0.18", default-features = false }
rubato = "0.16"
# transcription
tokio-tungstenite = "0.30"
# mcp
rmcp = { version = "3", features = ["server", "transport-io", "macros", "schemars"] }
# tauri (app crate only)
tauri = { version = "2.12", features = ["tray-icon", "macos-private-api", "image-png"] }
tauri-build = "2.7"
tauri-plugin-single-instance = "2"
tauri-plugin-deep-link = "2"
tauri-plugin-global-shortcut = "2"
tauri-plugin-autostart = "2"
tauri-plugin-opener = "2"
tauri-plugin-dialog = "2"
tauri-plugin-clipboard-manager = "2"
tauri-plugin-notification = "2"
tauri-plugin-os = "2"
tauri-nspanel = { git = "https://github.com/ahkohd/tauri-nspanel", branch = "v2.1" }   # pin rev in Cargo.lock
window-vibrancy = "0.8"
# internal
mt-core = { path = "crates/mt-core" }
mt-capture = { path = "crates/mt-capture" }
mt-transcribe = { path = "crates/mt-transcribe" }

[profile.release]
lto = "thin"
codegen-units = 1
strip = true

[profile.dev.package."*"]
opt-level = 1          # image/jpeg decode in tests is slow at opt-level 0
```

`crates/mt-core/Cargo.toml`:

```toml
[package]
name = "mt-core"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[features]
default = []
test-util = ["dep:tempfile"]          # fixture_builder (section 8.4)

[dependencies]
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio = { workspace = true }
tracing.workspace = true
tracing-subscriber.workspace = true
tracing-appender.workspace = true
chrono.workspace = true
uuid.workspace = true
camino.workspace = true
directories.workspace = true
parking_lot.workspace = true
bytemuck.workspace = true
fs2.workspace = true
base64.workspace = true
schemars.workspace = true
rusqlite.workspace = true
image.workspace = true
image_hasher.workspace = true
hound.workspace = true
tempfile = { workspace = true, optional = true }

[dev-dependencies]
tempfile.workspace = true
pretty_assertions = "1"
insta = { version = "1", features = ["json"] }
```

`crates/mt-capture/Cargo.toml`:

```toml
[package]
name = "mt-capture"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[features]
default = []
cpal-mic = ["dep:cpal", "dep:rubato"]       # enabled by the Tauri crate on macOS only

[dependencies]
mt-core.workspace = true
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tokio-util.workspace = true
tracing.workspace = true
chrono.workspace = true
camino.workspace = true
parking_lot.workspace = true
futures.workspace = true
bytes.workspace = true
bytemuck.workspace = true
nix.workspace = true
hound.workspace = true
cpal = { workspace = true, optional = true }
rubato = { workspace = true, optional = true }

[dev-dependencies]
tempfile.workspace = true
pretty_assertions = "1"
```

`crates/mt-capture/tests/fakes/Cargo.toml` (package `mt-fakes`):

```toml
[package]
name = "mt-fakes"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true
publish = false

[[bin]] name = "macos-audio-tap"          path = "src/audio_tap.rs"
[[bin]] name = "macos-mic-listener"       path = "src/mic_listener.rs"
[[bin]] name = "macos-screen-keyframes"   path = "src/screen_keyframes.rs"
[[bin]] name = "macos-meeting-observer"   path = "src/meeting_observer.rs"
[[bin]] name = "sherpa-onnx-online-ws"    path = "src/sherpa_online_ws.rs"
[[bin]] name = "sherpa-onnx-ws"           path = "src/sherpa_offline_ws.rs"
[[bin]] name = "sherpa-onnx-diarize"      path = "src/sherpa_diarize.rs"
[[bin]] name = "mt-fake-sidecar"          path = "src/generic.rs"

[dependencies]
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tokio-tungstenite.workspace = true
futures.workspace = true
hound.workspace = true
image.workspace = true
nix.workspace = true
clap = { version = "4", features = ["derive"] }
```

`crates/mt-transcribe/Cargo.toml`:

```toml
[package]
name = "mt-transcribe"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[dependencies]
mt-core.workspace = true
mt-capture.workspace = true           # supervisor only (section 1.3 dependency note)
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tokio-util.workspace = true
tokio-tungstenite.workspace = true
futures.workspace = true
bytes.workspace = true
tracing.workspace = true
chrono.workspace = true
camino.workspace = true
parking_lot.workspace = true
regex.workspace = true
hound.workspace = true

[dev-dependencies]
tempfile.workspace = true
pretty_assertions = "1"
```

`crates/mt-mcp/Cargo.toml`:

```toml
[package]
name = "mt-mcp"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true

[[bin]]
name = "meetings-mcp"
path = "src/main.rs"

[dependencies]
mt-core.workspace = true
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tracing.workspace = true
tracing-subscriber.workspace = true
chrono.workspace = true
camino.workspace = true
schemars.workspace = true
rmcp.workspace = true
base64.workspace = true

[dev-dependencies]
mt-core = { workspace = true, features = ["test-util"] }
tempfile.workspace = true
rmcp = { workspace = true, features = ["client", "transport-child-process"] }
insta = { version = "1", features = ["json"] }
```

`apps/desktop/src-tauri/Cargo.toml`:

```toml
[package]
name = "app"
version.workspace = true
edition.workspace = true
license.workspace = true
rust-version.workspace = true
description = "Meetings Tracker"

[lib]
name = "app_lib"
crate-type = ["staticlib", "cdylib", "rlib"]

[[bin]]
name = "mt-doctor"
path = "src/bin/mt_doctor.rs"
required-features = ["desktop"]

[features]
default = ["desktop"]
desktop = ["dep:tauri", "dep:tauri-plugin-single-instance", "dep:tauri-plugin-deep-link", "dep:tauri-plugin-global-shortcut",
           "dep:tauri-plugin-autostart", "dep:tauri-plugin-opener", "dep:tauri-plugin-dialog", "dep:tauri-plugin-clipboard-manager",
           "dep:tauri-plugin-notification", "dep:tauri-plugin-os", "dep:tauri-nspanel", "dep:window-vibrancy"]

[build-dependencies]
tauri-build.workspace = true

[dependencies]
mt-core.workspace = true
mt-capture.workspace = true
mt-transcribe.workspace = true
anyhow.workspace = true
thiserror.workspace = true
serde.workspace = true
serde_json.workspace = true
tokio.workspace = true
tokio-util.workspace = true
tracing.workspace = true
chrono.workspace = true
camino.workspace = true
parking_lot.workspace = true
futures.workspace = true
fs2.workspace = true
urlencoding = "2"
tauri = { workspace = true, optional = true }
tauri-plugin-single-instance = { workspace = true, optional = true }
tauri-plugin-deep-link = { workspace = true, optional = true }
tauri-plugin-global-shortcut = { workspace = true, optional = true }
tauri-plugin-autostart = { workspace = true, optional = true }
tauri-plugin-opener = { workspace = true, optional = true }
tauri-plugin-dialog = { workspace = true, optional = true }
tauri-plugin-clipboard-manager = { workspace = true, optional = true }
tauri-plugin-notification = { workspace = true, optional = true }
tauri-plugin-os = { workspace = true, optional = true }
tauri-nspanel = { workspace = true, optional = true }
window-vibrancy = { workspace = true, optional = true }

[target.'cfg(target_os = "macos")'.dependencies]
mt-capture = { workspace = true, features = ["cpal-mic"] }
objc2 = "0.6"
objc2-foundation = { version = "0.3", features = ["NSString", "NSArray", "NSURL", "NSNotification", "NSDictionary"] }
objc2-app-kit = { version = "0.3", features = ["NSWorkspace", "NSAlert", "NSApplication", "NSWindow", "NSScreen", "NSColor", "NSRunningApplication"] }
objc2-av-foundation = { version = "0.3", features = ["AVCaptureDevice", "AVMediaFormat"] }
objc2-core-graphics = { version = "0.3", features = ["CGWindow", "CGDisplayConfiguration"] }
objc2-application-services = { version = "0.3", features = ["AXUIElement"] }
objc2-core-foundation = "0.3"

[dev-dependencies]
tempfile.workspace = true
pretty_assertions = "1"
mt-core = { workspace = true, features = ["test-util"] }
```

The `cargo tauri build` step also needs `apps/desktop/src-tauri/build.rs` unchanged (`tauri_build::build()`), and `lib.rs` wraps all runtime modules in `#[cfg(feature = "desktop")]` so `cargo test -p app --no-default-features` builds the pure logic on Linux.

---

## Appendix B — `crates/mt-core/src/ipc.rs` (complete, frozen)

```rust
//! IPC contract with the frontend. Mirrors UI-SPEC.md section 10 exactly.
//! Rules: field names are snake_case as written here; every enum is `rename_all = "snake_case"`
//! unless noted; `Option<T>` + `skip_serializing_if` ONLY for fields UI-SPEC marks `?`;
//! `| null` fields are `Option<T>` and always serialised. Changes require a spec revision.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use schemars::JsonSchema;

use crate::ids::{CallId, MeetingId, SegmentId, SpeakerKey};

// ───────────────────────── 10.1 shared types ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SidebarScope { All, Today, Week }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind { Microphone, Screen, Accessibility }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProcessingStage { Finalising, Diarizing, Indexing }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum App { Teams, Manual }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Source { Mic, System }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpeakerSource { Ax, Diarization, User, Mic }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingSummary {
    pub id: MeetingId,
    pub title: Option<String>,
    pub app: App,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub participants: Vec<String>,
    pub frame_count: u32,
    pub recovered: bool,
    pub unreadable: bool,
    pub processing: Option<ProcessingStage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Speaker {
    pub key: SpeakerKey,
    pub name: Option<String>,
    pub colour_index: u8,
    pub source: SpeakerSource,
    pub segment_count: u32,
    pub speech_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingDetail {
    #[serde(flatten)]
    pub summary: MeetingSummary,
    pub speakers: Vec<Speaker>,
    pub folder_path: String,
    pub has_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Segment {
    pub id: SegmentId,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub source: Source,
    pub speaker_key: SpeakerKey,
    pub text: String,
    /// Always `true`; present so the frontend can distinguish Segment from Partial by shape.
    #[serde(rename = "final")]
    pub is_final: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Partial { pub source: Source, pub speaker_key: SpeakerKey, pub text: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Frame {
    pub index: u32,
    pub offset_ms: u64,
    pub path: String,
    pub thumb_path: String,
    pub window_title: Option<String>,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DetectedCall {
    pub call_id: CallId,
    pub app: App,                       // always Teams in v1
    pub title: Option<String>,
    pub participant_count: Option<u32>,
    pub detected_at: DateTime<Utc>,
    pub in_progress_at_launch: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Levels { pub mic: f32, pub system: f32, pub bars: Vec<f32> /* len 24 */ }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProblemCode { ScreenRevoked, MicRevoked, AudioTap, FramesSidecar, DiskLow, DiskFull, ModelMissing, DiarizationFailed, AxAdapter }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Affects { SystemAudio, Mic, Snapshots, Names }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProblemAction { pub label: String, pub command: String }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Problem {
    pub code: ProblemCode,
    pub title: String,
    pub body: String,
    pub action: Option<ProblemAction>,
    pub affects: Vec<Affects>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionOrigin { ThisCall, Recent }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Suggestion { pub name: String, pub origin: SuggestionOrigin, pub meetings: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchHitKind { Segment, Title, Frame }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchHit {
    pub meeting_id: MeetingId,
    pub offset_ms: u64,
    pub speaker: String,
    pub snippet_html: String,
    pub kind: SearchHitKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchGroup { pub meeting: MeetingSummary, pub hits: Vec<SearchHit>, pub total: u32 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Appearance {
    pub accent: String,
    pub accent_text: String,
    pub dark: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    pub increase_contrast: bool,
}

// ───────────────────────── 10.4 settings ─────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnCall { Ask, Always, Never }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind { Orukeet, Whisper }

/// Serialised as the bare integer 2 | 5 | 10 | 30.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "u32", into = "u32")]
pub enum SnapshotInterval { S2 = 2, S5 = 5, S10 = 10, S30 = 30 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Settings {
    pub on_call: OnCall,
    pub record_shortcut: String,
    pub show_menu_bar_timer: bool,
    pub launch_at_login: bool,
    pub snapshots_enabled: bool,
    pub snapshot_interval_s: SnapshotInterval,
    pub snapshot_sensitivity: u8,                 // 1..=5, validated
    pub read_speaker_names: bool,
    pub diarize: bool,
    pub engine: EngineKind,
    pub keep_audio: bool,
    pub storage_location: String,
    pub onboarding_complete: bool,
    pub accessibility_nudge_dismissed: bool,
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty", default)]
    pub extra: serde_json::Map<String, serde_json::Value>,   // unknown fields round-trip; never read
}

// ───────────────────────── 10.2 query responses ─────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingList { pub rows: Vec<MeetingSummary>, pub count: u64, pub bytes: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SearchResult { pub groups: Vec<SearchGroup>, pub meetings: u32, pub hits: u32 }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RecordingStateKind { Idle, Detected, Recording, Grace, Processing }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Streams { pub mic: bool, pub system: bool, pub snapshots: bool, pub names: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RecordingState {
    pub state: RecordingStateKind,
    #[serde(skip_serializing_if = "Option::is_none")] pub call: Option<DetectedCall>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meeting_id: Option<MeetingId>,
    #[serde(skip_serializing_if = "Option::is_none")] pub started_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")] pub grace_ends_at: Option<DateTime<Utc>>,
    pub streams: Streams,
    #[serde(skip_serializing_if = "Option::is_none")] pub problem: Option<Problem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Permissions { pub microphone: bool, pub screen: bool, pub accessibility: bool, pub screen_needs_relaunch: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelInfo {
    pub engine: EngineKind,
    pub name: String,            // "Orukeet v0.1.0" | "Whisper large-v3-turbo"
    pub live: bool,              // true: transcribes while you talk
    pub installed: bool,
    pub bytes: u64,              // installed size, or expected download size
    pub downloadable: bool,      // false in v1 for both
    pub downloading: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ExternalModels { pub path: String, pub bytes: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Models {
    pub engines: Vec<ModelInfo>,
    pub speaker_models_installed: bool,
    pub external: Option<ExternalModels>,
    pub active_engine: EngineKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Storage {
    pub location: String,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub snapshots_bytes: u64,
    pub transcripts_bytes: u64,
    pub audio_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpConfig { pub desktop_json: String, pub code_command: String, pub binary_path: String, pub binary_present: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct McpCheck {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meetings: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")] pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiState {
    pub sidebar_collapsed: bool,
    pub sidebar_width: u32,
    pub list_width: u32,
    pub scope: SidebarScope,
    pub selected_id: Option<MeetingId>,
    pub scroll: std::collections::BTreeMap<String, f64>,
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty", default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}
impl Default for UiState {
    fn default() -> Self {
        Self { sidebar_collapsed: false, sidebar_width: 220, list_width: 320, scope: SidebarScope::Week,
               selected_id: None, scroll: Default::default(), extra: Default::default() }
    }
}

// ───────────────────────── 10.2 / 10.3 command arguments ─────────────────────────

#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ListMeetingsArgs { pub scope: SidebarScope }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct IdArgs { pub id: MeetingId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct GetTranscriptArgs { pub id: MeetingId, pub from_ms: Option<u64>, pub to_ms: Option<u64> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SearchArgs { pub query: String, pub scope: SearchScope, pub limit: Option<u32> }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)] #[serde(rename_all = "snake_case")]
pub enum SearchScope { All, Today, Week }      // UI-SPEC: SidebarScope | "all" — identical value set, kept separate for clarity
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct GetRecentSegmentsArgs { pub id: MeetingId, pub limit: u32 }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct MeetingIdArgs { pub meeting_id: MeetingId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct StartRecordingArgs { pub call_id: Option<CallId> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CallIdArgs { pub call_id: CallId }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SetTitleArgs { pub id: MeetingId, pub title: Option<String> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct RenameSpeakerArgs { pub id: MeetingId, pub speaker_key: SpeakerKey, pub name: String, pub segment_id: Option<SegmentId> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CopyTranscriptArgs { pub id: MeetingId, pub for_claude: bool }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct CopyTextArgs { pub text: String }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SaveFrameArgs { pub id: MeetingId, pub index: u32 }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct RequestPermissionArgs { pub kind: PermissionKind }   // only Microphone accepted
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct OpenPrivacyPaneArgs { pub kind: PermissionKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct DownloadModelArgs { pub engine: EngineKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct SetActiveEngineArgs { pub engine: EngineKind }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ShowMainWindowArgs { pub meeting_id: Option<MeetingId> }
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct ReportIssueArgs { pub code: ProblemCode }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, JsonSchema)] #[serde(rename_all = "snake_case")]
pub enum HudAction { Primary, Secondary, Close, Hover, Unhover }   // Hover/Unhover are backend extras (section 1.5.5)
#[derive(Debug, Clone, Deserialize, JsonSchema)] pub struct HudActionArgs { pub variant: HudVariant, pub action: HudAction }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeleteResult { pub deleted: bool }
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InvokeError { pub code: String, pub message: String }   // `{ code: "screen_permission" }` etc.; Tauri commands return Result<T, InvokeError>

// ───────────────────────── 10.5 events ─────────────────────────

pub const EVENT_CALL_DETECTED: &str = "call://detected";
pub const EVENT_CALL_IGNORED: &str = "call://ignored";
pub const EVENT_CALL_ENDED: &str = "call://ended";
pub const EVENT_RECORDING_STARTED: &str = "recording://started";
pub const EVENT_RECORDING_LEVELS: &str = "recording://levels";
pub const EVENT_RECORDING_GRACE: &str = "recording://grace";
pub const EVENT_RECORDING_GRACE_CANCELLED: &str = "recording://grace_cancelled";
pub const EVENT_RECORDING_RESUMED: &str = "recording://resumed";
pub const EVENT_RECORDING_FINISHED: &str = "recording://finished";
pub const EVENT_TRANSCRIPT_PARTIAL: &str = "transcript://partial";
pub const EVENT_TRANSCRIPT_SEGMENT: &str = "transcript://segment";
pub const EVENT_FRAMES_KEPT: &str = "frames://kept";
pub const EVENT_SPEAKER_ACTIVE: &str = "speaker://active";
pub const EVENT_MEETING_PROCESSING: &str = "meeting://processing";
pub const EVENT_MEETING_SPEAKERS_UPDATED: &str = "meeting://speakers_updated";
pub const EVENT_MEETING_READY: &str = "meeting://ready";
pub const EVENT_MEETING_UPDATED: &str = "meeting://updated";
pub const EVENT_MEETING_DELETED: &str = "meeting://deleted";
pub const EVENT_MEETING_RECOVERED: &str = "meeting://recovered";
pub const EVENT_PROBLEM_RAISED: &str = "problem://raised";
pub const EVENT_PROBLEM_CLEARED: &str = "problem://cleared";
pub const EVENT_PERMISSION_CHANGED: &str = "permission://changed";
pub const EVENT_SETTINGS_CHANGED: &str = "settings://changed";
pub const EVENT_MODELS_PROGRESS: &str = "models://progress";
pub const EVENT_MODELS_FOUND_EXTERNAL: &str = "models://found_external";
pub const EVENT_STORAGE_CHANGED: &str = "storage://changed";
pub const EVENT_SYSTEM_APPEARANCE: &str = "system://appearance";
pub const EVENT_UI_OPEN_MEETING: &str = "ui://open_meeting";
pub const EVENT_UI_FOCUS_SEARCH: &str = "ui://focus_search";
pub const EVENT_HUD_SHOW: &str = "hud://show";
pub const EVENT_HUD_HIDE: &str = "hud://hide";
pub const EVENT_TEST_DONE: &str = "test://done";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlockedReason { ScreenPermission }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CallDetectedEvent {
    #[serde(flatten)] pub call: DetectedCall,
    pub while_recording: bool,
    pub can_record: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub blocked_reason: Option<BlockedReason>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct CallIgnoredEvent { pub call_id: CallId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct CallEndedEvent { pub call_id: CallId }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct RecordingStartedEvent {
    pub meeting_id: MeetingId,
    pub started_at: DateTime<Utc>,
    pub app: App,
    #[serde(skip_serializing_if = "Option::is_none")] pub call_id: Option<CallId>,
    pub streams: Streams,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingGraceEvent { pub meeting_id: MeetingId, pub ends_at: DateTime<Utc> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingGraceCancelledEvent { pub meeting_id: MeetingId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingResumedEvent { pub meeting_id: MeetingId }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct RecordingFinishedEvent { pub meeting_id: MeetingId, pub ended_at: DateTime<Utc>, pub duration_ms: u64 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptPartialEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub partial: Partial }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptSegmentEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub segment: Segment }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FramesKeptEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub frame: Frame }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakerActiveEvent { pub meeting_id: MeetingId, pub name: Option<String>, pub available: bool }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingProcessingEvent { pub meeting_id: MeetingId, pub stage: ProcessingStage, pub progress: Option<f32> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Relabel { pub segment_id: SegmentId, pub speaker_key: SpeakerKey }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingSpeakersUpdatedEvent { pub meeting_id: MeetingId, pub speakers: Vec<Speaker>, pub relabels: Vec<Relabel> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MeetingReadyEvent { pub meeting_id: MeetingId, #[serde(flatten)] pub summary: MeetingSummary }
pub type MeetingUpdatedEvent = MeetingSummary;
pub type MeetingRecoveredEvent = MeetingSummary;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct MeetingDeletedEvent { pub meeting_id: MeetingId }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ProblemRaisedEvent { #[serde(flatten)] pub problem: Problem, #[serde(skip_serializing_if = "Option::is_none")] pub meeting_id: Option<MeetingId> }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct ProblemClearedEvent { pub code: ProblemCode }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PermissionChangedEvent { pub kind: PermissionKind, pub granted: bool, pub needs_relaunch: bool }
pub type SettingsChangedEvent = Settings;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelsProgressEvent {
    pub engine: EngineKind,
    pub bytes: u64,
    pub total: u64,
    pub eta_s: Option<u64>,
    pub done: bool,
    #[serde(skip_serializing_if = "Option::is_none")] pub error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct ModelsFoundExternalEvent { pub path: String, pub bytes: u64 }
pub type StorageChangedEvent = Storage;
pub type SystemAppearanceEvent = Appearance;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct UiOpenMeetingEvent { pub meeting_id: MeetingId, #[serde(skip_serializing_if = "Option::is_none")] pub offset_ms: Option<u64> }

/// UI-SPEC 2.7 variants. Serialised exactly as the frontend's union: camelCase for `newCall`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum HudVariant { Detected, Blocked, Recording, Saved, Problem, NewCall }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HudShowEvent {
    pub variant: HudVariant,
    #[serde(skip_serializing_if = "Option::is_none")] pub call: Option<DetectedCall>,
    #[serde(skip_serializing_if = "Option::is_none")] pub meeting: Option<MeetingSummary>,
    #[serde(skip_serializing_if = "Option::is_none")] pub problem: Option<Problem>,
    pub auto_dismiss_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)] pub struct TestDoneEvent { pub segments: Vec<Segment> }

// ───────────────────────── helpers ─────────────────────────

impl Segment {
    pub fn new(id: SegmentId, offset_ms: u64, duration_ms: u64, source: Source, speaker_key: SpeakerKey, text: String) -> Self {
        Self { id, offset_ms, duration_ms, source, speaker_key, text, is_final: true }
    }
}

impl TryFrom<u32> for SnapshotInterval {
    type Error = String;
    fn try_from(v: u32) -> Result<Self, String> {
        match v { 2 => Ok(Self::S2), 5 => Ok(Self::S5), 10 => Ok(Self::S10), 30 => Ok(Self::S30), _ => Err(format!("snapshot_interval_s must be 2|5|10|30, got {v}")) }
    }
}
impl From<SnapshotInterval> for u32 { fn from(s: SnapshotInterval) -> u32 { s as u32 } }
impl SnapshotInterval { pub fn as_ms(self) -> u32 { u32::from(self) * 1000 } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn segment_serialises_final() {
        let s = Segment::new(SegmentId::parse("s-000001").unwrap(), 0, 10, Source::System, SpeakerKey::me(), "x".into());
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["final"], true); assert!(v.get("is_final").is_none());
    }
    #[test] fn hud_variant_camel() { assert_eq!(serde_json::to_string(&HudVariant::NewCall).unwrap(), "\"newCall\""); }
    #[test] fn snapshot_interval_roundtrip() {
        assert_eq!(serde_json::from_str::<SnapshotInterval>("5").unwrap(), SnapshotInterval::S5);
        assert!(serde_json::from_str::<SnapshotInterval>("7").is_err());
    }
    #[test] fn settings_unknown_fields_roundtrip() {
        let j = r#"{"on_call":"ask","record_shortcut":"Control+Alt+Super+R","show_menu_bar_timer":true,"launch_at_login":true,"snapshots_enabled":true,"snapshot_interval_s":5,"snapshot_sensitivity":3,"read_speaker_names":true,"diarize":true,"engine":"orukeet","keep_audio":false,"storage_location":"/x","onboarding_complete":false,"accessibility_nudge_dismissed":false,"future_field":1}"#;
        let s: Settings = serde_json::from_str(j).unwrap();
        assert_eq!(s.extra["future_field"], 1);
        assert!(serde_json::to_string(&s).unwrap().contains("future_field"));
    }
}
```

`SpeakerKey`, `MeetingId`, `SegmentId`, `CallId` (from `ids.rs`) serialise as plain strings and implement `JsonSchema` as `String`, so every type above has a `schemars` schema; `scripts/check-ipc-types.mjs` dumps those schemas (`cargo run -p mt-core --example dump-ipc-schema`) and diffs the field names against `apps/desktop/src/ipc.ts` in CI.
