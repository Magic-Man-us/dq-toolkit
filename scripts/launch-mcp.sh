#!/usr/bin/env bash
# Launch the dq MCP server, ensuring it runs the CURRENT binary. ensure-binaries.sh rebuilds
# if the source fingerprint changed (no-op + instant when already current), so a source
# change — a plugin update — takes effect the next time the server spawns, instead of the
# server coming up on a stale on-disk binary. The binary is then resolved across install
# modes: the persistent data dir (marketplace build), the plugin root's bin/ (local
# `make deploy`), or a checkout's bin/.
DIR="$(cd "$(dirname "$0")" && pwd)"
"$DIR/ensure-binaries.sh" || true   # build-if-stale; tolerate failure and fall back to whatever exists

BIN="${CLAUDE_PLUGIN_DATA:-}/bin/dq-mcp"
[ -x "$BIN" ] || BIN="${CLAUDE_PLUGIN_ROOT:-$(cd "$DIR/.." && pwd)}/bin/dq-mcp"
if [ ! -x "$BIN" ]; then
  echo "dq-toolkit: dq-mcp unavailable — build failed or cargo missing; see ~/.cache/dq/build.log" >&2
  exit 1
fi
exec "$BIN" "$@"
