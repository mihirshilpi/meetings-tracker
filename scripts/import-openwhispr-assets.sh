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

cp -L "$BIN/sherpa-onnx-online-ws-darwin-arm64" "$OUT/sherpa-onnx-online-ws-$TRIPLE"
cp -L "$BIN/sherpa-onnx-diarize-darwin-arm64"   "$OUT/sherpa-onnx-diarize-$TRIPLE"
cp -L "$BIN/sherpa-onnx-ws-darwin-arm64"        "$OUT/sherpa-onnx-ws-$TRIPLE"
cp -L "$BIN/libonnxruntime.dylib"               "$OUT/libonnxruntime.dylib"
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
if [ -d "$DIAR_SRC" ]; then
  ln -sfn "$DIAR_SRC/sherpa-onnx-pyannote-segmentation-3-0" "$MODELS/diarization/sherpa-onnx-pyannote-segmentation-3-0"
  ln -sfn "$DIAR_SRC/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx" "$MODELS/diarization/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx"
  ln -sfn "$DIAR_SRC/silero_vad.onnx" "$MODELS/diarization/silero_vad.onnx"
  echo "[assets] linked diarization models"
else
  echo "[assets] WARNING: diarization models not found" >&2
fi
echo "[assets] done"
