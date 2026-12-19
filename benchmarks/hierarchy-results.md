# Hierarchical retrieval and Decisions

**Keep default ranking unchanged.** The local hierarchy reduced latency on longer questions. Its improvement on the tuning questions did not carry over to the independently selected questions. The remote comparison ran on a separate, approved set of public pages.

## Search results

The local tests used release binaries, the same 37,581 public sections and ten results per request. Each pair counts accepted answers at rank one and within five. Pydantic requires the exact section URL. The original suite uses page prefixes.

| Suite | Default first / five | Hierarchy first / five | Default median | Hierarchy median |
|---|---:|---:|---:|---:|
| 30 Pydantic tuning questions | 5 / 8 | 8 / 12 | 17.79 ms | 6.56 ms |
| 18 Pydantic holdout questions | 5 / 13 | 4 / 12 | 20.48 ms | 8.35 ms |
| 18 Claude Code and Strands questions | 8 / 15 | 8 / 14 | 5.52 ms | 5.47 ms |

The hierarchy medians for tuning and original queries are medians of three process medians with seeds 1, 2 and 3. Other entries are single runs with seed 42. The holdout used one run per strategy after freezing the code. Holdout p95 fell from 28.20 to 13.98 ms. Exact section hits within ten increased from 14 to 16, but fewer reached the first five. First-place and top-five release targets remain unmet. The holdout has now been evaluated. Reserve new questions before tuning further.

The [holdout](../eval/pydantic_holdout.json) has three questions per family. The fixture checker verifies the frozen digest, source hashes and disjoint sections against the tuning intents. The [independent review](pydantic-labels.md) flagged three questions and identified nine additional candidate sections. Scoring uses the original labels. No human adjudication has occurred.

With both flags enabled, the 636 single-identifier probes retained 628 first and 635 top-five section hits. The median was 1.63 ms. These probes bypass page expansion.

## Why prose was slow

Three trials on the 30 questions measured the lexical, vector and hybrid paths separately. At four words their medians were 1.16, 1.41 and 2.52 ms. At full length they reached 16.69, 1.45 and 18.23 ms. Every full question fell back from all terms to any term. That matched a median 7,024.5 of 7,849 Pydantic rows. A SQLite diagnostic measured 4.62 ms counting these matches and 11.55 ms ordering them.

For multiword documentation queries, the opt-in path keeps the full vector input and uses up to 12 focused lexical terms. Each retrieval method contributes at most 50 rows. After URL deduplication, the engine accumulates evidence by parent page. It scores sections by initial rank, page support, URL, heading and the first 2,000 body characters. A sparse pool can grow to 50 rows by examining up to 40 indexed fragments per page on six pages with the same filters. Pagination follows scoring. The total covers the candidate set and can reach 100 in hybrid mode.

An experiment expanding all six pages returned 8 first, 11 top-five and 19 top-20 sections at 6.97 ms median. Using 150 candidates per method without expansion returned 8, 12 and 18 at 8.14 ms. Limiting sibling expansion to sparse pools retained 8, 12 and 19 on the final depth-20 check. The checks used equal response limits. On dense queries the change comes from term selection and page-aware scoring, with no extra sibling fetch.

## Candidate coverage at depth 20

Each cell shows accepted pages / exact sections, out of five questions per family.

| Family | Default | Hierarchy |
|---|---:|---:|
| AI | 5 / 1 | 4 / 1 |
| Graph | 5 / 3 | 5 / 4 |
| Harness | 4 / 2 | 5 / 4 |
| Settings | 5 / 4 | 5 / 5 |
| Core | 4 / 2 | 4 / 3 |
| Validation | 2 / 2 | 2 / 2 |
| Total | 25 / 14 | 25 / 19 |

The hierarchy recovered the conversation transaction and custom error pages. It lost the streaming output and schema validator pages. Runtime model creation, typed list validation and cross-field validation missed under both approaches. The review identifies alternative guides for two of those misses.

## Ranking signals and task feedback

Separate release builds disabled sibling or link contributions while retaining the heading and URL scores. These trials used the existing top-20 reranker without hierarchy.

| Signals | Original first / five | Pydantic tuning first / five |
|---|---:|---:|
| Heading and URL | 8 / 15 | 5 / 8 |
| Add sibling sections only | 10 / 15 | 4 / 11 |
| Add links only | 9 / 15 | 5 / 8 |
| Add both | 11 / 15 | 4 / 11 |

Task-specific feedback was excluded from the public comparisons. In the controlled [feedback tests](../crates/dq-sql/tests/feedback.rs), a fresh rating moved the third match to first. Ambiguous, expired and revised records lost that effect. This verifies behavior only.

## Live Decisions comparison

One preliminary request validated connectivity. The measured run then made 18 requests to Decisions with the default top five passages from the pinned original fixture. All 18 succeeded with no fallback. The times include a fresh local CLI process per query. They cannot be compared directly to resident MCP timings.

| Strategy | First | Within five | MRR at five | Median | p95 |
|---|---:|---:|---:|---:|---:|
| Local CLI | 8 | 15 | 0.611 | 36.5 ms | 50.6 ms |
| CLI plus Decisions | 13 | 15 | 0.761 | 351.1 ms | 788.7 ms |

Reordering the five passages cannot recover the other three answers. No Pydantic questions or private records were sent. The 18 responses reported 28,780 input tokens and zero output tokens. At the [published uncached rate](https://developers.openai.com/api/docs/guides/decisions#pricing-and-availability) of $0.10 per million input tokens, the estimate is $0.002878 for the measured run, $0.000160 per successful request or $0.000221 per correct first result. This excludes the preliminary probe and any cache or processing-tier adjustments. Actual billing was not checked.

## Reproduce

Build the [isolated public index](search-goal.md#reproduce) first. Run from the repository root in the same shell.

```bash
for seed in 1 2 3; do
  python3 scripts/bench_mcp.py --data-home "$work/data" --suite pydantic_intents --hierarchical --seed "$seed"
done
python3 scripts/bench_mcp.py --data-home "$work/data" --suite pydantic_intents --hierarchical --candidates
python3 scripts/bench_mcp.py --data-home "$work/data" --suite pydantic_holdout --hierarchical --check-goals
```

The last command exits unsuccessfully while the accuracy targets are unmet. Omit `--hierarchical` for the default comparison. Follow the [separate Decisions instructions](../README.md#optional-decisions-benchmark) for an explicitly authorized paid run.
