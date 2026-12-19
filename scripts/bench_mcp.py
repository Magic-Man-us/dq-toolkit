#!/usr/bin/env python3
"""Measure a single local MCP session against the public retrieval labels.

Build with cargo build --release. Run python3 scripts/bench_mcp.py --data-home
/path/to/benchmark-data. The benchmark snapshots dq/code.db to a temporary
directory and uses the locally cached embedding model. An explicitly selected
mode may fall back to lexical, so check actual_modes in the JSON report.
"""

from __future__ import annotations

import argparse
import collections
import contextlib
import json
import math
import os
from pathlib import Path
import random
import select
import sqlite3
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]


def environment(home: Path) -> dict:
    env = dict(
        os.environ,
        XDG_DATA_HOME=str(home),
        XDG_CACHE_HOME=str(home / "cache"),
        HF_HUB_OFFLINE="1",
    )
    env.pop("DQ_DQ_SQL_BIN", None)
    env.pop("DQ_FEEDBACK", None)
    return env


@contextlib.contextmanager
def session(binaries: Path, env: dict):
    """Yield a synchronous tools/call client and process-to-initialize latency."""
    start = time.perf_counter()
    with subprocess.Popen(
        [binaries / "dq-mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE
    ) as proc:
        seq = 0

        def rpc(method, params):
            nonlocal seq
            seq += 1
            message = dict(jsonrpc="2.0", id=seq, method=method, params=params)
            proc.stdin.write(json.dumps(message).encode() + b"\n")
            proc.stdin.flush()
            if not select.select([proc.stdout], [], [], 60)[0]:
                raise TimeoutError(f"MCP timed out during {method}")
            response = json.loads(proc.stdout.readline())
            if (
                response.get("jsonrpc") != "2.0"
                or response.get("id") != seq
                or "result" not in response
            ):
                raise RuntimeError(f"Invalid MCP response to {method}")
            return response["result"]

        def call(name, **arguments):
            reply = rpc("tools/call", dict(name=name, arguments=arguments))
            text = reply["content"][0]["text"]
            if reply.get("isError"):
                raise RuntimeError(text)
            return json.loads(text)

        try:
            rpc(
                "initialize",
                dict(
                    protocolVersion="2024-11-05",
                    capabilities={},
                    clientInfo=dict(name="dq-bench", version="1"),
                ),
            )
            init_ms = (time.perf_counter() - start) * 1000
            proc.stdin.write(
                b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n'
            )
            proc.stdin.flush()
            yield call, init_ms
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise


def rank(results, relevant, *, exact_page=False):
    prefixes = tuple(url.split("#", 1)[0] for url in relevant)
    return next(
        (
            i
            for i, row in enumerate(results, 1)
            if (
                row["url"].partition("#")[0] in prefixes
                if exact_page
                else row["url"].partition("#")[0].startswith(prefixes)
            )
        ),
        0,
    )


def latency(samples):
    return {
        "p50_ms": round(statistics.median(samples), 3),
        "p95_ms": round(sorted(samples)[math.ceil(0.95 * len(samples)) - 1], 3),
    }


def cli_search(binaries, env, args):
    cmd = [
        binaries / "dq-sql",
        "search",
        "--json",
        "--mode",
        args["mode"],
        "--site",
        args["site"],
        "-k",
        str(args["limit"]),
        "--",
        args["query"],
    ]
    if args.get("hierarchical"):
        cmd.insert(2, "--hierarchical")
    if args.get("rerank"):
        cmd.insert(2, "--rerank")
    run = subprocess.run(
        cmd, env=env, capture_output=True, text=True, check=True, timeout=60
    )
    result = json.loads(run.stdout)
    result["note"] = next(
        (s.strip() for s in run.stderr.splitlines() if s.startswith("note:")), None
    )
    return result


def section_scores(ranks):
    return {
        "section_top1": ranks.count(1) / len(ranks),
        "section_top5": sum(1 <= r <= 5 for r in ranks) / len(ranks),
    }


def relevance_metrics(items, answers):
    ranks = [
        rank(answers[i]["results"], q["relevant"], exact_page="sections" in q)
        for i, q in enumerate(items)
    ]
    metrics = dict(
        page_hits_at_k=sum(bool(r) for r in ranks),
        top1=statistics.mean(r == 1 for r in ranks),
        top5=statistics.mean(1 <= r <= 5 for r in ranks),
        mrr=statistics.mean(1 / r if r else 0 for r in ranks),
    )
    if not all("sections" in q for q in items):
        return metrics

    exact = []
    families = collections.defaultdict(list)
    for i, item in enumerate(items):
        position = next(
            (
                j
                for j, hit in enumerate(answers[i]["results"], 1)
                if hit["url"] in item["sections"]
            ),
            0,
        )
        exact.append(position)
        families[item["family"]].append(position)

    metrics.update(section_scores(exact))
    metrics["section_hits_at_k"] = sum(bool(r) for r in exact)
    metrics["families"] = {
        family: {
            "n": len(group),
            "section_hits_at_k": sum(bool(r) for r in group),
            **section_scores(group),
        }
        for family, group in sorted(families.items())
    }
    return metrics


def benchmark(binaries, env, spec, mode, seed, rerank=False, hierarchical=False):
    items = spec["queries"]
    args = [
        dict(
            query=q["q"],
            site=q["site"],
            limit=spec["k"],
            mode=mode,
            rerank=rerank,
            hierarchical=hierarchical,
        )
        for q in items
    ]
    if len({(a["query"], a["site"]) for a in args}) != len(items):
        raise ValueError("Evaluation requests must be distinct")
    order = list(range(len(items)))
    rng = random.Random(seed)
    first, repeat, answers = [], [], {}
    with session(binaries, env) as (call, init_ms):
        # Prime the model separately, without priming any labeled request.
        start = time.perf_counter()
        probe = call("search_index", **{**args[0], "query": "documentation overview"})
        cold_ms = (time.perf_counter() - start) * 1000
        for samples in (first, repeat):
            rng.shuffle(order)
            for i in order:
                start = time.perf_counter()
                answer = call("search_index", **args[i])
                samples.append((time.perf_counter() - start) * 1000)
                if answers.setdefault(i, answer) != answer:
                    raise RuntimeError(f"Repeated result differs for label {i}")
    # Compare all small suites. Keep subprocess costs bounded for generated probes.
    for i in range(min(30, len(items))):
        if answers[i] != cli_search(binaries, env, args[i]):
            raise RuntimeError(f"MCP result differs from CLI for label {i}")
    return dict(
        **relevance_metrics(items, answers),
        rerank=rerank,
        hierarchical=hierarchical,
        n=len(items),
        k=spec["k"],
        seed=seed,
        requested_mode=mode,
        actual_modes=collections.Counter(row["mode"] for row in answers.values()),
        initialize_ms=round(init_ms, 3),
        first_search_ms=round(cold_ms, 3),
        first_search_mode=probe["mode"],
        distinct=latency(first),
        repeated=latency(repeat),
        cli_equal=True,
        cli_comparisons=min(30, len(items)),
        repeats_equal=True,
    )


def check(report, suite, goals=False):
    """Release targets and regression floors are separate checks."""
    if (
        report["actual_modes"] != {"hybrid": report["n"]}
        or report["first_search_mode"] != "hybrid"
    ):
        raise SystemExit("Hybrid model unavailable on one or more requests")
    prefix = "section_" if "section_top1" in report else ""
    if goals:
        minimum = {prefix + "top1": 0.8, prefix + "top5": 0.95}
    else:
        # Fixed-corpus floors protect each strategy separately. These are regression
        # checks only. They do not estimate performance on new questions.
        floors = {
            "search_eval": ((8, 15), (11, 15)),
            "pydantic_identifiers": ((380, 597), (628, 635)),
            "pydantic_intents": ((5, 8), (4, 11)),
        }
        a, b = floors[suite][int(report["rerank"])]
        minimum = {prefix + "top1": a / report["n"], prefix + "top5": b / report["n"]}
    failed = [metric for metric, floor in minimum.items() if report[metric] < floor]
    if goals and report["distinct"]["p50_ms"] >= 10:
        failed.append("distinct median")
    if goals and report["n"] <= 64 and report["repeated"]["p50_ms"] >= 1:
        failed.append("repeat median")
    if failed:
        raise SystemExit("Below target for " + ", ".join(failed))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--data-home", type=Path, required=True)
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument(
        "--mode", choices=["hybrid", "lexical", "vector"], default="hybrid"
    )
    parser.add_argument(
        "--suite",
        choices=[
            "search_eval",
            "pydantic_intents",
            "pydantic_identifiers",
            "pydantic_holdout",
        ],
        default="search_eval",
    )
    parser.add_argument(
        "--rerank", action="store_true", help="Enable local top-20 reranking"
    )
    parser.add_argument(
        "--bin-dir",
        type=Path,
        help="Directory containing matching dq-mcp and dq-sql binaries",
    )
    parser.add_argument("--hierarchical", action="store_true")
    gates = parser.add_mutually_exclusive_group()
    gates.add_argument(
        "--candidates", action="store_true", help="Measure coverage at 20 before tuning"
    )
    gates.add_argument(
        "--check-quality",
        action="store_true",
        help="Enforce frozen hybrid quality floors",
    )
    gates.add_argument(
        "--check-goals",
        action="store_true",
        help="Enforce stretch targets on a stable measurement host",
    )
    parser.add_argument("--seed", type=int, default=42)
    options = parser.parse_args()
    if options.check_quality and (
        options.hierarchical or options.suite == "pydantic_holdout"
    ):
        parser.error(
            "Use --check-goals for experiments without a frozen regression floor"
        )
    root = options.root.resolve()
    spec = json.loads((root / "eval" / (options.suite + ".json")).read_text())
    if options.candidates:
        spec["k"] = 20
    source = (options.data_home / "dq/code.db").resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        (home / "dq").mkdir()
        with contextlib.closing(
            sqlite3.connect(source.as_uri() + "?mode=ro", uri=True)
        ) as src:
            with contextlib.closing(sqlite3.connect(home / "dq/code.db")) as dst:
                src.backup(dst)
        report = benchmark(
            options.bin_dir or root / "target/release",
            environment(home),
            spec,
            options.mode,
            options.seed,
            options.rerank,
            options.hierarchical,
        )
        report["suite"] = options.suite
        print(json.dumps(report, sort_keys=True, indent=2))
        if options.check_quality or options.check_goals:
            check(report, options.suite, options.check_goals)


if __name__ == "__main__":
    main()
