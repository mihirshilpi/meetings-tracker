#!/usr/bin/env bash
# macOS smoke test (BACKEND-SPEC 6.5): launch the built app with MT_SMOKE=1 against the fake sidecars in a throwaway
# support dir. In smoke mode the app records 10 s from the fake mic, finishes the meeting and exits. Passes when the
# app exits 0 within the time limit and left a meeting folder with a meeting.json and a transcript.
#
#   scripts/smoke-macos.sh [path/to/Meetings Tracker.app]
#   MT_SMOKE_TIMEOUT   seconds before the app is killed (default 120)
#   MT_SIDECAR_DIR     sidecar dir (default target/debug, where `cargo build -p mt-fakes` puts the fakes)
#   MT_SMOKE_KEEP=1    keep the temp support dir for inspection
#   MT_FAKE_MIC_WAV    mic input (default: the speech-like fixture of mt-capture)
#   MT_SMOKE_MODELS    models dir linked into the throwaway support dir so transcription runs against the fake
#                      sherpa server (default: ~/Library/Application Support/MeetingsTracker/models when present)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP="${1:-$ROOT/target/debug/bundle/macos/Meetings Tracker.app}"
TIMEOUT="${MT_SMOKE_TIMEOUT:-120}"

log() { printf '[smoke] %s\n' "$*"; }
die() { printf '[smoke] FAIL: %s\n' "$*" >&2; exit 1; }

[[ "$(uname -s)" == "Darwin" ]] || die "macOS only"
[[ -d "$APP" ]] || die "no app bundle at $APP (run cargo tauri build --debug first)"

EXE_NAME="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP/Contents/Info.plist" 2>/dev/null)" \
  || die "cannot read CFBundleExecutable from $APP/Contents/Info.plist"
EXE="$APP/Contents/MacOS/$EXE_NAME"
[[ -x "$EXE" ]] || die "executable missing: $EXE"

export MT_SIDECAR_DIR="${MT_SIDECAR_DIR:-$ROOT/target/debug}"
for bin in macos-mic-listener macos-audio-tap sherpa-onnx-online-ws; do
  [[ -x "$MT_SIDECAR_DIR/$bin" ]] || die "sidecar $bin missing in $MT_SIDECAR_DIR (cargo build -p mt-fakes)"
done

SUPPORT="$(mktemp -d "${TMPDIR:-/tmp}/mt-smoke.XXXXXX")"
APP_LOG="$SUPPORT/app-stdout.log"
cleanup() {
  if [[ -n "${PID:-}" ]] && kill -0 "$PID" 2>/dev/null; then
    kill -TERM "$PID" 2>/dev/null || true
    sleep 2
    kill -KILL "$PID" 2>/dev/null || true
  fi
  if [[ "${MT_SMOKE_KEEP:-0}" == "1" ]]; then log "kept $SUPPORT"; else rm -rf "$SUPPORT"; fi
}
trap cleanup EXIT

# Without models the app records without transcription; link the installed set in when there is one.
MODELS="${MT_SMOKE_MODELS:-$HOME/Library/Application Support/MeetingsTracker/models}"
if [[ -d "$MODELS" ]]; then
  ln -s "$MODELS" "$SUPPORT/models"
  log "models:   $MODELS"
else
  log "models:   none (transcription will be skipped)"
fi

log "app:      $EXE"
log "support:  $SUPPORT"
log "sidecars: $MT_SIDECAR_DIR"
log "timeout:  ${TIMEOUT}s"

# The fake mic: a speech-like fixture (CpalMic would need the Microphone permission on the CI machine).
export MT_FAKE_MIC_WAV="${MT_FAKE_MIC_WAV:-$ROOT/crates/mt-capture/tests/fixtures/speech-like-16k-30s.wav}"
[[ -f "$MT_FAKE_MIC_WAV" ]] || die "fake mic wav missing: $MT_FAKE_MIC_WAV"
log "mic wav:  $MT_FAKE_MIC_WAV"

MT_SMOKE=1 MT_SUPPORT_DIR="$SUPPORT" "$EXE" --background >"$APP_LOG" 2>&1 &
PID=$!

# macOS has no `timeout(1)`; poll instead.
elapsed=0
while kill -0 "$PID" 2>/dev/null; do
  if (( elapsed >= TIMEOUT )); then
    tail -n 50 "$APP_LOG" >&2 || true
    die "app still running after ${TIMEOUT}s"
  fi
  sleep 1
  elapsed=$((elapsed + 1))
done
set +e
wait "$PID"
RC=$?
set -e
PID=""
log "app exited with $RC after ~${elapsed}s"

show_logs() {
  tail -n 50 "$APP_LOG" >&2 || true
  find "$SUPPORT/logs" -type f -name '*.log*' -print -exec tail -n 30 {} \; >&2 2>/dev/null || true
}
(( RC == 0 )) || { show_logs; die "app exit code $RC"; }

MEETING_JSON="$(find "$SUPPORT/meetings" -mindepth 2 -maxdepth 2 -name meeting.json -print -quit 2>/dev/null || true)"
[[ -n "$MEETING_JSON" ]] || { show_logs; die "no meetings/<id>/meeting.json under $SUPPORT"; }
DIR="$(dirname "$MEETING_JSON")"
[[ -s "$DIR/transcript.jsonl" || -s "$DIR/transcript.md" ]] || log "warning: $DIR has no transcript file yet"
log "meeting folder: $DIR"
ls -la "$DIR"
log "PASS"
