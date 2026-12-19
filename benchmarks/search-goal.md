# Search speed and evidence quality

## Goal

Return the right source on the first try, with enough evidence to verify it. Keep the local MCP search path usable offline. Measure time from a request written to the server to its parsed reply, including transport and serialization. Report the first request separately.

| Measure | Starting point | Target |
|---|---|---|
| Hybrid search, ten hits | 51.4 ms median per warm MCP request | Under 10 ms median for distinct warm MCP queries |
| Repeated query | No result cache | Under 1 ms median for an unchanged request |
| First relevant page | 8 of 18 | At least 80% on independently reviewed questions |
| Relevant page in first five | 15 of 18 | At least 95% on the same questions |
| Coverage | 18 Claude Code and Strands intents | 500+ cases, with identifier lookups scored separately |
| Batch payload | 4,096 bytes by default | Preserve the byte cap and query order |

Use the existing 18 questions for regression checks. They are too small for a release accuracy claim. All 18 have a relevant page within 20 candidates on the starting snapshot. That measures candidate availability. It does not show whether a particular section answers the question.

## Current milestone

**Changing the default ranking remains blocked on accuracy.** The 0.2.0 preview retains the default ranking. The hierarchical option met the warm latency goal on the Pydantic questions. It lost one first-place and one top-five answer on independent questions. Keep both experiments opt-in. See [hierarchy and Decisions results](hierarchy-results.md) for the comparisons and [label review](pydantic-labels.md) for disputed answers.

## Experiment checklist

- [x] Record page and section misses by family, independently review alternative answers and freeze a separate question set.
- [x] Compare bounded page expansion with wider global retrieval at the same output depth. Preserve the identifier path.
- [x] Check coverage at depth 20 and inspect the five missing pages. The hierarchy recovered two and lost two others.
- [x] Profile SQLite text matching and vector retrieval by query length.
- [x] Isolate heading, sibling and link evidence. Test task feedback with fresh, stale and ambiguous records.
- [x] Compare default, local reranking and live Decisions on the original approved fixture, including failures, latency and estimated cost.
- [x] Repeat timings across fresh processes and evaluate the independent set once per strategy.
- [ ] Adjudicate the disputed labels with a human reviewer and reserve a new unseen set for the next release decision.
- [ ] Reach 80% first-place and 95% top-five section accuracy without a regression on the original questions. At least 29 of 30 answers must reach the candidate pool for the tuning suite to meet the latter threshold.

## Implementation map

| Responsibility | Source |
|---|---|
| MCP dispatch and tool schemas | [tools.rs](../crates/dq-mcp/src/tools.rs) |
| Index connection, model lifetime and citation writes | [session.rs](../crates/dq-sql/src/session.rs) |
| Cache eligibility, limits and invalidation | [session/cache.rs](../crates/dq-sql/src/session/cache.rs) |
| Batch deduplication and output budget | [scan.rs](../crates/dq-sql/src/scan.rs) |
| Candidate depth, ranking order and pagination | [query/ranked.rs](../crates/dq-sql/src/query/ranked.rs) |
| Page and section search | [query/hierarchy.rs](../crates/dq-sql/src/query/hierarchy.rs) |
| Documentation scoring | [rerank.rs](../crates/dq-sql/src/rerank.rs) |
| Record storage and feedback scoring | [records.rs](../crates/dq-sql/src/records.rs) |
| Fixture generation | [pydantic_eval.py](../scripts/pydantic_eval.py) |
| MCP timings, relevance metrics and release checks | [bench_mcp.py](../scripts/bench_mcp.py) |

## Execution checklist

### 1. Establish the baseline

- [x] Freeze the original labels and record the starting revision, `5aa93a4`.
- [x] Profile process startup, SQLite, model load, encoding and warm retrieval independently.
- [x] Check the top five URLs from the warm engine against the CLI for all 18 questions.
- [x] Capture cold, warm and repeated end-to-end MCP timings using one release process.

