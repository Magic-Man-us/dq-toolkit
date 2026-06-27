# Doc Search Reference

MCP tool details for documentation search (see [SKILL.md](../SKILL.md)).

## MCP Tools (agent surface)

The agent queries the dq doc index through these MCP tools. `dq-sql` is the backend engine
the MCP shells to — not something the agent calls directly.

```
mcp__plugin_dq-toolkit_dq__search(query, site?, kind="doc", limit?, mode="lexical")
mcp__plugin_dq-toolkit_dq__get(url)             # fetch a record's complete body
mcp__plugin_dq-toolkit_dq__sources(kind="doc")  # list installed doc sets
mcp__plugin_dq-toolkit_dq__manifest()
```

Filter with `site` (a doc set name from `manifest`) and `kind="doc"` to scope to
documentation only.

## Search Modes

`mode` chooses the ranking:

| mode | what it ranks | scope |
|------|---------------|-------|
| `lexical` (default) | BM25 full-text | code + docs |
| `hybrid` | BM25 fused with semantic vectors (reciprocal-rank fusion) | docs only |
| `vector` | pure semantic nearest-neighbour | docs only |

`hybrid` and `vector` embed the query with a local model and search a vector index of doc
bodies; they ignore `kind` (vectors cover docs only). On a labeled eval, `hybrid` materially
raises recall within the top 5 over `lexical` but can push the single best exact-term hit
down — so prefer `hybrid` for concept/intent queries where keywords alone miss, and `lexical`
when you want the one precise term match at rank 1. `lexical` stays the default and is the
right call for an identifier, config key, or error string the docs contain verbatim.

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

Searches `symbols_fts` (FTS5 over title and body) using BM25.

Tokenization:
- Lowercases text.
- Keeps letters, numbers, `_`, `#`, and `-`.
- Replaces other punctuation with spaces.
- Drops one-character tokens.

If results are weak, search important identifiers separately. If a hit is `truncated`, call
`mcp__plugin_dq-toolkit_dq__get(url)` for the full body.
