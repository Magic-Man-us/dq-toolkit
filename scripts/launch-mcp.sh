#!/usr/bin/env bash
# Launch the dq MCP server on the current binary: ensure-binaries rebuilds if the source
# changed, so a plugin update takes effect on the next spawn instead of serving a stale binary.
# Then resolve the binary: data dir (marketplace build), plugin root bin/ (make deploy), or checkout.
DIR="$(cd "$(dirname "$0")" && pwd)"
"$DIR/ensure-binaries.sh" || true   # build-if-stale; tolerate failure and fall back to whatever exists

BIN="${CLAUDE_PLUGIN_DATA:-}/bin/dq-mcp"
[ -x "$BIN" ] || BIN="${CLAUDE_PLUGIN_ROOT:-$(cd "$DIR/.." && pwd)}/bin/dq-mcp"
if [ ! -x "$BIN" ]; then
  echo "dq-toolkit: dq-mcp unavailable — build failed or cargo missing; see ~/.cache/dq/build.log" >&2
  exit 1
fi
exec "$BIN" "$@"
