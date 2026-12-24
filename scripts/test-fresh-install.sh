#!/usr/bin/env bash
# End-to-end check of a fresh plugin install: stage the working tree as an installed plugin with
# an empty home, data dir and index, run the SessionStart hooks the way Claude Code does, and
# assert the first session ends with the bundled docs loaded and embedded.
#
# Usage: scripts/test-fresh-install.sh [binary-dir]   (default: target/release, else target/debug)
# Needs network once per run for the embedding-model download.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/.." && pwd)"
SRC_BIN="${1:-}"
if [ -z "$SRC_BIN" ]; then
  SRC_BIN="$REPO/target/release"
  [ -x "$SRC_BIN/dq-sql" ] || SRC_BIN="$REPO/target/debug"
fi
for b in dq-scan dq-sql dq-mcp dq-ingest; do
  [ -x "$SRC_BIN/$b" ] || { echo "missing $SRC_BIN/$b — build first (cargo build --workspace)"; exit 1; }
done

python3 - "$REPO/.claude-plugin/plugin.json" "$SRC_BIN/dq-mcp" <<'PYTHON'
import json
import subprocess
import sys

with open(sys.argv[1]) as manifest:
    version = json.load(manifest)["version"]
request = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
reply = subprocess.check_output([sys.argv[2]], input=json.dumps(request) + "\n", text=True, timeout=10)
actual = json.loads(reply)["result"]["serverInfo"]["version"]
if actual != version:
    sys.exit(f"MCP version {actual} differs from plugin version {version}")
PYTHON

T="$(mktemp -d)"
# Cleanup must not decide the result: under `set -e` a failing EXIT trap turns a pass into exit 1.
trap 'rm -rf "$T" 2>/dev/null || true' EXIT
fail() { echo "FAIL: $*"; [ -f "$T/home/.cache/dq/docs-load.log" ] && tail -20 "$T/home/.cache/dq/docs-load.log"; exit 1; }
pass() { echo "ok: $*"; }

# The plugin as a marketplace install sees it: the working tree minus ignored files (no target/ or bin/).
mkdir -p "$T/plugin" "$T/data/bin" "$T/home" "$T/project"
(cd "$REPO" && git ls-files -z --cached --others --exclude-standard | while IFS= read -r -d '' file; do
  if [ -f "$file" ]; then printf '%s\0' "$file"; fi
done | tar --null -T - -cf -) | tar -xf - -C "$T/plugin"
export HOME="$T/home" XDG_CACHE_HOME="$T/home/.cache" XDG_DATA_HOME="$T/home/.local/share"
export CLAUDE_PLUGIN_ROOT="$T/plugin" CLAUDE_PLUGIN_DATA="$T/data" CLAUDE_PROJECT_DIR="$T/project"
# The minimal MCP environment below also uses the disposable HOME for its model cache.
unset DQ_DOCS_ROOT DQ_SEARCH_MODE DQ_EMBED_MODEL HF_HOME DQ_FEEDBACK
# Local offline runs can seed the same cache the installer would download.
hub="$HOME/.cache/huggingface/hub/models--minishlab--potion-base-8M"
if [ -n "${DQ_TEST_MODEL_CACHE:-}" ]; then
  mkdir -p "$(dirname "$hub")"
  cp -a "$DQ_TEST_MODEL_CACHE" "$hub"
fi
S="$T/plugin/hooks"

# Install prebuilt binaries with the fingerprint ensure-binaries.sh expects, so it takes its
# fast path instead of a multi-minute release build.
for b in dq-scan dq-sql dq-mcp dq-ingest; do cp "$SRC_BIN/$b" "$T/data/bin/$b"; done
"$S/ensure-binaries.sh" --fingerprint > "$T/data/.build-fp"
"$S/ensure-binaries.sh" || fail "ensure-binaries.sh"
[ ! -d "$T/data/target" ] || fail "ensure-binaries.sh rebuilt instead of taking its fast path"
pass "binaries current"
mv "$T/data/bin/dq-scan" "$T/data/dq-scan"
if PATH=/usr/bin:/bin "$S/ensure-binaries.sh" --check; then fail "partial binary set accepted"; fi
mv "$T/data/dq-scan" "$T/data/bin/dq-scan"
printf '\n' >> "$T/plugin/Cargo.toml"
if "$S/ensure-binaries.sh" --check; then fail "workspace manifest change missed"; fi
cp "$REPO/Cargo.toml" "$T/plugin/Cargo.toml"
"$S/ensure-binaries.sh" --check || fail "restored workspace was not recognized"
pass "missing command and workspace changes invalidate the build"

git -C "$T/project" init -q
DQ="$T/data/bin/dq-sql"

