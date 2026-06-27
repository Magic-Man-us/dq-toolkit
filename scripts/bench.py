#!/usr/bin/env python3
"""Per-query-kind latency benchmark for the dq unified store (code.db).

Times each query shape the engine uses (mirroring crates/dq-sql/src/query.rs +
db.rs), reports p50/p95 over N iterations, and exits non-zero if any kind blows
its p95 budget. Read-only; safe against the live DB.

Usage: scripts/bench.py [--iters N] [--db PATH] [--json]
"""

from __future__ import annotations

import argparse
import json
import sqlite3
import statistics
import sys
import time
from collections.abc import Callable
from pathlib import Path

SNIPPET = "snippet(symbols_fts, 1, '[', ']', '…', 12)"
FTS_BASE = (
    f"SELECT s.repo, s.path, s.lang, s.signature, s.url, {SNIPPET} "
    "FROM symbols_fts JOIN symbols s ON s.id = symbols_fts.rowid "
    "WHERE symbols_fts MATCH ?"
)

# A repo present in the live store, picked at runtime (largest), so repo-scoped
# queries return rows on any machine.
def pick_repo(conn: sqlite3.Connection) -> str:
    row = conn.execute("SELECT repo FROM repos ORDER BY symbol_count DESC LIMIT 1").fetchone()
    return row[0] if row else ""


# (label, sql, params_fn, p95_budget_ms) — params_fn(repo) -> tuple
QUERIES: list[tuple[str, str, Callable[[str], tuple], float]] = [
    ("code_fts", FTS_BASE + " AND s.kind='code' ORDER BY bm25(symbols_fts) LIMIT 10", lambda r: ('"validation"',), 15.0),
    ("doc_fts", FTS_BASE + " AND s.kind='doc' ORDER BY bm25(symbols_fts) LIMIT 10", lambda r: ('"validation"',), 15.0),
    ("faceted", FTS_BASE + " AND s.repo=? ORDER BY bm25(symbols_fts) LIMIT 10", lambda r: ('"fn"', r), 15.0),
    ("def", "SELECT repo, path, lang, line, end_line, kind FROM defs WHERE name=? ORDER BY repo, path, line", lambda r: ("index_shard",), 5.0),
    ("refs", "SELECT repo, path, line, col FROM refs WHERE name=? ORDER BY repo, path, line", lambda r: ("DocRecord",), 5.0),
    ("edges_inherits", "SELECT src, dst_name FROM edges WHERE kind='inherits' AND dst_name=?", lambda r: ("BaseModel",), 10.0),
    ("edges_contains", "SELECT dst_name FROM edges WHERE kind='contains' AND repo=? LIMIT 50", lambda r: (r,), 10.0),
    ("outline", "SELECT signature, line FROM symbols WHERE repo=? AND container IS NOT NULL ORDER BY container, line LIMIT 100", lambda r: (r,), 10.0),
    ("manifest", "SELECT repo, symbol_count FROM repos ORDER BY symbol_count DESC, repo", lambda r: (), 10.0),
]


def bench_one(conn: sqlite3.Connection, sql: str, params: tuple, iters: int) -> tuple[float, float, int]:
    rows = 0
    samples: list[float] = []
    for _ in range(iters):
        t0 = time.perf_counter()
        rows = len(conn.execute(sql, params).fetchall())
        samples.append((time.perf_counter() - t0) * 1000.0)
    samples.sort()
    p50 = statistics.median(samples)
    p95 = samples[min(len(samples) - 1, int(len(samples) * 0.95))]
    return p50, p95, rows


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--iters", type=int, default=200)
    ap.add_argument("--db", default=str(Path.home() / ".local/share/dq/code.db"))
    ap.add_argument("--json", action="store_true")
    args = ap.parse_args()

    db = Path(args.db)
    if not db.exists():
        print(f"bench: no code.db at {db} — run `dq-sql rebuild`", file=sys.stderr)
        return 2

    conn = sqlite3.connect(f"file:{db}?mode=ro", uri=True)
    conn.execute("SELECT count(*) FROM symbols").fetchone()  # warm the cache
    repo = pick_repo(conn)

    results = []
    failed = []
    for label, sql, params_fn, budget in QUERIES:
        p50, p95, rows = bench_one(conn, sql, params_fn(repo), args.iters)
        ok = p95 <= budget
        results.append({"query": label, "p50_ms": round(p50, 3), "p95_ms": round(p95, 3),
                        "budget_ms": budget, "rows": rows, "ok": ok})
        if not ok:
            failed.append(label)

    if args.json:
        print(json.dumps({"iters": args.iters, "results": results}, indent=2))
    else:
        print(f"dq store benchmark — {args.iters} iters, db={db}")
        print(f"{'query':<16}{'p50 ms':>9}{'p95 ms':>9}{'budget':>9}{'rows':>8}  status")
        for r in results:
            print(f"{r['query']:<16}{r['p50_ms']:>9}{r['p95_ms']:>9}{r['budget_ms']:>9.0f}{r['rows']:>8}  "
                  f"{'ok' if r['ok'] else 'OVER BUDGET'}")

    if failed:
        print(f"\nbench: {len(failed)} over budget: {', '.join(failed)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
