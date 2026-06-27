# dq baseline benchmarks

Captured 2026-06-08T17:51:17Z — baseline after the dq query-surface work (full=, explore,
get_many, refs-context, explore budget, pagination) landed on origin/main.

- **[baseline-perf.json](baseline-perf.json)** — per-query-kind latency (p50/p95,
  2000 iters) from `scripts/bench.py`, with index + host metadata. All kinds well
  under budget (p95 ≤ 7ms vs 5–15ms budgets).
- **[baseline-retrieval.txt](baseline-retrieval.txt)** — Recall@1/5/10 + MRR over the
  18-query locked eval set (`eval/search_eval.json`). Captured across lexical / vector /
  hybrid; the Rust port made search lexical-only, so the reproducible figure is the
  lexical column via [scripts/search-eval.py](../scripts/search-eval.py).

Regenerate: `python3 scripts/bench.py --iters 2000 --json` and
`scripts/search-eval.py bin/dq-sql`.
