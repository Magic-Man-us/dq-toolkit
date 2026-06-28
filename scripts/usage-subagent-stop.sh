#!/usr/bin/env bash
# SubagentStop (research / code-research): summarize the dq usage this research subagent
# incurred — calls, bytes returned, wall-clock — and surface a one-line note to the user.
# The fork did its searching on its own context; this shows the user that absorbed cost
# (targeted index lookups, not bulk file reads into the main conversation). No-op if the
# subagent made no dq calls.
set -uo pipefail
command -v jq >/dev/null 2>&1 || exit 0
input=$(cat)
agent=$(printf '%s' "$input" | jq -r '.agent_id // empty')
atype=$(printf '%s' "$input" | jq -r '.agent_type // empty')
[ -n "$agent" ] || exit 0

dir="${TMPDIR:-/tmp}/dq-usage"
bytes_file="$dir/$agent.bytes"
t0_file="$dir/$agent.t0"
[ -f "$bytes_file" ] || exit 0   # this subagent made no dq calls — stay silent

calls=$(wc -l < "$bytes_file" | tr -d ' ')
total=$(awk '{s+=$1} END{print s+0}' "$bytes_file")
human=$(awk -v b="$total" 'BEGIN{ if (b>=1048576) printf "%.1f MB", b/1048576; else if (b>=1024) printf "%.1f KB", b/1024; else printf "%d B", b }')

dur=""
if [ -f "$t0_file" ]; then
  dur=$(awk -v now="$(date +%s.%N)" -v t0="$(cat "$t0_file")" 'BEGIN{ d=now-t0; if (d>0) printf "%.1f", d }')
fi

case "$atype" in
  research) label="doc-search" ;;
  code-research) label="code-search" ;;
  *) label="$atype" ;;
esac

msg="📊 ${label}: ${calls} dq call$([ "$calls" = 1 ] || echo s) · ${human} returned"
[ -n "$dur" ] && msg="${msg} · ${dur}s"
msg="${msg} (on its own context, not your main thread)"

rm -f "$bytes_file" "$t0_file"
printf '{"systemMessage": %s}\n' "$(printf '%s' "$msg" | jq -Rs .)"
