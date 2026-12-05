#!/usr/bin/env bash
# CI only: fill apps/desktop/binaries with stand-ins for the files the macOS bundle lists but a clean checkout does
# not have. The sherpa-onnx binaries and ONNX Runtime come from the OpenWhispr checkout on the development Mac
# (scripts/import-openwhispr-assets.sh); here the fake sidecars of mt-fakes take their names, and the library is an
# empty file. The result builds, bundles and runs the smoke test. It is not an app to ship.
# Files that already exist are left alone, so a real import is never overwritten.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
TRIPLE="${MT_TRIPLE:-aarch64-apple-darwin}"
OUT="$ROOT/apps/desktop/binaries"
mkdir -p "$OUT"

cargo build -p mt-fakes
cargo build -p mt-mcp --bin meetings-mcp

place() { # source name
  local dest="$OUT/$2-$TRIPLE"
  if [[ -e "$dest" ]]; then
    echo "[standin] keeping $dest"
  else
    cp "$1" "$dest"
    chmod +x "$dest"
    echo "[standin] $dest"
  fi
}

for name in sherpa-onnx-online-ws sherpa-onnx-ws sherpa-onnx-diarize; do
  place "$ROOT/target/debug/$name" "$name"
done
place "$ROOT/target/debug/meetings-mcp" meetings-mcp
# The Swift helpers are built by scripts/build-native.sh; where that has not run (Linux), the fakes stand in.
for name in macos-audio-tap macos-mic-listener macos-screen-keyframes macos-meeting-observer; do
  place "$ROOT/target/debug/$name" "$name"
done
if [[ ! -e "$OUT/libonnxruntime.dylib" ]]; then
  : > "$OUT/libonnxruntime.dylib"
  echo "[standin] $OUT/libonnxruntime.dylib (empty)"
fi
