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

## Document routing

[Pydantic Evals](https://pydantic.dev/docs/ai/evals/evals/) runs the actual
MCP reader with 30 intent questions, 18 holdout questions and 636 identifier
lookups. The task sees only the query text. Evaluators check complete section
URLs including fragments at ranks 1, 5 and 10. No API key is needed.

```bash
uv run --script tests/eval_doc_routes.py --data-home "$work/data" --misses
```

Use `--misses` to inspect expected and returned URLs for top-five misses.
CI runs `--check` on a fresh installation of the bundled docs. This checks
each group separately against the following minimum hit counts.

| Fixture | First | First five | First ten |
|---|---:|---:|---:|
| Intents | 4 | 13 | 16 |
| Holdout | 6 | 13 | 16 |
| Identifiers | 606 | 629 | 634 |

These floors are specific to the bundled index. A different mix of sources
can change rank even with the same model and questions.

### Optional Google comparison

Run the 48 pinned public questions against a disposable data directory with
the Pydantic documents and matching cached embeddings. Build the release
binaries first. This command measures warm, end-to-end stdio searches with ten
results and checks that hybrid retrieval ran.

```bash
python3 scripts/bench_doc_routes.py --data-home "$work/data"
```

The local baseline uses `search_pydantic` with the default scope. For an
optional paid comparison, provide `GOOGLE_API_KEY` through the environment
and run the same command with an isolated Pydantic AI dependency.

```bash
uv run --no-project --with 'pydantic-ai-slim[google]==2.84.0' \
  python scripts/bench_doc_routes.py --data-home "$work/data" --send --limit 1
```

Remove `--limit 1` for 48 decisions. Only fixed, hash-checked public question
text and the scope selection instructions go to Google. The comparison
includes routing latency. An unavailable judge stops the comparison.
Production searches never call Google.

On one frozen index, two runs per build in alternating order gave the
following exact-section counts. These questions were used during development.
New questions are needed to estimate performance on unfamiliar requests.

| Reader | First | First five | First ten | Median | p95 |
|---|---:|---:|---:|---:|---:|
| a898e10 | 9/48 | 19/48 | 23/48 | 77–80 ms | 93–98 ms |
| Question ranking | 11/48 | 24/48 | 31/48 | 35 ms | 44 ms |

The 30 intent questions rose from 8 to 13 hits in the first five. The other
18 remained at 11. Direct identifier lookups retained 627/636 in the first
five. Timing depends on the index, hardware and cache state.

For a persistent reader set `DQ_MCP_PROFILE=reader` and `DQ_MCP_WARM=1`.
The worker opens the index and loads the matching cached model in the
background. A call arriving during warmup can still wait for the worker.
Leaving warmup off saves memory for clients that only use exact lookups.
