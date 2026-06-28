#!/usr/bin/env bash
# SessionStart hook: refresh the code index (code.db) for the current project in
# the background, so indexing a large repo never blocks or delays session start.
#
# Gated to repos with a GitHub origin — the heuristic for "a real project worth
# indexing" rather than a scratch/throwaway directory. The
# origin URL is only read, never sent: dq-sql is local-only (rusqlite + serde, no
# http/tls in its dependency tree). It reads the repo's files and writes code.db.
#
# Output is appended to the log below, never discarded — a failed background index
# must stay diagnosable.
set -euo pipefail

# dq binaries: the persistent data dir (marketplace build), else plugin root / checkout.
BIN_DIR="${CLAUDE_PLUGIN_DATA:-}/bin"
[ -x "$BIN_DIR/dq-sql" ] || BIN_DIR="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}/bin"
BIN="$BIN_DIR/dq-sql"
PROJ="${CLAUDE_PROJECT_DIR:-$PWD}"
LOG_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/dq"
LOG="$LOG_DIR/index-bg.log"

[ -x "$BIN" ] || exit 0
git -C "$PROJ" remote get-url origin 2>/dev/null | grep -qE '[@/]github\.com[:/]' || exit 0

mkdir -p "$LOG_DIR"
printf '\n=== %s  index --repo %s ===\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$PROJ" >>"$LOG"
# Throttled: idle CPU (nice) + disk (ionice) priority and half the cores (DQ_MAX_THREADS),
# so the background index stays off the user's machine. A manual `dq-sql index` is unthrottled.
jobs="$(( $(nproc 2>/dev/null || echo 2) / 2 ))"; [ "$jobs" -lt 1 ] && jobs=1
throttle="nice -n 19"
command -v ionice >/dev/null 2>&1 && throttle="ionice -c3 $throttle"
DQ_MAX_THREADS="$jobs" nohup $throttle "$BIN" index --repo "$PROJ" >>"$LOG" 2>&1 &
