#!/usr/bin/env bash
# One-shot build of Meetings Tracker.app on Mihir's Mac (Apple Silicon, macOS 14.2+).
#   1. imports sherpa-onnx binaries + models from the OpenWhispr fork
#   2. compiles the Swift helpers
#   3. builds the meetings-mcp sidecar (release)
#   4. installs JS deps and builds the signed .app (ad-hoc unless MT_SIGN_IDENTITY is set)
#   5. optionally installs to /Applications (MT_INSTALL=1)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
[[ "$(uname -s)" == "Darwin" ]] || { echo "[build-mac] macOS only" >&2; exit 1; }
TRIPLE="aarch64-apple-darwin"
BIN="$ROOT/apps/desktop/binaries"
step() { printf '\n\033[1m[build-mac] %s\033[0m\n' "$*"; }

step "toolchain"
command -v cargo >/dev/null || { echo "Rust not found: install from https://rustup.rs" >&2; exit 1; }
command -v npm   >/dev/null || { echo "Node not found: install Node 20+" >&2; exit 1; }
xcrun --find swiftc >/dev/null || { echo "Xcode Command Line Tools missing: xcode-select --install" >&2; exit 1; }
rustup target list --installed 2>/dev/null | grep -q "$TRIPLE" || rustup target add "$TRIPLE"

step "import OpenWhispr assets"
"$ROOT/scripts/import-openwhispr-assets.sh"

step "native helpers"
"$ROOT/scripts/build-native.sh"

step "meetings-mcp sidecar"
cargo build --release -p mt-mcp --bin meetings-mcp
cp "$ROOT/target/release/meetings-mcp" "$BIN/meetings-mcp-$TRIPLE"
codesign --force --sign - "$BIN/meetings-mcp-$TRIPLE" >/dev/null 2>&1 || true

step "frontend deps"
(cd "$ROOT/apps/desktop" && npm ci --no-audit --no-fund)

step "app bundle"
if [[ -n "${MT_SIGN_IDENTITY:-}" ]]; then export APPLE_SIGNING_IDENTITY="$MT_SIGN_IDENTITY"; fi
(cd "$ROOT/apps/desktop" && npx tauri build --target "$TRIPLE" --bundles app)
APP="$ROOT/target/$TRIPLE/release/bundle/macos/Meetings Tracker.app"
[[ -d "$APP" ]] || APP="$(find "$ROOT/target" -path '*bundle/macos/Meetings Tracker.app' -maxdepth 6 | head -1)"
[[ -d "$APP" ]] || { echo "[build-mac] bundle not found" >&2; exit 1; }
if [[ -z "${MT_SIGN_IDENTITY:-}" ]]; then
  codesign --force --deep --sign - --entitlements "$ROOT/apps/desktop/src-tauri/entitlements.plist" --options runtime "$APP"
fi
echo "[build-mac] built: $APP"

if [[ "${MT_INSTALL:-0}" == "1" ]]; then
  step "install to /Applications"
  rm -rf "/Applications/Meetings Tracker.app"
  ditto "$APP" "/Applications/Meetings Tracker.app"
  echo "[build-mac] installed: /Applications/Meetings Tracker.app"
fi
