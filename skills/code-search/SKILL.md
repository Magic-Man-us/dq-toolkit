---
name: code-search
description: Find where something is defined, what references it, or an existing example across the codebase through the dq MCP tools - every indexed repo at once, whole symbol bodies with exact locations. Use when you need to locate a definition, find callers, or avoid duplicating an existing pattern, before grepping or hand-exploring. For third-party library docs use doc-search; to refresh the index run `dq-scan refresh && dq-sql index`.
---

# Code Search

Find code through the dq MCP tools, not by grepping or reading whole files, when the task is
"where is this defined", "what references this", "find an example", or "don't duplicate an
existing pattern". The MCP spans every indexed repo and returns full symbol bodies with exact
`file#Lstart-Lend` locations.

## Default: dispatch the dq-research agent

For exploration beyond a single lookup - tracing a feature, mapping callers, finding the right
existing pattern across repos - dispatch the `dq-toolkit:dq-research` agent:

> Agent(subagent_type "dq-toolkit:dq-research", "<what you're trying to find>")

It owns the dq MCP tools (code and docs), runs the right `def`/`refs`/`search`/`grep` queries,
and returns the exact symbols with locations on its own context, so the search churn stays out
of yours.

Several independent lookups at once? Dispatch one `dq-research` per lookup in a single
message - they run in parallel, each on its own context, and you synthesize the returned
answers. One lookup -> one agent.

## Quick path: one MCP tool call inline

For a single "where is X / who calls X", call the tool directly:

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
- [references/architecture.md](references/architecture.md) - Crate roles and data flow, for modifying dq-toolkit internals
- [examples/commands.md](examples/commands.md) - Concrete tool-call patterns

