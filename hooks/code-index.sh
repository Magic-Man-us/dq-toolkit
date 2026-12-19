#!/usr/bin/env bash
# SessionStart hook: when inside a git repo, note that the code index (code.db)
# is queryable. Informative, not prescriptive — the agent decides when to use it.
# SessionStart adds stdout to context, so plain printing is enough.
set -euo pipefail

ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
BIN_DIR="${CLAUDE_PLUGIN_DATA:-$ROOT}/bin"

# Portable bounded run: GNU `timeout` (Linux) or `gtimeout` (macOS/coreutils);
# if neither exists, run the command directly (dropping the duration arg).
run_bounded() {
  if command -v timeout >/dev/null 2>&1; then timeout "$@";
  elif command -v gtimeout >/dev/null 2>&1; then gtimeout "$@";
  else shift; "$@"; fi
}

CWD="${CLAUDE_PROJECT_DIR:-$PWD}"
git -C "$CWD" rev-parse --is-inside-work-tree >/dev/null 2>&1 || exit 0
[ -x "$BIN_DIR/dq-sql" ] || exit 0

summary=$(run_bounded 5 "$BIN_DIR/dq-sql" sources 2>/dev/null || true)
[ -n "$summary" ] || exit 0

case "$summary" in
  "0 repos"*)
    echo "DQ has no code indexed yet. Check list_repos after startup or run dq-sql index --repo . from the project root."
    exit 0 ;;
esac

printf 'DQ code index\n  %s\nScope queries with the site argument.\n' "$summary"
