#!/usr/bin/env bash
# SubagentStop: summarize the dq usage a research subagent incurred — calls, bytes
# returned, wall-clock since its first dq call — and surface a one-line note to the user,
# plus a persistent line in ~/.cache/dq/usage.log. Self-filters: only subagents that made
# dq calls (a .bytes file exists) produce output; everything else stays silent and just
# cleans up. So the hook matcher can be broad. No-op without jq.
set -uo pipefail
command -v jq >/dev/null 2>&1 || exit 0
input=$(cat)
agent=$(printf '%s' "$input" | jq -r '.agent_id // empty')
atype=$(printf '%s' "$input" | jq -r '.agent_type // empty')
[ -n "$agent" ] || exit 0

dir="${TMPDIR:-/tmp}/dq-usage"
bytes_file="$dir/$agent.bytes"
t0_file="$dir/$agent.t0"
[ -f "$bytes_file" ] || { rm -f "$t0_file"; exit 0; }   # no dq calls — clear stray start, stay silent

calls=$(wc -l < "$bytes_file" | tr -d ' ')
total=$(awk '{s+=$1} END{print s+0}' "$bytes_file")
human=$(awk -v b="$total" 'BEGIN{ if (b>=1048576) printf "%.1f MB", b/1048576; else if (b>=1024) printf "%.1f KB", b/1024; else printf "%d B", b }')

dur=""
[ -f "$t0_file" ] && dur=$(awk -v now="$(date +%s.%N)" -v t0="$(cat "$t0_file")" 'BEGIN{ d=now-t0; if (d>0) printf "%.1f", d }')

case "$atype" in
  *code-research*) label="code-search" ;;
  *research*) label="doc-search" ;;
  *) label="${atype:-research}" ;;
esac

msg="📊 ${label}: ${calls} dq call$([ "$calls" = 1 ] || echo s) · ${human} returned"
[ -n "$dur" ] && msg="${msg} · ${dur}s"
msg="${msg} (on its own context, not your main thread)"

rm -f "$bytes_file" "$t0_file"
log="${XDG_CACHE_HOME:-$HOME/.cache}/dq/usage.log"
mkdir -p "$(dirname "$log")"
printf '%s  %s\n' "$(date -Iseconds)" "$msg" >> "$log"
printf '{"systemMessage": %s}\n' "$(printf '%s' "$msg" | jq -Rs .)"
