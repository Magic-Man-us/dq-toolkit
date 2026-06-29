#!/usr/bin/env bash
# PostToolUse: tally a dq call's returned size per subagent, for SubagentStop to total.
# Self-filters on tool_name + agent_id (no dependence on the matcher); first call stamps start.
set -uo pipefail
command -v jq >/dev/null 2>&1 || exit 0
input=$(cat)
tool=$(printf '%s' "$input" | jq -r '.tool_name // empty')
case "$tool" in mcp__plugin_dq-toolkit_dq__*) ;; *) exit 0 ;; esac
agent=$(printf '%s' "$input" | jq -r '.agent_id // empty')
[ -n "$agent" ] || exit 0
dir="${TMPDIR:-/tmp}/dq-usage"
mkdir -p "$dir"
[ -f "$dir/$agent.t0" ] || date +%s.%N > "$dir/$agent.t0"   # first dq call marks the start
# Returned size: the tool result is an array of {type,text} content blocks under tool_response.
bytes=$(printf '%s' "$input" | jq -r '[.tool_response[]?|.text|utf8bytelength]|add // 0' 2>/dev/null)
printf '%s\n' "${bytes:-0}" >> "$dir/$agent.bytes"
