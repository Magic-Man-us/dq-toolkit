#!/usr/bin/env bash
# dq-toolkit installer (macOS/Linux). Adds the marketplace, installs the plugin, validates,
# and prints how to finish. Idempotent — safe to re-run.
set -uo pipefail

MARKETPLACE="Magic-Man-us/dq-toolkit"
PLUGIN="dq-toolkit@dq-toolkit"

need() { command -v "$1" >/dev/null 2>&1 || { printf 'error: %s not found — %s\n' "$1" "$2" >&2; exit 1; }; }
need claude "install Claude Code first (https://docs.claude.com/claude-code)"
need cargo  "install Rust (https://rustup.rs) — the plugin builds its binaries on first run"
need git    "install git"
need c++    "install a C/C++ compiler (Xcode Command Line Tools on macOS, build-essential or equivalent on Linux): the build compiles SQLite and the tokenizer"

printf 'Adding marketplace %s ...\n' "$MARKETPLACE"
claude plugin marketplace add "$MARKETPLACE" || true

printf 'Installing %s ...\n' "$PLUGIN"
claude plugin install "$PLUGIN" || true

printf 'Validating ...\n'
if ! claude plugin list | grep -q "dq-toolkit@dq-toolkit"; then
  printf 'error: dq-toolkit is not listed after install — see the output above\n' >&2
  exit 1
fi
printf '  ok: dq-toolkit@dq-toolkit installed\n\n'

cat <<'DONE'
Installed. To finish:
  1. Start Claude Code in any repo. The first session builds the binaries for your platform
     in the background (needs cargo; about 3 minutes — log at ~/.cache/dq/build.log), then
     loads the bundled doc sets and their search vectors (~15 s, one ~30 MB model download;
     log at ~/.cache/dq/docs-load.log).
  2. Run  /reload-plugins  once the build finishes.
  3. Ask a doc or code question — e.g. "signature of model_validate in pydantic", or
     "where is open defined" — and Claude answers from the offline index, cited.
     Add a doc set with  /resolve-doc-source <library-or-url>.
DONE
