#!/usr/bin/env bash
# PostToolUse (dq MCP tools): record one dq call's returned size under the subagent that made
# it (keyed by agent_id), so SubagentStop can total how much the agent's index lookups
# returned. One line per call. No-op outside a subagent or without jq.
set -uo pipefail
command -v jq >/dev/null 2>&1 || exit 0
input=$(cat)
agent=$(printf '%s' "$input" | jq -r '.agent_id // empty')
[ -n "$agent" ] || exit 0
dir="${TMPDIR:-/tmp}/dq-usage"
mkdir -p "$dir"
bytes=$(printf '%s' "$input" | jq -c '.tool_output' 2>/dev/null | wc -c | tr -d ' ')
printf '%s\n' "${bytes:-0}" >> "$dir/$agent.bytes"
