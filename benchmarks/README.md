# dq baseline benchmarks

For current MCP measurements, see the [search goal and release checklist](search-goal.md). The results below describe the earlier baseline.

Captured 2026-06-08T17:51:17Z: baseline after the dq query-surface work (full=, explore,
get_many, refs-context, explore budget, pagination) landed on origin/main.

- **[baseline-perf.json](baseline-perf.json)**: per-query-kind latency (p50/p95,
  2000 iters) from `scripts/bench.py`, with index + host metadata. All kinds well
  under budget (p95 ≤ 7ms vs 5–15ms budgets).
- **[baseline-retrieval.txt](baseline-retrieval.txt)**: Recall@1/5/10 + MRR over the
  18-query locked eval set (`eval/search_eval.json`) in each search mode, from one index.
  Hybrid (the default) matches lexical on every claude-code query and lifts strands from
  MRR 0.438 to 0.646. Overall it goes from MRR 0.526 to 0.618 and from R@5 61% to 83%, with R@1 unchanged.
  Vector-only is worse than either, which is why it is not the default. Hybrid costs about
  100 ms more per call than lexical (p50 about 113 ms against 8 ms), almost all of it loading the
  embedding model in each fresh `dq-sql` process.

Regenerate: `python3 scripts/bench.py --iters 2000 --json` and
`for m in lexical hybrid vector; do scripts/search-eval.py bin/dq-sql --mode $m; done`.
