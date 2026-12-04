#!/usr/bin/env bash
# Frontend CI: install, type check, lint, unit tests (vitest) and the production build of apps/desktop.
# Run from anywhere; exits non-zero on the first failure.
#
#   CI_SKIP_NPM_CI=1   reuse the existing node_modules (local runs)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT/apps/desktop"

step() { printf '\n\033[1m[ci-frontend] %s\033[0m\n' "$*"; }

if [[ "${CI_SKIP_NPM_CI:-0}" != "1" ]]; then
  step "npm ci"
  npm ci --no-audit --no-fund
fi

step "type check"
npm run typecheck

step "lint"
npm run lint

step "unit tests"
npm test

step "build"
npx vite build

step "ok"
