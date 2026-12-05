#!/usr/bin/env bash
# Copy the prebuilt sherpa-onnx binaries + ONNX Runtime from Mihir's OpenWhispr fork
# into apps/desktop/binaries, and link the Orukeet + diarization models into the
# app's models directory. Run on the Mac once.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OW="${OPENWHISPR_DIR:-$HOME/Documents/GitHub/dev-agent-workspace/openwhispr}"
BIN="$OW/resources/bin"
OUT="$ROOT/apps/desktop/binaries"
MODELS="${MEETINGS_TRACKER_MODELS:-$HOME/Library/Application Support/MeetingsTracker/models}"
TRIPLE="aarch64-apple-darwin"
mkdir -p "$OUT" "$MODELS/diarization"

# Where the prebuilt binaries come from, first that has them: the OpenWhispr checkout, then what an earlier run left
# in apps/desktop/binaries, then the installed app. The OpenWhispr folder went away when Documents was moved on
# 2026-11-27; the installed app then held the only copies.
INSTALLED="/Applications/Meetings Tracker.app/Contents/MacOS"
fetch() { # <name in OpenWhispr> <name in the app bundle> <destination>
  if [ -f "$BIN/$1" ]; then
    cp -L "$BIN/$1" "$3"
  elif [ -f "$3" ]; then
    echo "[assets] keeping existing $(basename "$3")"
  elif [ -f "$INSTALLED/$2" ]; then
    cp -L "$INSTALLED/$2" "$3"
    echo "[assets] took $(basename "$3") from the installed app"
  else
    echo "[assets] ERROR: $1 not found in $BIN, $OUT or $INSTALLED" >&2
    exit 1
  fi
}
fetch sherpa-onnx-online-ws-darwin-arm64 sherpa-onnx-online-ws "$OUT/sherpa-onnx-online-ws-$TRIPLE"
fetch sherpa-onnx-diarize-darwin-arm64   sherpa-onnx-diarize   "$OUT/sherpa-onnx-diarize-$TRIPLE"
fetch sherpa-onnx-ws-darwin-arm64        sherpa-onnx-ws        "$OUT/sherpa-onnx-ws-$TRIPLE"
fetch libonnxruntime.dylib               libonnxruntime.dylib  "$OUT/libonnxruntime.dylib"
for f in "$OUT/sherpa-onnx-online-ws-$TRIPLE" "$OUT/sherpa-onnx-diarize-$TRIPLE" "$OUT/sherpa-onnx-ws-$TRIPLE" "$OUT/libonnxruntime.dylib"; do
  chmod +x "$f"; codesign --force --sign - "$f" >/dev/null 2>&1 || true
done

ORUKEET_SRC="$HOME/.cache/openwhispr/parakeet-models/orukeet-v0.1.0"
if [ -d "$ORUKEET_SRC" ]; then
  ln -sfn "$ORUKEET_SRC" "$MODELS/orukeet-v0.1.0"
  echo "[assets] linked Orukeet model -> $MODELS/orukeet-v0.1.0"
else
  echo "[assets] WARNING: Orukeet model not found at $ORUKEET_SRC" >&2
fi
DIAR_SRC="$BIN/diarization-models"
[ -d "$DIAR_SRC" ] || DIAR_SRC="$HOME/.cache/openwhispr/diarization-models"
# Link a model only where nothing real is installed: models copied or downloaded into the app's folder must not be
# replaced by a link into a folder that can move (every meeting from 2026-11-30 to 2026-12-03 went without speaker
# separation because these links dangled).
link_model() { # <source> <destination>
  if [ -e "$2" ] && [ ! -L "$2" ]; then
    echo "[assets] keeping installed $(basename "$2")"
  elif [ -e "$1" ]; then
    ln -sfn "$1" "$2"
  else
    echo "[assets] WARNING: $(basename "$2") not found at $1" >&2
  fi
}
if [ -d "$DIAR_SRC" ]; then
  for m in sherpa-onnx-pyannote-segmentation-3-0 3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx silero_vad.onnx; do
    link_model "$DIAR_SRC/$m" "$MODELS/diarization/$m"
  done
  echo "[assets] diarization models checked"
elif [ -f "$MODELS/diarization/sherpa-onnx-pyannote-segmentation-3-0/model.onnx" ]; then
  echo "[assets] diarization models already installed"
else
  echo "[assets] WARNING: diarization models not found; see docs/reference/speaker-diarization.md for the download URLs" >&2
fi
echo "[assets] done"
