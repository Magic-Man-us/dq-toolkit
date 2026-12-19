#!/usr/bin/env bash
set -euo pipefail

ROOT="${CLAUDE_PLUGIN_ROOT:-$(cd "$(dirname "$0")/.." && pwd)}"
DATA="${CLAUDE_PLUGIN_DATA:-$ROOT}"
BIN="$DATA/bin"
LOG="${XDG_CACHE_HOME:-$HOME/.cache}/dq/build.log"
commands=(dq-scan dq-sql dq-mcp dq-ingest)
hash=(sha256sum)
command -v sha256sum >/dev/null 2>&1 || hash=(shasum -a 256)

fingerprint() (
  cd "$ROOT"
  {
    cat Cargo.toml Cargo.lock
    find crates \( -name '*.rs' -o -name Cargo.toml -o -name '*.py' \) -type f -print |
      LC_ALL=C sort | while IFS= read -r file; do
        printf '%s\0' "$file"
        cat "$file"
      done
  } | "${hash[@]}" | cut -d' ' -f1
)

current() {
  local name
  for name in "${commands[@]}"; do
    [ -x "$BIN/$name" ] || return 1
  done
  [ -s "$DATA/.build-fp" ] && [ "$fp" = "$(cat "$DATA/.build-fp")" ]
}

fp="$(fingerprint)"
case "${1:-}" in
  --fingerprint) printf '%s\n' "$fp"; exit 0 ;;
  --check) current; exit $? ;;
esac
if current; then exit 0; fi
command -v cargo >/dev/null 2>&1 || {
  echo "DQ needs Cargo to build missing or outdated commands. Install Rust and reload the plugin." >&2
  exit 1
}

mkdir -p "$(dirname "$LOG")" "$BIN"
exec 9>"$DATA/.build.lock"
if command -v flock >/dev/null 2>&1; then flock 9; fi
if current; then exit 0; fi

jobs="$(( $(nproc 2>/dev/null || echo 2) / 2 ))"
if [ "$jobs" -lt 1 ]; then jobs=1; fi
throttle=(nice -n 19)
if command -v ionice >/dev/null 2>&1; then throttle=(ionice -c3 "${throttle[@]}"); fi

cd "$ROOT"
printf '\n=== %s build -j%s ===\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$jobs" >>"$LOG"
if ! CARGO_TARGET_DIR="$DATA/target" "${throttle[@]}" cargo build --workspace --bins --release --locked -j "$jobs" >>"$LOG" 2>&1; then
  echo "DQ build failed. See $LOG" >&2
  exit 1
fi
# A running server may still hold the previous executable open.
for name in "${commands[@]}"; do
  cp "$DATA/target/release/$name" "$BIN/.$name.$$"
  mv -f "$BIN/.$name.$$" "$BIN/$name"
done
printf '%s\n' "$fp" > "$DATA/.build-fp"
