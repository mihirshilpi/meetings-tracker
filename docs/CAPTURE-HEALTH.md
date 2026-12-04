# Capture health checks (branch `capture-health`, 2026-12-04)

Goal: a meeting never ends with nothing and no explanation. Design:
https://claude.ai/artifact/VzKBMcRKhuofunosJf91t6

## What this branch does

- `crates/mt-core/src/health.rs`: `HealthMonitor`, a pure state machine fed by the recording pipeline and ticked
  every 10 s. Rules: a stream that stops (6 s without data), a mic that sends exact digital silence (60 s), call
  audio that has never been audible (120 s), a recogniser that is silent for 45 s while 20 s or more of audio was
  audible, disk low or full, write failures, sleep. Output: a state (green, amber, red), gaps as meeting-offset
  ranges, findings, a verdict (`complete`, `partial`, `nothing`) and the report copy.
- `meeting.json` gains a `health` block. It is rewritten at every tick when it changed, so a crash still leaves
  the gaps on disk. Older meetings read as `not_checked`.
- Recording pipeline (`apps/desktop/src-tauri/src/recording/pipeline.rs`):
  - feeds the monitor from PCM, engine events, `StreamUp`/`StreamDown`, disk level and wake from sleep;
  - restarts a stalled recogniser stream once and replays the audio since the last segment (up to 60 s), holding
    new audio until the stream is open. A second stall within 5 minutes is reported as lost transcription;
  - asks the controller for one microphone restart when the mic goes quiet without an exit;
  - emits `health://changed` (state dot and headline; also in `RecordingState.health`) and `health://notice`
    (once per cause per meeting, plus one "recovered" notice).
- Processing: missing diarization models and failed diarization become findings; a successful re-run clears
  them. When live transcription was lost, `system.wav` is kept even with "keep audio" off.
- Crash recovery marks the meeting `partial` with the reason.
- `transcript.md`: a `Capture:` line in the header when something is missing, and a line in place for each gap,
  for example `*[10:12] 2 min 10 s not captured (call audio restarted)*`.
- MCP `get_meeting` (json) returns `capture` with verdict, summary, gaps and findings.
- Meeting page: the report summary is shown in the banner slot when nothing more urgent is there.

## Not done yet

- State dot on the recording pill, the live capsule and the menu bar icon. The data is there
  (`RecordingState.health`, `health://changed`); no interface reads it yet.
- `health://notice` has no panel: `UiHooks::health_notice` exists with an empty default. Lost streams, a dead
  engine and revoked permissions still show through the existing problem banners.
- Gap dividers inside the transcript view (they are in `transcript.md` and in `MeetingDetail.health.gaps`).
- Mark on meeting-list rows, and the verdict in MCP `list_meetings` (needs an index column).
- Transcribing kept audio after the call. The audio is kept; nothing transcribes it yet. Only `system.wav` exists
  unless "keep audio" is on, because `mic.wav` is not written otherwise.
- Readiness check before a meeting (dangling model links, helper binaries) and the Settings "Capture check" page.
- Restart budgets for the snapshots and names helpers stay with the capture session's supervisor; the monitor
  only records what the session reports.

## Differences from the design

- Sleep is a finding with its duration, not an offset range, because the capture clock stands still while the
  Mac sleeps.
- The offline engine answers every utterance, also with an empty result. Any answer counts as "recogniser
  alive", so hold music or noise does not trigger a restart.

## Checked how

Linux, against the fake helpers. Nothing here has run on a Mac.

- `cargo test -p mt-core`: 130 pass (20 are the health rules, driven by a fake clock).
- `cargo test -p mt-mcp`: 38 pass.
- `cargo test -p app --no-default-features --all-targets`: 72 unit tests and the 4 full-meeting tests pass.
  `teams_call_end_to_end` failed once in four runs of the whole file ("resumed offsets continue after the first
  part") and passed alone and in the next two runs. Not reproduced; whether the base has the same flake is not
  known (one base run passed).
- `cargo clippy -D warnings` (workspace crates and `app --no-default-features`), `cargo fmt --check`,
  `scripts/check-ipc-types.mjs` and `tsc -b` are clean.
- Not run: the default-feature `app` build (needs GTK here), and no test yet kills a helper mid-meeting end to
  end. The rule is covered in the monitor's unit tests only.

## Thresholds

All in `Thresholds::default()` in `health.rs`. `MT_HEALTH_TICK_MS` shortens the tick for tests.
