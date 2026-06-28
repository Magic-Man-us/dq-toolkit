---
name: doc-search
description: Answer library/API/config/behavior questions from the dq MCP tools - installed doc sets, offline, cited - instead of memory or the web. Use when you are about to write or explain code that calls a third-party library or tool, or to confirm an API signature, config option, or documented behavior. To search your own source code use code-search; to add a doc set use resolve-doc-source.
---

# Doc Search

Answer library/API/config/behavior questions from the dq MCP tools, not from memory and not by
fetching the web. dq has the installed docs offline; use it.

## Default: dispatch the dq-research agent

For anything beyond a single trivial fact - comparing options, multi-step research, "how does X
work", confirming a full signature or config block - dispatch the `dq-toolkit:dq-research`
agent with the question:

> Agent(subagent_type "dq-toolkit:dq-research", "<the user's actual question>")

It owns the dq MCP tools: it searches docs and code, retrieves full records (not just snippets),
and returns the exact answer with citations on its own context, so the results don't clog yours.
It never guesses an API; if the index lacks it, it says so.

Several independent questions at once? Dispatch one `dq-research` per question in a single
message - they run in parallel, each on its own context, and you synthesize the returned
answers. One question -> one agent.

## Quick path: one MCP tool call inline

When you need a single value right now (one signature, one config key) and a subagent round-trip
isn't worth it, call the tool directly:

- `mcp__plugin_dq-toolkit_dq__search(query, kind="doc", site?, category?, limit?, offset?, full?, max_chars?)` - ranked hits, each with a match-centered `snippet`, a `truncated` flag, and a `url`; `offset` pages deeper and `total` reports the full match count. Ranking is BM25 full-text (lexical only - no semantic/vector mode).
- Pass `full=True` to get each truncated hit's complete `body` inline; otherwise, if a hit's `truncated` is true, call `mcp__plugin_dq-toolkit_dq__get(url)` for the full body. To pull several bodies at once, `mcp__plugin_dq-toolkit_dq__get_many(urls)`.
- `get(url)` returns the *stored* body; when that record looks stale or its stored body is itself truncated, `mcp__plugin_dq-toolkit_dq__fetch(url)` re-fetches that page's **live** text (cleaned to readable form). Only a url already in the index (paste it verbatim from a hit) - it refuses non-record and non-public addresses, and won't discover new pages.
- `mcp__plugin_dq-toolkit_dq__sources(kind="doc")` - list installed doc sets.

Every tool carries a `note` (the doc tools wrap a `results` array; `search` also adds `total`).
Relay `note` to the user when present - it signals a stale source (e.g. "dq index may be stale -
pydantic (47d ago); refresh with `dq-scan refresh && dq-sql index`").

Put concrete identifiers in the query (function/type/config/command names, exact error text).
Scope with `site` (a doc set) or `kind="doc"`.

## Discipline

- Never guess a third-party API/config/behavior, and never WebFetch when dq has the set - dq returns the exact, cited text. If dq genuinely lacks it, say so (then the web is a fair fallback).
- Don't hard-code the installed set list; `mcp__plugin_dq-toolkit_dq__sources(kind="doc")` (or `manifest`) is the source of truth.

## Boundaries

- Read-only. To add, repair, rebuild, or deploy a doc set, use the resolve-doc-source skill.
- To search source code (definitions, references, examples), use the code-search skill.

## References

- [references/search.md](references/search.md) - Query strategy, filters, search semantics
- [references/schemas.md](references/schemas.md) - Exact search/get/info JSON shapes and config shape
- [references/troubleshooting.md](references/troubleshooting.md) - No results, missing doc set, stale records
- [examples/commands.md](examples/commands.md) - Concrete tool-call patterns
- [examples/schemas.md](examples/schemas.md) - Search/sources/JSONL/config shapes

