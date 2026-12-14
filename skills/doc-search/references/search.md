# Doc Search Reference

MCP tool details for documentation search (see [SKILL.md](../SKILL.md)).

## MCP Tools (agent surface)

The agent queries the dq doc index through these MCP tools (the `dq-sql` backend is what
the MCP shells to, not a surface the agent calls directly): `search_index(query, site?, kind="doc",
category?, limit?, offset?, full?, max_chars?)`, `get_record(url)` for a record's complete body,
`list_sources(kind="doc")` to list installed doc sets, and `list_repos()`. Runnable call patterns
are in [examples/commands.md#doc-search](../examples/commands.md#doc-search).

Filter with `site` (a doc set name from `list_repos`) and `kind="doc"` to scope to
documentation only.

## Query Strategy

Make queries implementation-shaped:

| Need | Query shape |
|------|-------------|
| Function signature | Function name plus parameter or mode. |
| Config option | Config key plus library/tool name. |
| Error | Exact error phrase plus involved API. |
| Concept | Concept plus object type or "example". |
| Cross-library behavior | Search each relevant set separately. |

Prefer two targeted searches over one broad search.

Use `site` to scope to a known set. Discover available sets with `list_repos()` or
`list_sources(kind="doc")`.

## Search Semantics

Searches `symbols_fts` (FTS5 over the `signature` and `body` columns - a record's `title`
is stored in `signature`) using BM25, and in the default `mode="hybrid"` fuses that ranking
with a KNN over doc-record vectors (`symbols_vec`, sqlite-vec) by weighted reciprocal rank,
BM25 counting double. Rows sharing a url fuse as one document. `mode="lexical"` is BM25 alone;
`mode="vector"` is the KNN alone. Code records have no vectors and always rank lexically.

Tokenization is FTS5's stock `porter unicode61`: Unicode-aware, case-insensitive, with
Porter stemming (so "validators" matches "validate"). Punctuation - including `_`, `#`, and
`-` - separates tokens; there is no custom tokenizer.

If results are weak, search important identifiers separately. If a hit is `truncated`, call
`mcp__plugin_dq-toolkit_dq__get_record(url)` for the full stored body. If that stored body is itself
truncated or looks stale, `mcp__plugin_dq-toolkit_dq__fetch_doc_page(url)` re-fetches the record's
**live** page (cleaned to text) - but only a url already in the index, taken verbatim from a
hit; it refuses any non-record url and any non-public address.
