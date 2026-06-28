#!/usr/bin/env bash
# SessionStart: build the dq binaries into the plugin's persistent data directory
# (${CLAUDE_PLUGIN_DATA}/bin) on first install, and again whenever a plugin update
# changes the Rust source. A marketplace install ships the source (crates/) but no
# binaries (bin/ is gitignored), so the plugin compiles its own — once, for the
# user's own platform.
#
# Resource-friendly by design: the SessionStart hook runs this script async/detached
# (never blocks the prompt), and the build itself runs at idle priority on half the
# cores, so it stays off the user's machine. A user-initiated `dq-sql index` is
# unthrottled — only this background build and the background indexer set DQ_MAX_THREADS.
set -uo pipefail

ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
DATA="${CLAUDE_PLUGIN_DATA:-$ROOT}"
BIN="$DATA/bin"
LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/dq"
LOG="$LOG_DIR/build.log"
mkdir -p "$LOG_DIR"

# An all-Rust plugin needs a Rust toolchain to build itself.
if ! command -v cargo >/dev/null 2>&1; then
  echo "dq-toolkit: cargo (Rust toolchain) not found — install it from https://rustup.rs, then run /reload-plugins" >&2
  exit 0
fi

# Rebuild only when the binaries are missing or the source fingerprint changed — covers
# first install and any source-changing plugin update (the Rust analog of a package.json diff).
fp="$( { cat "$ROOT/Cargo.lock"; find "$ROOT/crates" \( -name '*.rs' -o -name 'Cargo.toml' \) -exec cat {} + ; } 2>/dev/null | sha256sum | cut -d' ' -f1 )"
stored="$(cat "$DATA/.build-fp" 2>/dev/null || true)"
if [ "$fp" = "$stored" ] && [ -x "$BIN/dq-mcp" ]; then
  exit 0
fi

mkdir -p "$BIN"
jobs="$(( $(nproc 2>/dev/null || echo 2) / 2 ))"
[ "$jobs" -lt 1 ] && jobs=1

# nice = idle CPU priority; ionice -c3 = idle disk priority (Linux only).
throttle="nice -n 19"
command -v ionice >/dev/null 2>&1 && throttle="ionice -c3 $throttle"

{
  printf '\n=== %s  build -j%s ===\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$jobs"
  if ( cd "$ROOT" \
        && CARGO_TARGET_DIR="$DATA/target" $throttle cargo build --release -j "$jobs" \
             -p dq-scan -p dq-sql -p dq-mcp -p dq-ingest \
        && cp "$DATA/target/release/dq-scan" "$DATA/target/release/dq-sql" \
              "$DATA/target/release/dq-mcp" "$DATA/target/release/dq-ingest" "$BIN/" ); then
    printf '%s' "$fp" > "$DATA/.build-fp"
    echo "dq-toolkit: built binaries into $BIN"
  else
    rm -f "$DATA/.build-fp"
    echo "dq-toolkit: build FAILED — see $LOG"
  fi
} >>"$LOG" 2>&1
