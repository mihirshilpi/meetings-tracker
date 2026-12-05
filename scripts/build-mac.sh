#!/usr/bin/env bash
# One-shot build of Meetings Tracker.app on Mihir's Mac (Apple Silicon, macOS 14.2+).
#   1. imports sherpa-onnx binaries + models from the OpenWhispr fork
#   2. compiles the Swift helpers
#   3. builds the meetings-mcp sidecar (release)
#   4. installs JS deps and builds the .app, then signs the app and every sidecar with one identity:
#      MT_SIGN_IDENTITY if set, else "Meetings Tracker Local Signing" when the login keychain has it
#      (scripts/make-signing-identity.sh creates it once), else ad hoc. Ad hoc gives every build a new identity and
#      macOS forgets the Microphone / Screen Recording / Accessibility grants each time; a stable identity keeps them.
#   5. optionally installs to /Applications (MT_INSTALL=1)
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
[[ "$(uname -s)" == "Darwin" ]] || { echo "[build-mac] macOS only" >&2; exit 1; }
TRIPLE="aarch64-apple-darwin"
BIN="$ROOT/apps/desktop/binaries"
step() { printf '\n\033[1m[build-mac] %s\033[0m\n' "$*"; }

step "signing identity"
LOCAL_SIGN_ID="Meetings Tracker Local Signing"
if [[ -n "${MT_SIGN_IDENTITY:-}" ]]; then
  SIGN_ID="$MT_SIGN_IDENTITY"
elif security find-identity -v -p codesigning 2>/dev/null | grep -q "\"$LOCAL_SIGN_ID\""; then
  SIGN_ID="$LOCAL_SIGN_ID"
else
  SIGN_ID="-"
  printf '\033[1;33m[build-mac] WARNING: no code-signing identity; signing ad hoc. macOS will drop the Microphone,\n'
  printf '[build-mac]          Screen Recording and Accessibility grants on every rebuild. Run\n'
  printf '[build-mac]          scripts/make-signing-identity.sh once to fix that.\033[0m\n'
fi
echo "[build-mac] signing identity: $SIGN_ID"

step "toolchain"
command -v cargo >/dev/null || { echo "Rust not found: install from https://rustup.rs" >&2; exit 1; }
command -v npm   >/dev/null || { echo "Node not found: install Node 20+" >&2; exit 1; }
xcrun --find swiftc >/dev/null || { echo "Xcode Command Line Tools missing: xcode-select --install" >&2; exit 1; }
rustup target list --installed 2>/dev/null | grep -q "$TRIPLE" || rustup target add "$TRIPLE"

step "import OpenWhispr assets"
OW_BIN="${OPENWHISPR_DIR:-$HOME/Documents/GitHub/dev-agent-workspace/openwhispr}/resources/bin"
if [[ -d "$OW_BIN" ]]; then
  "$ROOT/scripts/import-openwhispr-assets.sh"
elif [[ -f "$BIN/sherpa-onnx-online-ws-$TRIPLE" && -f "$BIN/sherpa-onnx-diarize-$TRIPLE" \
     && -f "$BIN/sherpa-onnx-ws-$TRIPLE" && -f "$BIN/libonnxruntime.dylib" ]]; then
  # The OpenWhispr checkout is gone from this Mac; the copies already in apps/desktop/binaries are used as they
  # are, and the models in Application Support are left alone.
  echo "[build-mac] OpenWhispr checkout not found; using the sherpa-onnx binaries already in $BIN"
else
  echo "[build-mac] no OpenWhispr checkout at $OW_BIN and no sherpa-onnx binaries in $BIN" >&2
  echo "[build-mac] copy sherpa-onnx-{online-ws,diarize,ws}-$TRIPLE and libonnxruntime.dylib there first" >&2
  exit 1
fi

step "native helpers"
"$ROOT/scripts/build-native.sh"

step "meetings-mcp sidecar"
cargo build --release -p mt-mcp --bin meetings-mcp
cp "$ROOT/target/release/meetings-mcp" "$BIN/meetings-mcp-$TRIPLE"
codesign --force --sign "$SIGN_ID" "$BIN/meetings-mcp-$TRIPLE" >/dev/null 2>&1 || true

step "frontend deps"
(cd "$ROOT/apps/desktop" && npm ci --no-audit --no-fund)

step "app bundle"
(cd "$ROOT/apps/desktop" && npx tauri build --target "$TRIPLE" --bundles app)
APP="$ROOT/target/$TRIPLE/release/bundle/macos/Meetings Tracker.app"
[[ -d "$APP" ]] || APP="$(find "$ROOT/target" -path '*bundle/macos/Meetings Tracker.app' -maxdepth 6 | head -1)"
[[ -d "$APP" ]] || { echo "[build-mac] bundle not found" >&2; exit 1; }

step "sign ($SIGN_ID)"
ENT="$ROOT/apps/desktop/src-tauri/entitlements.plist"
# Sidecars and dylibs first (nested code must be signed before the bundle that contains it), then the bundle itself.
# Everything carries the same identity, entitlements and hardened runtime so TCC sees one app across rebuilds.
MAIN_EXE="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$APP/Contents/Info.plist")"
while IFS= read -r -d '' f; do
  [[ "$(basename "$f")" == "$MAIN_EXE" ]] && continue
  file -b "$f" | grep -q 'Mach-O' || continue
  codesign --force --sign "$SIGN_ID" --entitlements "$ENT" --options runtime --timestamp=none "$f"
done < <(find "$APP/Contents/MacOS" "$APP/Contents/Frameworks" -type f -print0 2>/dev/null)
# --deep on the bundle also seals the non-code files that sit in Contents/MacOS (teams-adapter.json, log.txt), which
# a strict verify otherwise reports as unsigned subcomponents.
codesign --force --deep --sign "$SIGN_ID" --entitlements "$ENT" --options runtime --timestamp=none "$APP"
codesign --verify --deep --strict "$APP"
echo "[build-mac] built: $APP"

if [[ "${MT_INSTALL:-0}" == "1" ]]; then
  step "install to /Applications"
  rm -rf "/Applications/Meetings Tracker.app"
  ditto "$APP" "/Applications/Meetings Tracker.app"
  echo "[build-mac] installed: /Applications/Meetings Tracker.app"
fi
