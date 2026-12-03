# Meetings Tracker — Status

As of 2026-11-01, after the integration pass that followed the seven parallel work packages. This page says what
works, what has only been shown against the Linux fakes, and what must still happen on a Mac. The Mac steps are
tracked line by line in [`MAC-CHECKLIST.md`](MAC-CHECKLIST.md).

> **2026-11-17:** first evidence from real Teams meetings is in
> [`FIELD-FINDINGS-2026-11-17.md`](FIELD-FINDINGS-2026-11-17.md): the snapshot crash and speaker
> separation are fixed; Teams speaker names are rewritten around Teams' speaking mark but not yet seen on a live call.

## Summary

- **Backend (all Rust crates):** feature-complete for v1. No `todo!()` or stub-phase `allow(dead_code, unused)` is
  left. Every `SPEC-GAP` raised by the packages is either fixed or ratified as a dated revision (R1–R6) at the top of
  [`BACKEND-SPEC.md`](BACKEND-SPEC.md).
- **Verified on Linux, against the fakes only.** The whole pipeline runs end to end on Linux, driven by the
  `mt-fakes` sidecars. Nothing in this repository has yet run on macOS against real Teams, real ScreenCaptureKit, the
  real Core Audio tap, the real sherpa-onnx binaries or real TCC prompts.
