---
context: fork
name: code-search
description: Find, trace, or investigate code across local or GitHub repos through the dq index - where a symbol is defined, who references it, an existing pattern to reuse, what changed in recent commits, whether a change is risky, or how data flows upstream/downstream. Returns cited findings (file#Lstart-Lend, commit SHA). For third-party library docs use doc-search; to refresh the index run `dq-scan refresh && dq-sql index`.
agent: code-research
metadata:
  - name: dq index
    description: The dq MCP index is the primary surface - it spans every indexed repo and returns whole symbol bodies with exact file#Lstart-Lend locations. Use it before grepping or reading whole files.
  - name: dq tools
    description: The dq tools are the MCP shell commands for symbol search, definition, references, and full-text search. They return cited findings and notes on stale sources.
  - author: magic-man
  - tags:
    - code
    - search
    - trace
    - investigate

---

# Code Search

Find, trace, or investigate code for this request: **$ARGUMENTS**

The dq MCP index is the primary surface - it spans every indexed repo and returns whole symbol
bodies with exact `file#Lstart-Lend` locations. Use it before grepping or reading whole files.
The full method - locating and indexing a local or GitHub target, tracing callers/callees,
reading commits and diffs, flagging risky changes - is in your agent system prompt. Return tight,
cited findings. If no request was given above, ask for the symbol, file, repo, or change to
investigate.

## The dq tools

For a single "where is X / who calls X", the key calls:

- Trace a symbol in one call (definition(s) + body + references): `mcp__plugin_dq-toolkit_dq__explore(name, site?, max_refs?, context?)` - prefer this over chaining `def` -> `get` -> `refs`; references are capped at `max_refs` (default 50), full count in `total_references`
- Go to definition: `mcp__plugin_dq-toolkit_dq__def(name)`
- Find references / callers: `mcp__plugin_dq-toolkit_dq__refs(name, site?, context?)` - `context=True` carries each call site's source line in `text`
- Full-text over symbols/docs: `mcp__plugin_dq-toolkit_dq__search(query, kind="code", site?, limit?, full?, offset?)` - `full=True` inlines each truncated hit's `body`; `offset` pages deeper and `total` reports the full match count
- Regex, structural, and discovery tools: the full tool table is in [references/code-search.md](references/code-search.md)

Every tool carries a `note` (and most wrap a `results` array - `search` also adds `total`;
`explore` returns `{definitions, references, total_references, note}` instead). Relay `note` to
the user when present - it signals a stale source (e.g. "dq index may be stale - foo (47d ago);
refresh with `dq-scan refresh && dq-sql index`").

Call `mcp__plugin_dq-toolkit_dq__manifest()` for the indexed repos and their symbol counts; if it returns nothing, the index isn't built - run `dq-scan refresh && dq-sql index`.

## Discipline

- Don't grep or read whole files first: `def`/`refs`/`search` are faster and complete. Reach for `grep`/`ast` only when symbol search isn't enough.
- The index auto-refreshes for the current repo at SessionStart; run `dq-scan refresh && dq-sql index` to rebuild. Stale or missing results usually mean a refresh is due.
- `dq-sql` is the backend engine the MCP shells to, not a surface the agent calls directly.

## References

- [references/code-search.md](references/code-search.md) - Full MCP tool table, refresh commands, SQLite schema, troubleshooting
- [references/investigation.md](references/investigation.md) - Locate/index a target, commit & change analysis, bug/risk hunting, upstream/downstream tracing
- [references/architecture.md](references/architecture.md) - Crate roles and data flow, for modifying dq-toolkit internals
- [examples/commands.md](examples/commands.md) - Single-symbol tool-call patterns
- [examples/investigation.md](examples/investigation.md) - Index a target, review commits, trace a data path, find risk