The initial profile on 37,581 public sections measured a median 20 ms to load the model, 1 ms to open SQLite, 0.013 ms to encode a question and 4.2 ms for warm hybrid retrieval. These medians are separate measurements. They do not sum to a latency guarantee.

### 2. Keep the engine resident

- [x] Reuse SQLite and a lazily loaded local model across MCP searches and scans.
- [x] Keep CLI and MCP on the same ranking, filtering, pagination and citation logic.
- [x] Preserve the explicit engine override, lexical fallback and payload limits.
- [x] Bound cached results by bytes, count and lifetime. Avoid caching full bodies and task feedback.
- [x] Check external edits, database replacement, disabled feedback and stale revisions.
- [x] Keep the server responsive after invalid requests and failed model loading.

### 3. Expand evaluation before tuning

- [x] Add grounded Pydantic intent questions across available documentation families.
- [x] Build 500+ reproducible identifier probes. Report corpus gaps and ambiguous identifiers.
- [x] Keep authored intents, generated lookups and the original suite separate.
- [x] Obtain independent label review and freeze an unseen holdout before making accuracy claims.

### 4. Compare ranking approaches

- [x] Compare baseline and a local reranker on the same 20 candidates. Return only the requested hits.
- [x] Evaluate relationships between sections, links and pages separately from lexical signals.
- [x] Check exact names, aliases, stale feedback, task isolation and negative examples.
- [x] Benchmark Decisions on approved public fixtures with explicit opt-in. Record failures, latency and cost.
- [ ] Ship a new default only if it helps held-out intents without degrading exact lookups or latency.

### 5. Verify and release

- [x] Run tests, formatting, Clippy, dependency audit, clean install and MCP integration checks.
- [x] Keep deterministic offline checks in CI. Use a stable host for timing comparisons.
- [x] Record commands, fixture versions, actual measurements and remaining risks below.
- [ ] Review the diff before any push. Keep local data, credentials and design records outside the change.

## Decision rules

A cache hit must never conceal an index refresh. A model or index failure must not silently change the reported mode. Compare quality at the same returned size and distinguish a relevant page from a verified citation. Preserve a usable baseline for rollback. Keep network evaluation out of normal queries. Stop a release when a required benchmark is incomplete.

## End-to-end measurements

One release run per configuration on the same 37,581 public sections. All times are milliseconds. The first search loads the model after initialization. Each subsequent pair is median / p95.

| Suite and engine | First search | Distinct | Second pass |
|---|---:|---:|---:|
| Original, 5aa93a4 | 77.19 | 51.43 / 67.73 | 35.02 / 49.13 |
| Original, resident | 76.78 | 5.59 / 12.44 | 0.10 / 0.32 |
| Original, resident + rerank | 106.83 | 6.66 / 12.53 | 0.10 / 0.31 |
| Pydantic questions, resident | 75.63 | 17.88 / 23.73 | 0.13 / 0.23 |
| Pydantic questions, resident + rerank | 74.54 | 17.97 / 24.17 | 0.13 / 0.23 |
| Pydantic identifiers, resident | 72.57 | 1.52 / 2.16 | 1.47 / 1.92 |
| Pydantic identifiers, resident + rerank | 77.61 | 1.63 / 2.20 | 1.59 / 2.11 |

The old MCP path started a CLI process per query. Reusing the reader and model removes repeated initialization. In a separate diagnostic, saving citation locations raised a warm median from 5.3 to about 23 ms. Reusing the location writer with SQLite WAL and NORMAL synchronization reduced that cost. A power failure may lose recent derived locations. Search again to recreate them. Ratings use a separate fully synchronized connection.

Time includes JSON, stdio, retrieval and normal citation handling. It excludes the agent's own inference. The first search is process-cold with a locally available model. OS caches can already be warm. Quantiles from 18 or 30 requests vary by host. Repeat on the release machine before setting a latency budget for the tail.

### Relevance

Counts show how many queries returned an accepted answer at rank one or within five results. The last column shows coverage before reranking at a depth of 20.

