"""Compare local Pydantic search with optional Google scope selection."""

import argparse
import hashlib
import json
import os
import time
from collections.abc import Callable
from pathlib import Path
from typing import Literal

from bench_mcp import ROOT, environment, latency, session

PINS = {
    "intents": (
        "a8097fdb99d114d8eb3fee34819dafe1c2199a2a60d1063af102ae9dc7c7cf1c"
    ),
    "holdout": (
        "954f63ffc420a3f904afd319d67717722c9568b7fe43c0b7ea0f4c8d47c8c179"
    ),
}


def questions(suite: str | None = None) -> list[dict]:
    """Validate the public inputs before initializing any provider."""
    rows = []
    for name in PINS if suite is None else [suite]:
        digest = PINS[name]
        raw = (ROOT / "eval" / f"pydantic_{name}.json").read_bytes()
        if hashlib.sha256(raw).hexdigest() != digest:
            raise ValueError("Unreviewed evaluation questions")
        rows.extend(json.loads(raw)["queries"])
    return rows


KEYS = ("GOOGLE_API_KEY", "GEMINI_API_KEY")


def reader_environment(home: Path) -> dict:
    """Keep optional model credentials outside the local DQ subprocess."""
    env = environment(home.resolve())
    env["DQ_MCP_PROFILE"] = "reader"
    for name in KEYS:
        env.pop(name, None)
    return env


def google_router() -> Callable[[str], str]:
    """Build the opt-in classifier with no tools, labels or retrieved data."""
    from pydantic import BaseModel
    from pydantic_ai import Agent

    class Route(BaseModel):
        """Choose one supported documentation family."""

        scope: Literal[
            "all", "ai", "graph", "harness", "settings", "validation"
        ]

    agent = Agent(
        "google-decisions:gemini-decision-2",
        instructions=(
            "Choose a Pydantic documentation scope for this question. "
            "Use validation for pydantic-core. Use all when uncertain."
        ),
        output_type=Route,
        retries=0,
        model_settings={"timeout": 15},
    )
    return lambda question: agent.run_sync(question).output.scope


def measure(
    call: Callable, rows: list[dict], route: Callable[[str], str]
) -> dict:
    """Count exact section hits and time routing plus retrieval together."""
    elapsed = []
    ranks = []
    for item in rows:
        start = time.perf_counter()
        scope = route(item["q"])
        response = call(
            "search_pydantic", query=item["q"], scope=scope, limit=10
        )
        elapsed.append(1000 * (time.perf_counter() - start))
        if response["mode"] != "hybrid":
            raise RuntimeError("Expected a working hybrid index")
        ranks.append(
            next(
                (
                    i
                    for i, hit in enumerate(response["results"], 1)
                    if hit["url"] in item["sections"]
                ),
                11,
            )
        )
    return {
        "n": len(rows),
        **{f"top{k}": sum(r <= k for r in ranks) for k in (1, 5, 10)},
        **latency(elapsed),
    }


def main() -> None:
    """Run locally unless --send explicitly enables the paid comparison."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-home", type=Path, required=True)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/release")
    parser.add_argument("--limit", type=int, choices=range(1, 49), default=48)
    parser.add_argument("--send", action="store_true")
    args = parser.parse_args()
    rows = questions()[: args.limit]
    env = reader_environment(args.data_home)
    with session(args.bin, env) as (call, _):
        call("search_pydantic", query="documentation overview", mode="hybrid")
        print("local", measure(call, rows, lambda _: "all"), flush=True)
        if args.send:
            if not any(os.getenv(name) for name in KEYS):
                parser.error("Set GOOGLE_API_KEY for the paid comparison")
            print("google", measure(call, rows, google_router()))


if __name__ == "__main__":
    main()
