#!/usr/bin/env bash
# SessionStart hook: list the doc sets searchable in code.db (kind='doc') so the
# model knows what's available. Reads the live store via dq-sql — no sidecars.
set -euo pipefail

bin_dir="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}/bin"
[ -x "$bin_dir/dq-sql" ] || exit 0
command -v jq >/dev/null 2>&1 || exit 0

rows=$("$bin_dir/dq-sql" sources --kind doc --json 2>/dev/null \
  | jq -r '.results[] | "  - \(.repo) (\(.symbols) records)"' 2>/dev/null || true)
[ -n "$rows" ] || exit 0

echo "Documentation sets searchable in dq (search with --kind doc, scope with --site <set>):"
echo "$rows"
