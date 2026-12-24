#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Check file paths and heading anchors across public Markdown documentation.

Run from the checkout with python3 scripts/check_doc_links.py. External links
and fenced examples are skipped.
"""

from __future__ import annotations

import re
from pathlib import Path

_ROOT = Path(__file__).resolve().parent.parent
_DOC_DIRS = ("guides", "skills", "benchmarks", "python", "agents")

_LINK = re.compile(r"\]\(([^)\s]+)\)")
_HEADING = re.compile(r"^#{1,6}\s+(.*?)\s*#*\s*$")
_FENCE = re.compile(r"^\s*(```|~~~)")
_EXTERNAL = re.compile(r"^(?:[a-z]+:)?//|^mailto:", re.IGNORECASE)


def slugify(heading: str) -> str:
    """GitHub-style heading slug: lowercase, drop punctuation, spaces -> hyphens."""
    s = heading.strip().lower()
    s = re.sub(r"[^\w\s-]", "", s)
    return re.sub(r"\s", "-", s)


def anchors(path: Path) -> set[str]:
    """Every heading slug in `path`, de-duplicated the way GitHub suffixes collisions."""
    seen: dict[str, int] = {}
    out: set[str] = set()
    in_fence = False
    for line in path.read_text().splitlines():
        if _FENCE.match(line):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        m = _HEADING.match(line)
        if not m:
            continue
        base = slugify(m.group(1))
        n = seen.get(base, 0)
        seen[base] = n + 1
        out.add(base if n == 0 else f"{base}-{n}")
    return out


def link_targets(path: Path) -> list[tuple[int, str]]:
    """(line number, raw link target) for every markdown link, skipping fenced blocks."""
    out: list[tuple[int, str]] = []
    in_fence = False
    for n, line in enumerate(path.read_text().splitlines(), start=1):
        if _FENCE.match(line):
            in_fence = not in_fence
            continue
        if in_fence:
            continue
        out.extend((n, m.group(1)) for m in _LINK.finditer(line))
    return out


def check_link(src: Path, target: str, anchor_cache: dict[Path, set[str]]) -> str | None:
    """Return an error string if the link's file or #anchor is missing, else None."""
    if _EXTERNAL.match(target):
        return None
    path_part, _, anchor = target.partition("#")
    dest = src if path_part == "" else (src.parent / path_part).resolve()

    if not dest.exists():
        return f"missing file: {target} -> {dest.relative_to(_ROOT) if dest.is_relative_to(_ROOT) else dest}"
    if not anchor:
        return None
    if dest.suffix != ".md":
        return None  # anchors only meaningful for markdown
    if dest not in anchor_cache:
        anchor_cache[dest] = anchors(dest)
    if anchor not in anchor_cache[dest]:
        return f"missing anchor: {target} (no heading slugs to '#{anchor}' in {dest.name})"
    return None


def main() -> int:
    anchor_cache: dict[Path, set[str]] = {}
    docs = [_ROOT / "README.md", _ROOT / "CONTRIBUTING.md"]
    for directory in _DOC_DIRS:
        docs.extend(sorted((_ROOT / directory).rglob("*.md")))

    failed = 0
    checked = 0
    for src in docs:
        for n, target in link_targets(src):
            checked += 1
            err = check_link(src, target, anchor_cache)
            if err:
                print(f"FAIL {src.relative_to(_ROOT)}:{n}: {err}")
                failed += 1

    if failed:
        print(f"\n{failed} broken link(s) of {checked} checked")
    else:
        print(f"ok: {checked} intra-repo markdown links resolve (file + anchor)")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
