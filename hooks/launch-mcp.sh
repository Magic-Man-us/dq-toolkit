#!/usr/bin/env bash
set -euo pipefail

ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
"$ROOT/hooks/ensure-binaries.sh"
exec "${CLAUDE_PLUGIN_DATA:-$ROOT}/bin/dq-mcp" "$@"
