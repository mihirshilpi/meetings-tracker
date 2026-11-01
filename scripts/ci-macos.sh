#!/usr/bin/env bash
# macOS CI (BACKEND-SPEC 6.5): everything ci-linux.sh does, plus the native helpers, a debug app bundle
# (`cargo tauri build --debug`) and the smoke test.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

[[ "$(uname -s)" == "Darwin" ]] || { echo "[ci-macos] macOS only" >&2; exit 1; }

"$ROOT/scripts/ci-linux.sh"

printf '\n\033[1m[ci-macos] native helpers\033[0m\n'
"$ROOT/scripts/build-native.sh"

printf '\n\033[1m[ci-macos] cargo tauri build --debug\033[0m\n'
(cd "$ROOT/apps/desktop" && cargo tauri build --debug)

printf '\n\033[1m[ci-macos] smoke\033[0m\n'
"$ROOT/scripts/smoke-macos.sh"
