#!/usr/bin/env bash
# Launch the dq MCP server, resolving the binary across install modes: the
# persistent data dir (where build-binaries.sh puts it on a marketplace install),
# the plugin root's bin/ (local `make deploy`), or a checkout's bin/.
BIN="${CLAUDE_PLUGIN_DATA:-}/bin/dq-mcp"
[ -x "$BIN" ] || BIN="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}/bin/dq-mcp"
if [ ! -x "$BIN" ]; then
  echo "dq-toolkit: dq-mcp not built yet — the SessionStart build is still running or cargo is missing; run /reload-plugins once it finishes." >&2
  exit 1
fi
exec "$BIN" "$@"
