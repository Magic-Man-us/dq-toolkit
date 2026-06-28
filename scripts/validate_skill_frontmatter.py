#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyyaml>=6", "jsonschema>=4.21"]
# ///
"""Validate every SKILL.md's YAML frontmatter against the canonical schema.

Loads schemas/skill-frontmatter.schema.yaml (generated from agent_generator's
SkillFrontmatter), checks it is itself a well-formed Draft 2020-12 schema, then
validates the frontmatter of each skills/*/SKILL.md against it.

  uv run scripts/validate_skill_frontmatter.py   # exit 1 if any skill is invalid

Run via uv so jsonschema + pyyaml install in an ephemeral env (no project venv).
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

import yaml
from jsonschema import Draft202012Validator

_ROOT = Path(__file__).resolve().parent.parent
_SCHEMA = _ROOT / "schemas" / "skill-frontmatter.schema.yaml"
_FRONTMATTER = re.compile(r"\A---\n(.*?)\n---\n", re.DOTALL)


def frontmatter(path: Path) -> dict:
    """Parse the YAML frontmatter block of a SKILL.md into a dict."""
    m = _FRONTMATTER.match(path.read_text())
    if not m:
        raise ValueError(f"{path}: no YAML frontmatter (must start with ---)")
    data = yaml.safe_load(m.group(1))
    if not isinstance(data, dict):
        raise ValueError(f"{path}: frontmatter is not a mapping")
    return data


def main() -> int:
    schema = yaml.safe_load(_SCHEMA.read_text())
    Draft202012Validator.check_schema(schema)  # the schema itself must be valid
    validator = Draft202012Validator(schema)

    skills = sorted((_ROOT / "skills").glob("*/SKILL.md"))
    if not skills:
        print("no skills/*/SKILL.md found", file=sys.stderr)
        return 1

    failed = 0
    for path in skills:
        rel = path.relative_to(_ROOT)
        try:
            data = frontmatter(path)
        except ValueError as e:
            print(f"FAIL {rel}: {e}")
            failed += 1
            continue
        errors = sorted(validator.iter_errors(data), key=lambda e: list(e.path))
        if errors:
            failed += 1
            for err in errors:
                loc = "/".join(str(p) for p in err.path) or "(root)"
                print(f"FAIL {rel} [{loc}]: {err.message}")
        else:
            print(f"ok   {rel}")

    print(f"\n{len(skills) - failed}/{len(skills)} skill frontmatters valid")
    return 1 if failed else 0


if __name__ == "__main__":
    raise SystemExit(main())
