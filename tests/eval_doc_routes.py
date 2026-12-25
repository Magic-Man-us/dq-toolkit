# /// script
# requires-python = ">=3.11"
# dependencies = ["pydantic-evals==2.84.0"]
# ///
"""Evaluate DQ's actual MCP reader with public labels and no judge model."""

import argparse
import json
import sys
from collections.abc import Callable
from pathlib import Path

from pydantic_evals import Case, Dataset
from pydantic_evals.evaluators import EvaluatorContext

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from bench_doc_routes import questions, reader_environment  # noqa: E402
from bench_mcp import ROOT, session  # noqa: E402


def section_hits(
    ctx: EvaluatorContext[str, list[str], str],
) -> dict[str, bool]:
    """Match exact fragment URLs so a nearby section cannot pass."""
    expected = set(ctx.expected_output or ())
    return {
        f"top{k}": bool(expected.intersection(ctx.output[:k]))
        for k in (1, 5, 10)
    }


def dataset(suite: str) -> Dataset[str, list[str], str]:
    """Keep section labels and document families out of the task input."""
    if suite == "identifiers":
        path = ROOT / "eval/pydantic_identifiers.json"
        rows = json.loads(path.read_bytes())["queries"]
    else:
        rows = questions(suite)
    return Dataset(
        name=suite,
        cases=[
            Case(
                name=f"{suite}-{i:03d}",
                inputs=row["q"],
                metadata=row["family"],
                expected_output=row["sections"],
            )
            for i, row in enumerate(rows, 1)
        ],
        evaluators=[section_hits],
    )


def evaluate(call: Callable, suite: str, misses: bool) -> tuple[int, ...]:
    """Score a single resident reader without interleaving stdio messages."""
    cases = dataset(suite)

    def search(question: str) -> list[str]:
        result = call("search_pydantic", query=question, limit=10)
        if suite != "identifiers" and result["mode"] != "hybrid":
            raise RuntimeError("Expected hybrid retrieval")
        return [hit["url"] for hit in result["results"]]

    report = cases.evaluate_sync(search, max_concurrency=1, progress=False)
    if report.failures or len(report.cases) != len(cases.cases):
        raise RuntimeError(f"{suite} failed to run: {report.failures[:1]}")
    if misses:
        for case in report.cases:
            if not case.assertions["top5"].value:
                print(case.name, case.metadata, case.inputs)
                print("  expected", case.expected_output)
                print("  returned", case.output[:5])
    counts = tuple(
        sum(c.assertions[key].value for c in report.cases)
        for key in ("top1", "top5", "top10")
    )
    print(suite, len(report.cases), "cases, hits at 1/5/10", counts)
    return counts


# Regression floors measured on the bundled public docs, not a live index.
FLOORS = {
    "intents": (4, 13, 16),
    "holdout": (6, 13, 16),
    "identifiers": (606, 629, 634),
}


def main() -> None:
    """Run all labeled suites against a disposable local data directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-home", type=Path, required=True)
    parser.add_argument("--bin", type=Path, default=ROOT / "target/release")
    parser.add_argument("--misses", action="store_true")
    parser.add_argument(
        "--check", action="store_true", help="Require bundled index baselines"
    )
    args = parser.parse_args()
    regressions = []
    with session(args.bin, reader_environment(args.data_home)) as (call, _):
        for suite, floors in FLOORS.items():
            counts = evaluate(call, suite, args.misses)
            if args.check and any(
                n < floor for n, floor in zip(counts, floors, strict=True)
            ):
                regressions.append(f"{suite} requires {floors}")
    if regressions:
        raise SystemExit("Retrieval regression. " + ", ".join(regressions))


if __name__ == "__main__":
    main()
