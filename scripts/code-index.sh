#!/usr/bin/env bash
# SessionStart hook: when inside a git repo, note that the code index (code.db)
# is queryable. Informative, not prescriptive — the agent decides when to use it.
# SessionStart adds stdout to context, so plain printing is enough.
set -euo pipefail

# dq binaries: the persistent data dir (marketplace install builds there), else the
# plugin root's bin/ (local `make deploy`) or a checkout.
BIN_DIR="${CLAUDE_PLUGIN_DATA:-}/bin"
[ -x "$BIN_DIR/dq-sql" ] || BIN_DIR="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}/bin"

# Portable bounded run: GNU `timeout` (Linux) or `gtimeout` (macOS/coreutils);
# if neither exists, run the command directly (dropping the duration arg).
run_bounded() {
  if command -v timeout >/dev/null 2>&1; then timeout "$@";
  elif command -v gtimeout >/dev/null 2>&1; then gtimeout "$@";
  else shift; "$@"; fi
}

INPUT=$(cat 2>/dev/null || true)
CWD=$(echo "$INPUT" | grep -o '"cwd":"[^"]*"' | head -1 | cut -d'"' -f4)
CWD="${CWD:-$PWD}"

git -C "$CWD" rev-parse --is-inside-work-tree >/dev/null 2>&1 || exit 0
[ -x "$BIN_DIR/dq-sql" ] || exit 0

summary=$(run_bounded 5 "$BIN_DIR/dq-sql" sources 2>/dev/null || true)
[ -n "$summary" ] || exit 0

# A fresh install has no repos yet: the current repo is indexed in the background this session.
case "$summary" in
  "0 repos"*)
    echo "dq has no code indexed yet. The current repo is being indexed in the background; dq's code tools return results once it finishes."
    exit 0 ;;
esac

cat <<EOF
Your code is indexed in dq (code.db) — query it through the dq MCP tools, not by grepping across every repo. Whole symbol bodies, exact file#Lstart-Lend.
  $summary
Scope to one repo with the tools' site arg (e.g. site="dq-toolkit").
EOF
