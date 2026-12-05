#!/usr/bin/env bash
# Compile the Swift sidecar helpers for Apple Silicon and place them where Tauri
# expects externalBin sidecars: apps/desktop/binaries/<name>-aarch64-apple-darwin
# Run on the Mac. Requires Xcode Command Line Tools (xcrun swiftc).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="$ROOT/apps/desktop/binaries"
CACHE="$ROOT/target/swift-module-cache"
mkdir -p "$OUT" "$CACHE"
TRIPLE="aarch64-apple-darwin"

build() { # name source target frameworks...
  local name="$1" src="$2" target="$3"; shift 3
  local args=()
  for f in "$@"; do args+=(-framework "$f"); done
  echo "[native] building $name"
  xcrun swiftc "$src" -O -target "$target" -module-cache-path "$CACHE" -o "$OUT/$name-$TRIPLE" "${args[@]}"
  codesign --force --sign - "$OUT/$name-$TRIPLE" >/dev/null 2>&1 || true
}

build macos-audio-tap        "$ROOT/native/audio-tap/macos-audio-tap.swift"             arm64-apple-macosx14.2 CoreAudio AudioToolbox AVFoundation Foundation
build macos-screen-keyframes "$ROOT/native/screen-frames/macos-screen-keyframes.swift"  arm64-apple-macosx14.0 ScreenCaptureKit CoreGraphics ImageIO UniformTypeIdentifiers Foundation
build macos-frame-ocr        "$ROOT/native/frame-ocr/macos-frame-ocr.swift"             arm64-apple-macosx14.0 Vision CoreGraphics CoreText ImageIO Foundation
build macos-mic-listener     "$ROOT/native/mic-listener/macos-mic-listener.swift"       arm64-apple-macosx14.0 CoreAudio Foundation
build macos-meeting-observer "$ROOT/native/meeting-observer/macos-meeting-observer.swift" arm64-apple-macosx14.0 AppKit ApplicationServices CoreGraphics Foundation
build macos-calendar-events "$ROOT/native/calendar/macos-calendar-events.swift"         arm64-apple-macosx14.0 EventKit Foundation
# The observer reads its Teams string tables from --adapter <path>; keep a copy beside
# the dev binaries so `--adapter "$OUT/teams-adapter.json"` works without a bundle.
cp "$ROOT/native/meeting-observer/teams-adapter.json" "$OUT/teams-adapter.json"
echo "[native] done -> $OUT"
