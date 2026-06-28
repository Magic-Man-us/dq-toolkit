#!/usr/bin/env bash
# CI gate: every tool the dq MCP server exposes (its live tools/list) must be taught
# in every agent that is granted the dq MCP tools. Catches the drift where a tool is
# added to dq-mcp but never added to the agent prompts (e.g. get_many, fetch).
#
#   scripts/check_agent_tools.sh        # exit 1 if any granted agent omits a live tool
#
# Needs a built dq-mcp (bin/, target/release, or target/debug) and jq.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"

bin=""
for cand in "$root/bin/dq-mcp" "$root/target/release/dq-mcp" "$root/target/debug/dq-mcp"; do
  [ -x "$cand" ] && bin="$cand" && break
done
[ -n "$bin" ] || { echo "dq-mcp binary not found - build it (cargo build -p dq-mcp or make plugin)"; exit 1; }
command -v jq >/dev/null 2>&1 || { echo "jq is required"; exit 1; }

# The live tool surface, straight from the server.
names=$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | "$bin" | jq -r '.result.tools[].name')
[ -n "$names" ] || { echo "tools/list returned no tools"; exit 1; }

fail=0
for agent in "$root"/agents/*.md; do
  # Only agents whose FRONTMATTER grants the dq MCP tools must teach them.
  awk '/^---$/{c++} c==1' "$agent" | grep -q 'mcp__plugin_dq-toolkit_dq__' || continue
  for name in $names; do
    # Match either the fully-qualified form (mcp__..._<name>) or a bare call <name>(.
    if ! grep -Eq "(mcp__plugin_dq-toolkit_dq__${name}\b|\b${name}\()" "$agent"; then
      echo "MISSING tool '${name}' in $(basename "$agent")"
      fail=1
    fi
  done
done

if [ "$fail" = 0 ]; then
  echo "ok: every dq-granted agent teaches all $(printf '%s\n' "$names" | wc -l | tr -d ' ') dq-mcp tools"
fi
exit "$fail"
