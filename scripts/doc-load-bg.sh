#!/usr/bin/env bash
# SessionStart hook: load the shipped doc sets (config/doc_sets.toml + data/*.jsonl) into
# code.db and embed them, in the background, whenever they or the binaries changed since the
# last successful load, or the store has no docs. Without this a fresh install has the binaries
# and the current repo indexed, but no documentation, and a plugin update never reloads it.
#
# The load runs after ensure-binaries.sh (which waits on the build lock), so on the very first
# session it starts once the build finishes. The reload is one transaction: a running session
# keeps reading the previous docs until it commits. A load whose embedding step was skipped
# (no network for the one-time model download, say) is not recorded, so the next session retries.
#
# DQ_DOCS_FOREGROUND=1 runs the load inline and returns its status (used by the install test).
set -uo pipefail

SCRIPTS="$(cd "$(dirname "$0")" && pwd)"
ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$SCRIPTS/.." && pwd)}"
DATA="${CLAUDE_PLUGIN_DATA:-$ROOT}"
LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/dq"
LOG="$LOG_DIR/docs-load.log"

if command -v sha256sum >/dev/null 2>&1; then SHA256="sha256sum"; else SHA256="shasum -a 256"; fi

# What the loaded docs depend on: the manifest, the shipped records, and the binaries' source.
docs_fingerprint() {
  { cat "$ROOT/config/doc_sets.toml" "$ROOT"/data/*.jsonl; cat "$DATA/.build-fp"; } 2>/dev/null \
    | $SHA256 | cut -d' ' -f1
}

load() {
  "$SCRIPTS/ensure-binaries.sh" || { echo "dq-toolkit: binaries unavailable — docs not loaded"; return 1; }
  local bin="$DATA/bin/dq-sql"
  [ -x "$bin" ] || bin="$ROOT/bin/dq-sql"
  [ -x "$bin" ] || { echo "dq-toolkit: dq-sql not found — docs not loaded"; return 1; }

  # One loader at a time across concurrent sessions; the re-check below skips a finished load.
  exec 8>"$DATA/.docs.lock"
  command -v flock >/dev/null 2>&1 && flock 8

  local fp have
  fp="$(docs_fingerprint)"
  have="$("$bin" sources --kind doc --json 2>/dev/null || true)"
  if [ "$fp" = "$(cat "$DATA/.docs-fp" 2>/dev/null || true)" ] && printf '%s' "$have" | grep -q '"repo"'; then
    return 0
  fi

  local jobs throttle out
  jobs="$(( $(nproc 2>/dev/null || echo 2) / 2 ))"; [ "$jobs" -lt 1 ] && jobs=1
  throttle="nice -n 19"
  command -v ionice >/dev/null 2>&1 && throttle="ionice -c3 $throttle"
  out="$(DQ_MAX_THREADS="$jobs" $throttle "$bin" rebuild --docs-only --docs-root "$ROOT" 2>&1)" || {
    printf '%s\n' "$out"; echo "dq-toolkit: docs load FAILED"; return 1;
  }
  printf '%s\n' "$out"
  if printf '%s' "$out" | grep -q "doc vectors skipped"; then
    echo "dq-toolkit: docs loaded without vectors — will retry embedding next session"
    return 0
  fi
  printf '%s' "$fp" > "$DATA/.docs-fp"
  echo "dq-toolkit: docs current"
}

mkdir -p "$LOG_DIR" "$DATA"
if [ "${DQ_DOCS_FOREGROUND:-}" = "1" ]; then
  load
  exit $?
fi
printf '\n=== %s  docs load ===\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" >>"$LOG"
# Re-run this script detached in foreground mode, so session start never waits on the load.
DQ_DOCS_FOREGROUND=1 nohup "$SCRIPTS/doc-load-bg.sh" </dev/null >>"$LOG" 2>&1 &
exit 0
