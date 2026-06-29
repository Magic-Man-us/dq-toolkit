#!/usr/bin/env bash
# PostToolUse: record a dq MCP call's returned size under the subagent that made it, so
# SubagentStop can total it. Self-filters on tool_name (only dq tools) and agent_id (only
# inside a subagent), so correctness doesn't depend on the hook matcher. The first dq call
# also stamps a start time, so no separate SubagentStart hook is needed. No-op without jq.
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
