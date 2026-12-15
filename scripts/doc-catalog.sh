#!/usr/bin/env bash
# SessionStart hook: list the doc sets searchable in code.db (kind='doc') so the
# model knows what's available. Reads the live store via dq-sql — no sidecars.
set -euo pipefail

# dq binaries: the persistent data dir (marketplace build), else plugin root / checkout.
bin_dir="${CLAUDE_PLUGIN_DATA:-}/bin"
[ -x "$bin_dir/dq-sql" ] || bin_dir="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}/bin"
[ -x "$bin_dir/dq-sql" ] || exit 0

if command -v jq >/dev/null 2>&1; then
  rows=$("$bin_dir/dq-sql" sources --kind doc --json 2>/dev/null \
    | jq -r '.results[] | "  - \(.repo) (\(.symbols) records)"' 2>/dev/null || true)
else
  # Without jq, read the plain table: skip its two header lines.
  rows=$("$bin_dir/dq-sql" sources --kind doc 2>/dev/null \
    | awk 'NR > 2 && NF >= 2 { printf "  - %s (%s records)\n", $1, $2 }' || true)
fi
if [ -z "$rows" ]; then
  echo "dq's documentation sets are loading in the background (first session or after an update); doc search returns results once that finishes."
  exit 0
fi

echo "Documentation sets searchable in dq (search with --kind doc, scope with --site <set>):"
echo "$rows"
