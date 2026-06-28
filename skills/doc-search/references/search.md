# Doc Search Reference

MCP tool details for documentation search (see [SKILL.md](../SKILL.md)).

## MCP Tools (agent surface)

The agent queries the dq doc index through these MCP tools (the `dq-sql` backend is what
the MCP shells to, not a surface the agent calls directly): `search(query, site?, kind="doc",
category?, limit?, offset?, full?, max_chars?)`, `get(url)` for a record's complete body,
`sources(kind="doc")` to list installed doc sets, and `manifest()`. Runnable call patterns
are in [examples/commands.md](../examples/commands.md).

Filter with `site` (a doc set name from `manifest`) and `kind="doc"` to scope to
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

Use `site` to scope to a known set. Discover available sets with `manifest()` or
`sources(kind="doc")`.

## Search Semantics

Searches `symbols_fts` (FTS5 over the `signature` and `body` columns - a record's `title`
is stored in `signature`) using BM25.

Tokenization is FTS5's stock `porter unicode61`: Unicode-aware, case-insensitive, with
Porter stemming (so "validators" matches "validate"). Punctuation - including `_`, `#`, and
`-` - separates tokens; there is no custom tokenizer.

If results are weak, search important identifiers separately. If a hit is `truncated`, call
`mcp__plugin_dq-toolkit_dq__get(url)` for the full stored body. If that stored body is itself
truncated or looks stale, `mcp__plugin_dq-toolkit_dq__fetch(url)` re-fetches the record's
**live** page (cleaned to text) - but only a url already in the index, taken verbatim from a
hit; it refuses any non-record url and any non-public address.
