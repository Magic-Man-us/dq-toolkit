#!/usr/bin/env bash
# Build the dq binaries if missing or the source fingerprint changed — the one place that
# decides "are they current". Called from the SessionStart pre-warm and from launch-mcp.sh
# (so a respawned server runs current code); the lock stops concurrent callers double-building.
set -uo pipefail

ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
DATA="${CLAUDE_PLUGIN_DATA:-$ROOT}"
BIN="$DATA/bin"
LOG="${XDG_CACHE_HOME:-$HOME/.cache}/dq/build.log"
mkdir -p "$(dirname "$LOG")" "$DATA"

fingerprint() {
  { cat "$ROOT/Cargo.lock"; find "$ROOT/crates" \( -name '*.rs' -o -name 'Cargo.toml' \) -exec cat {} + ; } 2>/dev/null \
    | sha256sum | cut -d' ' -f1
}

# Fast path (every MCP spawn hits this, so keep it cheap): current binaries, nothing to do.
fp="$(fingerprint)"
if [ -x "$BIN/dq-mcp" ] && [ "$fp" = "$(cat "$DATA/.build-fp" 2>/dev/null || true)" ]; then
  exit 0
fi

# A build is needed. Without cargo we can't do it — succeed only if some binary already exists.
if ! command -v cargo >/dev/null 2>&1; then
  [ -x "$BIN/dq-mcp" ] && exit 0
  echo "dq-toolkit: cargo not found and no binary present — install Rust (https://rustup.rs), then reload" >&2
  exit 1
fi

# Serialize concurrent callers (pre-warm vs launcher): one builds, the rest wait then skip.
exec 9>"$DATA/.build.lock"
flock 9
fp="$(fingerprint)"
if [ -x "$BIN/dq-mcp" ] && [ "$fp" = "$(cat "$DATA/.build-fp" 2>/dev/null || true)" ]; then
  exit 0   # another caller finished the build while we held in flock
fi

mkdir -p "$BIN"
jobs="$(( $(nproc 2>/dev/null || echo 2) / 2 ))"
[ "$jobs" -lt 1 ] && jobs=1
throttle="nice -n 19"
command -v ionice >/dev/null 2>&1 && throttle="ionice -c3 $throttle"

{
  printf '\n=== %s  ensure build -j%s ===\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$jobs"
  if ( cd "$ROOT" \
        && CARGO_TARGET_DIR="$DATA/target" $throttle cargo build --release -j "$jobs" \
             -p dq-scan -p dq-sql -p dq-mcp -p dq-ingest \
        && for b in dq-scan dq-sql dq-mcp dq-ingest; do
             cp --remove-destination "$DATA/target/release/$b" "$BIN/$b"   # unlink-first: replaces a running binary
           done ); then
    printf '%s' "$fp" > "$DATA/.build-fp"
    echo "dq-toolkit: binaries current in $BIN"
  else
    echo "dq-toolkit: build FAILED — see $LOG" >&2
    exit 1
  fi
} >>"$LOG" 2>&1
