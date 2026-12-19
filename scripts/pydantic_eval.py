#!/usr/bin/env python3
"""Rebuild or check two frozen Pydantic search fixtures without querying an index."""

import argparse
import hashlib
import json
import re
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SOURCES = ("pydantic", "pydantic_ai", "pydantic_settings")
IDENTIFIER = re.compile(r"[A-Z]\w*[a-z]\w*[A-Z]\w*|[a-z]+_\w+", re.ASCII)
# Keep small families well represented while bounding total benchmark cost.
LIMITS = dict(ai=200, harness=150, graph=50, settings=15, core=100, validation=125)

# Selected from documentation sections before running any search. Each question
# targets one specific section. Alternative relevant pages may exist.
INTENTS = [
    (
        "ai",
        "core-concepts/dependencies",
        "Overriding Dependencies",
        "How can I swap the production dependency object for a fake during one agent run?",
    ),
    (
        "ai",
        "guides/testing",
        "Overriding model via pytest fixtures",
        "Where can I replace the model for every test in a pytest module?",
    ),
    (
        "ai",
        "mcp/client",
        "Tool prefixes to avoid naming conflicts",
        "Two MCP servers both expose a search tool. How can my agent tell them apart?",
    ),
    (
        "ai",
        "tools-toolsets/deferred-tools",
        "Human-in-the-Loop Tool Approval",
        "How do I pause an agent so a person can approve a tool call?",
    ),
    (
        "ai",
        "core-concepts/output",
        "Streaming Structured Output",
        "Can I display fields of a typed agent result as the model generates them?",
    ),
    (
        "graph",
        "graph/builder/joins",
        "Canceling Sibling Tasks",
        "How can I stop the other graph branches when a join has enough results?",
    ),
    (
        "graph",
        "graph/builder/decisions",
        "Branch Priority",
        "Which route wins when a graph value matches two conditions?",
    ),
    (
        "graph",
        "graph/builder/parallel",
        "Empty Iterables",
        "What happens to a graph fan out when the input list is empty?",
    ),
    (
        "graph",
        "graph/builder/steps",
        "Dependency Injection",
        "How can a graph step access the database connection supplied by the caller?",
    ),
    (
        "graph",
        "graph/builder",
        "Generate a Mermaid diagram",
        "How can I visualize the edges of a graph I built in Python?",
    ),
    (
        "harness",
        "harness/step-persistence",
        "Bounding snapshot growth",
        "How do I keep stored checkpoints from growing indefinitely on long runs?",
    ),
    (
        "harness",
        "harness/memory",
        "Namespaces",
        "How can I keep the harness memories of different users separate?",
    ),
    (
        "harness",
        "harness/planning",
        "Planning and executing in separate runs",
        "Can the harness make a plan now and carry it out in a later run?",
    ),
    (
        "harness",
        "harness/docker-container",
        "Continue in the same container",
        "How do I reuse the agent's Docker environment across turns?",
    ),
    (
        "harness",
        "harness/conversation-store",
        "Saving in your own transaction",
        "How can I commit a conversation together with my application changes?",
    ),
    (
        "settings",
        "concepts/pydantic_settings",
        "Environment variable names",
        "How can I read an environment variable whose name differs from the settings field?",
    ),
    (
        "settings",
        "concepts/pydantic_settings",
        "Case-sensitivity",
        "Can I make settings distinguish uppercase from lowercase environment keys?",
    ),
    (
        "settings",
        "concepts/pydantic_settings",
        "Disabling JSON parsing",
        "How do I read a comma separated list from the environment without decoding JSON?",
    ),
    (
        "settings",
        "concepts/pydantic_settings",
        "Nested model default partial updates",
        "Can I override one nested setting while preserving the rest of its default object?",
    ),
    (
        "settings",
        "concepts/pydantic_settings",
        "Validation of default values",
        "Why does an invalid settings default raise even when no environment variable is set?",
    ),
    (
        "core",
        "api/pydantic-core/pydantic_core",
        "SchemaValidator",
        "How do I validate Python input directly against a compiled core schema?",
    ),
    (
        "core",
        "api/pydantic-core/pydantic_core",
        "PydanticCustomError",
        "How do I give a core validation error my own code and message template?",
    ),
    (
        "core",
        "api/pydantic-core/pydantic_core",
        "MultiHostUrl",
        "Which core URL type can represent a database DSN with multiple hosts?",
    ),
    (
        "core",
        "api/pydantic-core/pydantic_core_schema",
        "int_schema",
        "How do I build a core schema for integers with a lower bound?",
    ),
    (
        "core",
        "api/pydantic-core/pydantic_core_schema",
        "literal_schema",
        "How can a core schema restrict input to a fixed set of literal values?",
    ),
    (
        "validation",
        "api/pydantic/base_model",
        "create_model",
        "How can I construct a model class when field names only become known at runtime?",
    ),
    (
        "validation",
        "api/pydantic/type_adapter",
        "TypeAdapter",
        "How do I validate a list of typed objects without declaring a wrapper model?",
    ),
    (
        "validation",
        "concepts/validators",
        "Validation context",
        "How can I pass request specific data to a field validator?",
    ),
    (
        "validation",
        "concepts/validators",
        "Ordering of validators",
        "In what order do multiple before and after validators run on one field?",
    ),
    (
        "validation",
        "concepts/validators",
        "Model validators",
        "Where should I check that two fields agree once both have been parsed?",
    ),
]


