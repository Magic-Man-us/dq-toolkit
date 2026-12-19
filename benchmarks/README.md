# Search benchmarks

[Overview](../README.md) · [Contributor setup](../CONTRIBUTING.md)

| Question | Start here |
|---|---|
| How do I reproduce end-to-end timings? | [Search goals and commands](search-goal.md#reproduce) |
| Did ranking improve on independent questions? | [Hierarchy and Decisions results](hierarchy-results.md) |
| How were exact answers selected? | [Label review](pydantic-labels.md) |
| Where are the inputs? | [Evaluation fixtures](../eval/) |

Use `--check-quality` for historical regression checks and `--check-goals` to evaluate the higher accuracy and latency targets. See the [release checklist](search-goal.md) for the distinction.

## Optional Decisions benchmark

Compare local hybrid search with [Decisions](https://developers.openai.com/api/docs/guides/decisions) on the [18 labeled questions](../eval/search_eval.json). This experiment runs separately from the MCP tools. It never changes saved feedback or production rankings.

Build with `cargo build --workspace --release --locked` and run from the repository root. Use a temporary, docs-only index. The first rebuild may download the embedding model.

```bash
work=$(mktemp -d /tmp/dq-eval.XXXXXXXX)
XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
  target/release/dq-sql rebuild --docs-root "$PWD"
python3 scripts/decisions_bench.py --bin target/release/dq-sql --data-home "$work/data"
```

For a paid comparison, supply `OPENAI_API_KEY` through your secret manager and append `--send` to the Python command. Try `--limit 1` first. A full run makes up to 18 API requests. Each request includes one public benchmark question, a product name and up to five headings and excerpts from hash-checked public fixtures. Labels and local paths stay on the machine.

The JSON report includes aggregate token counts when available and a response count for each reported field. Compare first-hit accuracy, mean reciprocal rank at five and median and p95 latency. Reranking the same five passages cannot increase top-five recall. A failed or refused judgment keeps the original order and marks the run incomplete. A local baseline alone cannot establish an improvement. These questions cover Claude Code and Strands. Assess other collections separately.

## Historical baseline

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