- **Frontend (`apps/desktop/src`):** being integrated separately. Four IPC mismatches remain, all on the TypeScript
  side (see [IPC contract](#ipc-contract)).

## Green on Linux

All of these pass from a clean tree:

```
cargo build -p mt-fakes
MT_SIDECAR_DIR=$PWD/target/debug MT_FAKE_TIME_SCALE=0.05 cargo test --workspace --all-targets
cargo test -p app --no-default-features --all-targets      # same env
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p app --no-default-features --all-targets -- -D warnings
cargo fmt --all -- --check
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

`scripts/ci-linux.sh` runs the same sequence, then `scripts/check-ipc-types.mjs`.

**Test counts:** about 480 tests pass. One is ignored:
`mt-transcribe/tests/parse_results.rs::every_frame_of_the_mac_capture_parses`. It needs a capture recorded from the
real sherpa server on a Mac (M-1), so it stays ignored until that file exists.

| Crate | Tests passing |
| --- | --- |
| mt-core | 103 unit + fixture builder |
| mt-capture | 118 unit + 18 supervisor + 10 clients + 3 session + 1 full meeting |
| mt-fakes | 8 |
| mt-transcribe | 60 unit + 9 fake WebSocket server + 8 diarize + 1 parse (1 ignored) |
| mt-mcp | 33 unit + 5 stdio |
| app | 57 unit (51 with `--no-default-features`) + 3 full meeting |

## What works (with fakes standing in for macOS)

### Full meeting on Linux (BACKEND-SPEC 7.4): `apps/desktop/src-tauri/tests/full_meeting.rs`

**`teams_call_end_to_end`** follows the scripted 10-minute Teams call (about 30 s of wall time at scale 0.05):

1. **Detection.** The observer and mic-listener fakes drive the real `DetectionService` with `on_call = always`.
   `call://detected` arrives with the title "Q4 planning sync" and 3 participants.
2. **Recording.** Detection leads to `recording://started`. Then:
   - 40 or more transcript segments arrive from both sources;
   - 5 or more frames are kept;
   - the tap stall at minute 3 recovers without raising `audio_tap`.
3. **End of the call and processing.** Teams releases the mic, then the app emits, in order:
   1. `recording://grace`
   2. `recording://finished`
   3. processing stages `finalising`, `diarizing` (with `meeting://speakers_updated`) and `indexing`
   4. `meeting://ready`
4. **Folder checks.**
   - `meeting.json` has every stream set to true, the observed title, and the two AX speakers first in
     `participants`.
   - `frame_count` equals the number of entries in `frames.json`.
   - `frames/*.jpg` and `thumbs/*.jpg` counts both match `frame_count`.
   - `transcript.jsonl` is sorted, has no `s?` keys, and every key has a speaker record.
   - `transcript.md` is byte-identical to a fresh rendering of the folder.
   - The WAVs are deleted (`keep_audio=false`), and no journals or `.tmp-*` files are left behind.
   - The index lists the meeting, and FTS `search("launch")` finds it.
5. **MCP.**
   - `meetings-mcp --root <tmp> --check` returns `ok:true` with 1 meeting.
   - A scripted stdio session runs `initialize`, `list_meetings`, `search_transcripts("launch")` and `get_frame 0`.
     Every stdout line is valid JSON-RPC 2.0, and `get_frame` returns `image/jpeg`.
6. **Resume.** Routing the detector's `Rejoined` output to the controller gives:
   - `recording://resumed` and `resumed_count == 1`;
   - new segments whose offsets come after the first part, with ids still unique;
   - a second `meeting://ready`.

**`manual_meeting_produces_a_complete_folder`**: manual start and stop with `keep_audio=true`. `system.wav` has a
finalised header whose duration matches its data within 2 %.

**`crash_mid_recording_is_recovered_and_processed`**: the runtime is dropped mid-recording. The test then checks:

- `scan_for_recovery` reports `UnfinishedRecording`;
- `recover` produces a `FinishedRecording` action, which is what makes the app emit `meeting://recovered`;
- the `system.wav` header is repaired and `recovered: true` is set;
- processing then reaches ready.

`mt-capture/tests/full_meeting.rs` covers the capture-only variant of the same timeline.

### Fixes and additions in this integration pass

All are recorded as revision R1 in [`BACKEND-SPEC.md`](BACKEND-SPEC.md).

- **IPC:**
  - `HudVariant::Grace`.
  - `HudShowEvent.grace_ends_at` and `HudShowEvent.title`. A disk-full stop shows HUD C titled "Saved what fit",
    even when the main window is in front.
  - `RenameSpeakerArgs.segment_ids`.
- **Frame images:** the asset protocol is on (`protocol-asset`, `assetProtocol` scope), and a user-chosen storage
  root is added to the scope at launch and when the location changes.
- **Low disk:** snapshots now pause below 2 GiB free and resume at 2.5 GiB (`CaptureSession::pause_snapshots`).
- **Presenting mode:** switching through `CaptureHandle` now works (`CaptureSession::presenting_command`).
- **Resume offsets:** a resume now starts after the last segment or frame on disk, even when the capture clock ran
  ahead of the wall clock.
- **Sleep:** the controller holds an idle-sleep assertion for each real recording. `platform_stub` gained no-op
  twins of `prevent_idle_sleep` and `bundle_id_for_pid`.
- **macOS completion handlers:** they use `block2::RcBlock` instead of hand-built block layouts.
- **`MT_SMOKE=1`:** implemented. The app records 10 s, stops, waits for processing (up to 90 s) and exits 0, or
  exits 1 on failure. `scripts/smoke-macos.sh` points `MT_FAKE_MIC_WAV` at the speech fixture.
- **Tray glyphs:** `icons/tray/{idle,detected,recording,processing,problem}{,@2x}.png` now exist, rendered by
  `scripts/gen-tray-icons.py`.
- **Full-meeting test fix:** the test now starts the controller ticker, as the app does. Without it, grace never
  ended.

### Hardening pass (2026-11-01, second round)

- **Engine start does not delay capture:** recording starts at once; each source's PCM is held (up to 90 s, then
  the oldest is dropped and `truncated` set) until its engine stream opens, then flushed in order at its own
  offsets. The fake online server takes `MT_FAKE_SHERPA_READY_DELAY_MS`.
- **Torn transcript appends:** a failed append is cut back to the last record boundary before the error returns.
- **Detection:** with a healthy observer (apps delivered, `hello.screen_recording`) a prompt needs a call window, so
  the Teams device-settings mic meter no longer prompts; without one the mic-only dwell stays. Teams missing from
  `apps` is confirmed by a second event or 5 s, and the first `apps` after an observer (re)start does not count.
  **Known gap:** the pre-join lobby still prompts when its preview holds the mic. The observer classifies the lobby
  as a call window and emits no lobby or leave-control marker (`hasLeaveControl` is computed but not sent), so the
  backend cannot tell them apart. Fixing it needs an observer protocol field (checked under O-2 / M-4).
- **Resume padding:** silence before a resumed part is written in ~10 s steps (rest at finish, on the blocking
  pool), not in one synchronous write.
- **Sidebar scopes:** Today/Week are computed in the local zone (`chrono::Local`) with calendar arithmetic, so they
  stay right across a DST change.
- **Resume locking:** a rejoin no longer holds the live lock while it waits for processing to be cancelled.

## Verified only with fakes (or by type-checking)

| Area | How it is verified now | What is unproven |
| --- | --- | --- |
| Teams detection (observer + mic listener) | Scripted fixtures written from the protocol notes, not recorded from real helpers | Real window titles, lobby vs call, AX roster and active speaker, `MIC_START`/`MIC_STOP` timing (M-3 to M-6, O-1 to O-9) |
| System audio tap | `macos-audio-tap` fake: framing, stall, restart, permission errors | Remote-only audio, drift over 30 min, first-run TCC prompt (M-2, M-8) |
| Screen keyframes | Fake writes JPEGs and answers stdin commands | ScreenCaptureKit window and display capture, HUD exclusion, presenting switch (M-7) |
| Transcription | Fake online and offline sherpa servers; synthetic results file | Orukeet on `sherpa-onnx-online-ws` 1.13.8: readiness under 20 s, partial latency (M-1) |
| Diarization | Fake diarizer and script stand-ins | Real cluster quality and timeout on a 30 min meeting (M-13) |
| Microphone | `FakeMic` from WAV fixtures | `CpalMic` has only been type-checked for `aarch64-apple-darwin` and never run |
| `macos/` platform layer (TCC, alert, appearance, displays, power, process, recycle) | `cargo clippy -D warnings` for `aarch64-apple-darwin` in a stand-in crate that has the real `macos/*.rs` and the same objc2/block2 versions | Every behaviour. The real `app` crate cannot be cross-checked from Linux, because sqlite and coreaudio need the macOS SDK |
| HUD panel (nspanel), tray, menus, windows, global shortcut, autostart, deep link | Pure logic tested (queue, dispatch, menu model); the desktop build compiles on Linux | Focus behaviour, legibility, LaunchAgent (M-9 to M-11) |
| Sleep/wake | Controller sleep-gap logic tested | Real `NSWorkspace` notifications and the IOPM assertion (M-12) |
| Signing, bundle, sidecar resolution in `.app` | Not exercised | M-14 |
| MCP from Claude Desktop | Real binary over stdio (rmcp client and raw JSON-RPC) | Claude Desktop config and image rendering (M-15) |
| Disk-full | Controller tests with an injected free-space probe | A small APFS volume (M-16) |

## Remaining on a Mac (in order)

Follow [`MAC-CHECKLIST.md`](MAC-CHECKLIST.md) and record the date and macOS version for each item.

1. **Native helpers.** Run `scripts/build-native.sh` (O-0). The observer was written on Linux and has never been
   compiled; fix any Swift compile errors first.
2. **Sherpa binaries and models.**
   - `scripts/import-openwhispr-assets.sh` copies `sherpa-onnx-online-ws`, `sherpa-onnx-diarize` and
     `libonnxruntime.dylib`, and links the Orukeet and diarization models.
   - `tauri.macos.conf.json` also bundles three files the script does not produce:
     - `sherpa-onnx-ws` (the offline fallback);
     - `libonnxruntime.1.28.2.dylib`;
     - `meetings-mcp`, which must be built and copied in as `meetings-mcp-aarch64-apple-darwin`.

     Extend the script, or drop the entries until the files exist; otherwise `cargo tauri build` fails on missing
     externalBin or file entries.
3. **Build.** Run `cargo tauri build --debug`, then `scripts/smoke-macos.sh`. The smoke run uses the fakes from
   `cargo build -p mt-fakes` and `MT_SMOKE=1`.
4. **Observer tuning.** Work through O-1 to O-9, then M-4 to M-6. Every Teams string in
   `native/meeting-observer/teams-adapter.json` is UNVERIFIED. Re-record `teams-call-10min.observer.json` and
   `ax-dump-teams-26.json` from the real helper (O-9).
5. **Capture.** Run M-2, M-3, M-7 and M-8, then re-record the tap and mic-listener fixtures from the real helpers.
6. **Transcription (M-1).** Capture `sherpa-results-10min.jsonl` from the real server into
   `crates/mt-transcribe/tests/fixtures/`, then remove the `#[ignore]` on
   `every_frame_of_the_mac_capture_parses`. If the online server rejects Orukeet, set `engines.json` to the offline
   server as M-1 describes.
7. **Platform layer.** Check permission prompts and revocation (TCC), the delete and quit sheets (`block2`
   completion handlers), appearance and accent, the HUD positioning displays, sleep/wake with the idle-sleep
   assertion (`pmset -g assertions` while recording) and the Trash. Then run M-9 to M-12 and M-16.
8. **Diarization, MCP, signing.** Run M-13, M-15 and M-14 (notarised build on a clean Mac; confirm or remove
   `disable-library-validation`).
9. **Spec revisions.** Anything that contradicts the spec goes into BACKEND-SPEC "Revisions" with a date before the
   code changes (8.8).

## Open items outside the backend

### IPC contract

`node scripts/check-ipc-types.mjs` reports 4 mismatches, all to be fixed in `apps/desktop/src/ipc/types.ts`:

- `HudAction`: `hover` and `unhover` are missing in TS. This is intentional: the page runs its own auto-dismiss, so
  the TS side can mark them as backend-only.
- `hud://show`: the new optional `title` field (R1) is missing.
- `ModelInfo`: `downloadable` is missing, and TS has a `version` field that Rust does not send.

### Other open items

- **Golden transcript review:** done 2026-11-01. `crates/mt-core/tests/golden/transcript-10min.md` reads well:
  header block, frame images only when the screen changes, `**[mm:ss] Name** — text`, escaped markdown.
- **Tray glyphs:** the generated glyphs are placeholders. For the coloured states, the lines are drawn in a neutral
  grey; M-10 decides whether design wants per-appearance variants.