# First session, before anything is indexed or loaded.
msg="$(echo "{\"cwd\":\"$T/project\"}" | "$S/code-index.sh")"
case "$msg" in *"no code indexed yet"*) pass "empty code index reported honestly" ;; *) fail "code-index.sh said: $msg" ;; esac
msg="$("$S/doc-catalog.sh")"
case "$msg" in *"loading in the background"*) pass "doc catalog reports docs loading" ;; *) fail "doc-catalog.sh said: $msg" ;; esac

# The docs load (run inline here; the hook detaches it).
out="$(DQ_DOCS_FOREGROUND=1 "$S/doc-load-bg.sh")" || fail "doc-load-bg.sh: $out"
case "$out" in *"docs current"*) ;; *) fail "docs load incomplete: $out" ;; esac
"$DQ" sources --kind doc --json | grep -q '"repo"' || fail "no doc sets after load"
mode="$("$DQ" search "persist agent state to disk" --site strands -k 1 --json \
  | sed -n 's/.*"mode":"\([a-z]*\)".*/\1/p')"
[ "$mode" = "hybrid" ] || fail "search ran in mode '$mode', expected hybrid"
pass "docs loaded and embedded (hybrid search)"
if [ "${DQ_VERIFY_RELIABILITY:-0}" = 1 ]; then
  snapshot="$hub/snapshots/$(cat "$hub/refs/main")"
  [ -f "$snapshot/model.safetensors" ] || fail "model missing for regression tests"
  PATH="$T/data/bin:$PATH" DQ_EMBED_MODEL="$snapshot" python3 "$REPO/tests/test_reliability.py"
  pass "isolated reliability regressions"
fi
msg="$("$S/doc-catalog.sh")"
case "$msg" in *"- strands ("*) pass "doc catalog lists the sets" ;; *) fail "doc-catalog.sh said: $msg" ;; esac

# The MCP server as Claude Code starts it: through launch-mcp.sh, with only the plugin env and a
# minimal PATH (no dq-sql on it). The marketplace layout has no bin/ under the plugin root.
[ ! -e "$T/plugin/bin/dq-sql" ] || fail "staged plugin root unexpectedly has bin/dq-sql"
reply="$(printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}' \
  '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"search_index","arguments":{"query":"model_validate","kind":"doc","limit":1}}}' \
  | env -i PATH=/usr/bin:/bin HOME="$HOME" XDG_CACHE_HOME="$XDG_CACHE_HOME" XDG_DATA_HOME="$XDG_DATA_HOME" \
      CLAUDE_PLUGIN_ROOT="$CLAUDE_PLUGIN_ROOT" CLAUDE_PLUGIN_DATA="$CLAUDE_PLUGIN_DATA" \
      "$S/launch-mcp.sh" 2>&1 | grep '"id":2')" || fail "no reply from the MCP server"
case "$reply" in
  *'"isError":true'*) fail "MCP search_index failed: $reply" ;;
  *'mode'*'hybrid'*) pass "MCP server answers search_index (hybrid)" ;;
  *) fail "unexpected MCP reply: $reply" ;;
esac

# An opt-in CI check uses the same temporary public index and local model.
if [ "${DQ_VERIFY_QUALITY:-0}" = 1 ]; then
  for suite in search_eval pydantic_intents pydantic_identifiers; do
    for strategy in baseline ranked; do
      extra=()
      if [ "$strategy" = ranked ]; then extra=(--rerank); fi
      python3 "$REPO/scripts/bench_mcp.py" --bin-dir "$T/data/bin" --data-home "$XDG_DATA_HOME" \
        --suite "$suite" --check-quality "${extra[@]}" || fail "retrieval quality $suite $strategy"
    done
  done
  pass "retrieval quality on all public suites"
fi

# Next session, nothing changed: no reload.
out="$(DQ_DOCS_FOREGROUND=1 "$S/doc-load-bg.sh")" || fail "second doc-load-bg.sh"
[ -z "$out" ] || fail "unchanged docs were reloaded: $out"
pass "unchanged docs are not reloaded"

# A plugin update that changes the doc sets reloads them.
printf '\n# changed by test-fresh-install\n' >> "$T/plugin/config/doc_sets.toml"
out="$(DQ_DOCS_FOREGROUND=1 "$S/doc-load-bg.sh")" || fail "doc-load-bg.sh after change"
case "$out" in *"docs current"*) pass "changed doc sets are reloaded" ;; *) fail "no reload after change: $out" ;; esac

# The detached hook returns at once and leaves the load to finish in the background.
start=$SECONDS
"$S/doc-load-bg.sh" || fail "detached doc-load-bg.sh"
[ $((SECONDS - start)) -le 2 ] || fail "the hook blocked session start"
pass "hook returns immediately"
# The detached load isn't our child, so `wait` can't see it: poll until it exits, then clean up.
for _ in $(seq 120); do
  pgrep -f "$S/doc-load-bg.sh" >/dev/null 2>&1 || break
  sleep 1
done
! pgrep -f "$S/doc-load-bg.sh" >/dev/null 2>&1 || fail "the detached docs load did not finish within 120 s"
echo "fresh install: all checks passed"