| Fixture | Unit | Default first / five | Reranked first / five | Available in 20 |
|---|---|---:|---:|---:|
| search_eval | Page, 18 questions | 8 / 15 | 11 / 15 | 18 |
| pydantic_intents | Section, 30 questions | 5 / 8 | 4 / 11 | 14 |
| pydantic_identifiers | Section, 636 lookups | 380 / 597 | 628 / 635 | 635 |

The first suite retains the original page-prefix scoring. The Pydantic fixtures score exact pages and exact section URLs separately. A long reference page can cover many unrelated questions. Page-level MRR in the report uses the returned depth. Use section metrics for Pydantic release decisions.

The version 1 Pydantic fixtures record input hashes. Five questions per family were written against specific sections before inspecting results. Other valid answers may be missing. The identifier generator excludes ambiguous names across eligible pages or families, then samples by hash. It found 200 AI, 150 Harness, 46 Graph, 15 Settings, 100 Core and 125 validation probes. Only 46 eligible Graph names met the selection rules for 50 slots. These probes test spelling and navigation. They cannot stand in for independent user questions. All three fixtures have been used for tuning.

### Runtime behavior and rollback

- Keep one MCP process alive. Searches and scans share the local model and read-only index. Scans use a consistent snapshot and default to 4,096 output bytes. The CLI uses the same retrieval code for a single search.
- Single searches keep up to 64 entries in FIFO order for 60 seconds. Each serialized key and result pair is capped at 64 KiB. Actual process memory includes object overhead and the model. Full bodies, task rankings and fallback results bypass the cache. Repeats still register locations. The 636-query pass exceeds capacity and measures a mixed workload.
- The reader checks file identity and SQLite data version. External commits invalidate results. For file swaps, close writers and checkpoint the database first. An active WAL during replacement can cause the reader to reject the swap. Restart MCP after replacing model files.
- The optional Rust ranker favors literal identifiers over punctuation-normalized titles. It considers heading coverage, sibling sections and links from distinct candidate pages. This graph exists only for the retrieved window. No persistent graph or Projection Kit service is required. Task feedback remains opt-in.
- Omit `rerank` to restore default ordering. Set `DQ_DQ_SQL_BIN` to a compatible CLI path and restart MCP to use subprocess dispatch for comparison. Remove the override to restore resident search.

## Reproduce

From the repository root, build an isolated documentation index. The first build may download the embedding model. The benchmark uses a SQLite backup in a temporary directory and disables model downloads.

```bash
set -e
work=$(mktemp -d)
cargo build --release --workspace --locked
XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
  target/release/dq-sql rebuild --docs-root "$PWD"
python3 scripts/pydantic_eval.py --check
for suite in search_eval pydantic_intents pydantic_identifiers; do
  args=(--data-home "$work/data" --suite "$suite")
  python3 scripts/bench_mcp.py "${args[@]}" --check-quality
  python3 scripts/bench_mcp.py "${args[@]}" --rerank --check-quality
  python3 scripts/bench_mcp.py "${args[@]}" --candidates
done
```

Use `--bin-dir` with matching binaries from another revision for comparisons. Each run initializes one process, warms it with a separate probe, shuffles twice with seed 42, checks every repeated reply and compares up to 30 replies with the CLI. Normal runs request ten hits. The separate candidate run requests 20. Inspect `actual_modes` for fallback.

CI runs both strategies on a fresh install with `DQ_VERIFY_QUALITY=1`. The quality check enforces the counts above and fails on lexical fallback. Run each strategy again with `--check-goals` in place of `--check-quality` on a stable machine. This enforces the higher accuracy and median speed targets, including the repeat threshold for suites fitting the cache. A passing regression check alone does not authorize release.

The [Decisions benchmark](../README.md#optional-decisions-benchmark) supports `--rerank` for local candidate selection. The live comparison used the default candidates and completed 18 requests. See [the measured results](hierarchy-results.md) before running another paid comparison.
