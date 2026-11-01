#!/usr/bin/env bash
# Linux CI (BACKEND-SPEC 6.5, 7.5): format, lint, test the whole workspace against the fake sidecars, then check the
# IPC mirror. Every work package must pass this alone. Run from anywhere; exits non-zero on the first failure.
#
#   MT_FAKE_TIME_SCALE   time scale for the fakes (default 0.05: a 10 s fake meeting takes 0.5 s)
#   CI_SKIP_IPC=1        skip scripts/check-ipc-types.mjs (e.g. no node on the runner)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

export MT_SIDECAR_DIR="$ROOT/target/debug"
export MT_FAKE_TIME_SCALE="${MT_FAKE_TIME_SCALE:-0.05}"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-always}"

step() { printf '\n\033[1m[ci-linux] %s\033[0m\n' "$*"; }

step "rustfmt"
cargo fmt --all -- --check

step "build sidecar fakes into target/debug"
cargo build -p mt-fakes

step "clippy (workspace, default features)"
cargo clippy --workspace --all-targets -- -D warnings

step "clippy (app without the desktop feature)"
cargo clippy -p app --no-default-features --all-targets -- -D warnings

step "tests (workspace)"
cargo test --workspace --all-targets

step "tests (app without the desktop feature)"
cargo test -p app --no-default-features --all-targets

step "rustdoc"
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps

if [[ "${CI_SKIP_IPC:-0}" != "1" ]]; then
  step "IPC types (Rust schema vs apps/desktop/src/ipc/types.ts)"
  if command -v node >/dev/null 2>&1; then
    node "$ROOT/scripts/check-ipc-types.mjs"
  else
    echo "[ci-linux] node not found; set CI_SKIP_IPC=1 to skip this step deliberately" >&2
    exit 1
  fi
fi

step "ok"