def family_of(source: str, page: str) -> str:
    if source == "pydantic_settings":
        return "settings"
    if source == "pydantic":
        return "core" if page.startswith("docs/api/pydantic-core/") else "validation"
    if page.startswith(("docs/api/pydantic_graph/", "docs/graph/")):
        return "graph"
    return "harness" if page.startswith("docs/harness/") else "ai"


def case(question: str, family: str, title: str, urls: set[str]) -> dict:
    if not urls or any(not u.startswith("https://pydantic.dev/docs/") for u in urls):
        raise ValueError(f"Missing or unexpected reference for {family} {title}")
    return dict(
        q=question,
        site="pydantic",
        family=family,
        title=title,
        relevant=sorted({u.split("#")[0] for u in urls}),
        sections=sorted(urls),
    )


def build(data: Path) -> tuple[list, list, dict]:
    sections = defaultdict(set)
    names = defaultdict(set)
    sources = {}
    for source in SOURCES:
        path = data / f"{source}.jsonl"
        raw = path.read_bytes()
        sources[path.name] = hashlib.sha256(raw).hexdigest()
        for line in raw.splitlines():
            row = json.loads(line)
            page = row["page"]
            if page.startswith(
                ("docs/api/pydantic-extra-types/", "docs/api/pydantic_evals/")
            ):
                continue
            title = row["title"].replace(r"\_", "_").strip("`")
            family = family_of(source, page)
            key = (family, page.removeprefix("docs/"), title)
            sections[key].add(row["url"])
            if (
                page.startswith("docs/api/") or family == "harness"
            ) and IDENTIFIER.fullmatch(title):
                if title.casefold() == row["anchor"].casefold():
                    names[title.casefold()].add(key)
    intents = [case(q, f, t, sections[f, p, t]) for f, p, t, q in INTENTS]
    # Exclude names that identify more than one API page or family.
    groups = defaultdict(list)
    for keys in names.values():
        if len(keys) == 1:
            key = next(iter(keys))
            groups[key[0]].append(key)
    lookups = []
    for family, limit in LIMITS.items():
        ordered = sorted(
            groups[family], key=lambda k: hashlib.sha256(k[2].encode()).digest()
        )
        for key in ordered[:limit]:
            lookups.append(case(key[2], family, key[2], sections[key]))
    return lookups, intents, sources


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--root", type=Path, default=ROOT, help="Repository containing data/"
    )
    parser.add_argument(
        "--check", action="store_true", help="Fail on fixture drift without writing"
    )
    args = parser.parse_args()
    lookups, intents, sources = build(args.root / "data")
    holdout_raw = (args.root / "eval/pydantic_holdout.json").read_bytes()
    if (
        hashlib.sha256(holdout_raw).hexdigest()
        != "954f63ffc420a3f904afd319d67717722c9568b7fe43c0b7ea0f4c8d47c8c179"
    ):
        raise ValueError("Holdout changed. Freeze a new version before evaluating.")
    holdout = json.loads(holdout_raw)
    if holdout["source_sha256"] != sources:
        raise ValueError("Holdout source drift")
    known = {section for q in intents for section in q["sections"]}
    if any(known.intersection(q["sections"]) for q in holdout["queries"]):
        raise ValueError("Holdout overlaps the intent suite")
    all_cases = lookups + intents + holdout["queries"]
    if len({c["q"].casefold() for c in all_cases}) != len(all_cases):
        raise ValueError("Duplicate query")
    if len(lookups) < 500 or len(intents) < 25:
        raise ValueError("Insufficient coverage")
    for name, cases, about in [
        (
            "identifiers",
            lookups,
            "Exact API and Harness heading lookups sampled by family and SHA-256 of identifier.",
        ),
        (
            "intents",
            intents,
            "Authored questions grounded in selected sections before retrieval. No independent human review.",
        ),
    ]:
        counts = Counter(c["family"] for c in cases)
        if set(counts) != set(LIMITS):
            raise ValueError("Missing family")
        obj = dict(
            about=about,
            version=1,
            k=10,
            source_sha256=sources,
            counts=counts,
            queries=cases,
        )
        target = ROOT / "eval" / f"pydantic_{name}.json"
        content = json.dumps(obj, indent=2, ensure_ascii=False) + "\n"
        if args.check:
            if target.read_bytes() != content.encode():
                raise SystemExit(f"Regenerate {target.name}")
        else:
            target.write_bytes(content.encode())
        print(target.name, len(cases), dict(counts))


if __name__ == "__main__":
    main()
