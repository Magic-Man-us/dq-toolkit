#!/usr/bin/env bash
# dq-toolkit installer (macOS/Linux). Adds the marketplace, installs the plugin, validates,
# and prints how to finish. Idempotent — safe to re-run.
set -euo pipefail

MARKETPLACE="Magic-Man-us/dq-toolkit"
PLUGIN="dq-toolkit@dq-toolkit"

need() { command -v "$1" >/dev/null 2>&1 || { printf 'error: %s not found — %s\n' "$1" "$2" >&2; exit 1; }; }
need claude "install Claude Code first (https://docs.claude.com/claude-code)"
need cargo  "install Rust (https://rustup.rs) — the plugin builds its binaries on first run"
need git    "install git"
need c++    "install a C/C++ compiler (Xcode Command Line Tools on macOS, build-essential or equivalent on Linux): the build compiles SQLite and the tokenizer"

marketplaces=$(claude plugin marketplace list --json)
if ! grep -Eq '"name"[[:space:]]*:[[:space:]]*"dq-toolkit"' <<<"$marketplaces"; then
  claude plugin marketplace add "$MARKETPLACE"
fi

installed() {
  grep -Eq '"id"[[:space:]]*:[[:space:]]*"dq-toolkit@dq-toolkit"' <<<"$1"
}

plugins=$(claude plugin list --json)
if ! installed "$plugins"; then
  claude plugin install "$PLUGIN"
  plugins=$(claude plugin list --json)
  if ! installed "$plugins"; then
    echo "Claude Code did not list $PLUGIN after installation." >&2
    exit 1
  fi
fi

cat <<'DONE'
DQ Toolkit is installed.
1. Start Claude Code in a trusted repository.
2. Run /reload-plugins after the initial build and documentation load finish.
3. Ask Claude to list DQ documentation sources and look up model_validate.
DONE
printf 'Build and indexing logs are in %s/dq/\n' "${XDG_CACHE_HOME:-$HOME/.cache}"
