#!/usr/bin/env bash
# SubagentStart (research / code-research): stamp the subagent's start time, keyed by its
# agent_id, so SubagentStop can report how long the research ran. No-op without jq or agent_id.
set -uo pipefail
command -v jq >/dev/null 2>&1 || exit 0
input=$(cat)
agent=$(printf '%s' "$input" | jq -r '.agent_id // empty')
[ -n "$agent" ] || exit 0
dir="${TMPDIR:-/tmp}/dq-usage"
mkdir -p "$dir"
date +%s.%N > "$dir/$agent.t0"
