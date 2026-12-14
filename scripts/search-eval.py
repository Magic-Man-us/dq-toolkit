#!/usr/bin/env python3
"""Score dq search against the labeled eval set (eval/search_eval.json).

Runs each intent query through `dq-sql search` and checks where the relevant
doc page lands. Reports Recall@1/@5/@10 and MRR overall and per-site. Reproducible
— run unchanged before and after a retrieval change to measure the delta.

Usage: scripts/search-eval.py [path/to/dq-sql] [--mode lexical|hybrid|vector]
"""
from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EVAL = ROOT / "eval" / "search_eval.json"
ARGS = sys.argv[1:]
MODE = ARGS[ARGS.index("--mode") + 1] if "--mode" in ARGS else None
POS = [a for i, a in enumerate(ARGS) if a != "--mode" and (i == 0 or ARGS[i - 1] != "--mode")]
BIN = POS[0] if POS else str(ROOT / "bin" / "dq-sql")


def page(url: str) -> str:
    return url.split("#", 1)[0]


def rank(hits: list[dict], relevant: list[str]) -> int:
    """1-based rank of the first hit on a relevant page, or 0 if none in top-k."""
    rel = [page(r) for r in relevant]
    for i, h in enumerate(hits, 1):
        p = page(h["url"])
        if any(p == r or p.startswith(r) for r in rel):
            return i
    return 0


def search(query: str, site: str, k: int) -> tuple[list[dict], str]:
    """The hits, and the mode the engine reports it actually ran."""
    cmd = [BIN, "search", query, "--site", site, "-k", str(k), "--json"]
    if MODE:
        cmd += ["--mode", MODE]
    out = subprocess.run(cmd, capture_output=True, text=True)
    try:
        body = json.loads(out.stdout)
        return body["results"], body.get("mode", "lexical")
    except (json.JSONDecodeError, KeyError):
        return [], "error"


def main() -> int:
    spec = json.loads(EVAL.read_text())
    k = spec.get("k", 10)
    buckets: dict[str, list[int]] = {}
    misses: list[str] = []
    ran: set[str] = set()
    for item in spec["queries"]:
        hits, used = search(item["q"], item["site"], k)
        ran.add(used)
        r = rank(hits, item["relevant"])
        buckets.setdefault(item["site"], []).append(r)
        buckets.setdefault("ALL", []).append(r)
        if r == 0 or r > 5:
            top = hits[0]["url"].split("//")[-1] if hits else "(no hit)"
            misses.append(f"  rank {r or '>%d' % k}: [{item['site']}] {item['q']}\n        got: {top}")

    def report(label: str, ranks: list[int]) -> None:
        n = len(ranks)
        r1 = sum(1 for x in ranks if x == 1) / n
        r5 = sum(1 for x in ranks if 1 <= x <= 5) / n
        r10 = sum(1 for x in ranks if x >= 1) / n
        mrr = sum(1 / x for x in ranks if x > 0) / n
        print(f"  {label:12s}  R@1 {r1:5.1%}   R@5 {r5:5.1%}   R@{k} {r10:5.1%}   MRR {mrr:.3f}   (n={n})")

    # Print the binary's name, not its absolute path — the output is committed and
    # an absolute path would leak the author's home directory.
    print(f"dq search eval — {Path(BIN).name}, mode {'/'.join(sorted(ran))}\n")
    for site in sorted(buckets):
        if site != "ALL":
            report(site, buckets[site])
    print("  " + "-" * 60)
    report("ALL", buckets["ALL"])
    if misses:
        print("\nmisses / weak (rank 0 or >5):")
        print("\n".join(misses))
    return 0


if __name__ == "__main__":
    sys.exit(main())
