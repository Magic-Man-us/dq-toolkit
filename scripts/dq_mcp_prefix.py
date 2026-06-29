#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pydantic>=2"]
# ///
"""Single source of truth for the dq MCP tool prefix, with a codemod and a drift gate.

Claude Code names a plugin MCP server's tools `mcp__plugin_<plugin>_<server>__<tool>`
(observed live: `mcp__plugin_dq-toolkit_dq__explore_symbol`). Those names are sprayed across
agents/ and skills/ as plain text. This script derives the one true prefix from
.claude-plugin/plugin.json so it is never hand-maintained, then either checks for
drift or rewrites every reference to match.

  uv run scripts/dq_mcp_prefix.py            # print the canonical prefix
  uv run scripts/dq_mcp_prefix.py --check    # exit 1 if any reference is stale (CI gate)
  uv run scripts/dq_mcp_prefix.py --migrate  # rewrite every stale reference in place

Rename a server in plugin.json -> --check fails -> --migrate fixes every doc at once.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path
from typing import Annotated, Literal

from pydantic import BaseModel, ConfigDict, Field

_ROOT = Path(__file__).resolve().parent.parent
_MANIFEST = _ROOT / ".claude-plugin" / "plugin.json"
_SCAN_DIRS = ("agents", "skills")

# A dq MCP reference as it appears in source: the literal prefix up to and including
# the `__` before the tool name, then either a tool name or the `*` wildcard. The
# prefix body (`plugin_<plugin>_<server>`) is captured loosely so a STALE prefix still
# matches and gets reported / rewritten.
_REFERENCE = re.compile(r"mcp__plugin_[A-Za-z0-9_-]+?__(?P<tail>[A-Za-z0-9_]+|\*)")

PluginName = Annotated[str, Field(min_length=1, examples=["dq-toolkit"])]
ServerKey = Annotated[str, Field(min_length=1, examples=["dq"])]
McpPrefix = Annotated[str, Field(examples=["mcp__plugin_dq-toolkit_dq__"])]
Mode = Literal["print", "check", "migrate"]


class PluginManifest(BaseModel):
    """The fields of .claude-plugin/plugin.json this codemod reads."""

    model_config = ConfigDict(extra="ignore")

    name: PluginName
    mcp_servers: dict[ServerKey, object] = Field(alias="mcpServers")

    @property
    def mcp_prefix(self) -> McpPrefix:
        """The `mcp__plugin_<plugin>_<server>__` prefix Claude Code assigns this plugin's tools."""
        if len(self.mcp_servers) != 1:
            raise ValueError(
                f"{_MANIFEST}: expected exactly one mcpServers entry, found "
                f"{sorted(self.mcp_servers)} — extend this script to disambiguate"
            )
        server = next(iter(self.mcp_servers))
        return f"mcp__plugin_{self.name}_{server}__"


def canonical_prefix() -> McpPrefix:
    manifest = PluginManifest.model_validate_json(_MANIFEST.read_bytes())
    return manifest.mcp_prefix


def source_files() -> list[Path]:
    return sorted(
        path
        for d in _SCAN_DIRS
        for path in (_ROOT / d).rglob("*.md")
    )


def retarget(text: str, prefix: McpPrefix) -> str:
    """Rewrite every dq MCP reference in `text` to use `prefix`."""
    return _REFERENCE.sub(lambda m: f"{prefix}{m.group('tail')}", text)


def stale_lines(path: Path, prefix: McpPrefix) -> list[tuple[int, str]]:
    """Lines holding a dq reference whose prefix is not the canonical one."""
    out: list[tuple[int, str]] = []
    for n, line in enumerate(path.read_text().splitlines(), start=1):
        if any(m.group(0).rsplit("__", 1)[0] + "__" != prefix for m in _REFERENCE.finditer(line)):
            out.append((n, line.strip()))
    return out


def run_check(prefix: McpPrefix) -> int:
    failed = 0
    for path in source_files():
        for n, line in stale_lines(path, prefix):
            print(f"DRIFT {path.relative_to(_ROOT)}:{n}: {line}")
            failed += 1
    if failed:
        print(f"\n{failed} stale reference(s); expected prefix '{prefix}'. Run --migrate.")
    else:
        print(f"ok: every dq MCP reference uses '{prefix}'")
    return 1 if failed else 0


def run_migrate(prefix: McpPrefix) -> int:
    changed = 0
    for path in source_files():
        before = path.read_text()
        after = retarget(before, prefix)
        if after != before:
            path.write_text(after)
            print(f"rewrote {path.relative_to(_ROOT)}")
            changed += 1
    print(f"\n{changed} file(s) rewritten to '{prefix}'")
    return 0


_MODES: dict[str, Mode] = {"": "print", "--check": "check", "--migrate": "migrate"}


def main(argv: list[str]) -> int:
    flag = argv[0] if argv else ""
    if flag not in _MODES:
        print(f"usage: dq_mcp_prefix.py [{' | '.join(f for f in _MODES if f)}]", file=sys.stderr)
        return 2
    mode: Mode = _MODES[flag]
    prefix = canonical_prefix()
    if mode == "check":
        return run_check(prefix)
    if mode == "migrate":
        return run_migrate(prefix)
    print(prefix)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
