# Code Search Reference

MCP tool and SQLite details for repo-wide code search (see [SKILL.md](../SKILL.md)).

## MCP Tools (agent surface)

The agent queries the dq index through these MCP tools. `dq-sql` is the backend engine the
MCP shells to - not something the agent calls directly.

| Intent | MCP tool |
|--------|----------|
| Full-text over symbols/docs | `mcp__plugin_dq-toolkit_dq__search_index(query, kind?, site?, category?, limit?, offset?, full?, max_chars?)` |
| Fetch full record body | `mcp__plugin_dq-toolkit_dq__get_record(url)` |
| Fetch several bodies at once | `mcp__plugin_dq-toolkit_dq__get_records(urls, max_chars?)` |
| Go to definition | `mcp__plugin_dq-toolkit_dq__goto_definition(name)` |
| Find references / callers | `mcp__plugin_dq-toolkit_dq__find_references(name, site?, context?)` |
| Definition(s) + references in one call | `mcp__plugin_dq-toolkit_dq__explore_symbol(name, site?, max_refs?, context?)` |
| Regex over raw source | `mcp__plugin_dq-toolkit_dq__grep_source(pattern, lang?, site?)` |
| Structural (tree-sitter) | `mcp__plugin_dq-toolkit_dq__ast_query(query, lang, site?)` - `lang` required: `python`, `rust`, `typescript`, `javascript` or `go` |
| List indexed repos | `mcp__plugin_dq-toolkit_dq__list_repos()` |
| List sources by kind | `mcp__plugin_dq-toolkit_dq__list_sources(kind?)` |
| Inspect DB schema | `mcp__plugin_dq-toolkit_dq__inspect_schema()` |

A typical flow is `search_index` (find candidates), then `goto_definition` (go to definition), then `find_references` (find callers), then `get_record(url)` (full body when `truncated=true`). Runnable patterns are in [examples/commands.md#symbol-search--navigation](../examples/commands.md#symbol-search--navigation). Use `grep_source` or `ast_query` only when symbol/body search is not enough.

## Refreshing the Index

`dq-scan refresh` syncs the GitHub clone cache (clone/pull); `dq-sql index` scans that cache into `code.db` (HEAD-gated); `dq-sql index --repo <dir>` indexes one working-tree repo, bypassing the HEAD gate; `dq-sql rebuild` repopulates both code and docs. Runnable forms are in [examples/commands.md#refresh](../examples/commands.md#refresh).

The SessionStart hook runs `dq-sql index --repo <active>` automatically when a session opens in a GitHub repo.

## SQLite Tables

Run `mcp__plugin_dq-toolkit_dq__inspect_schema()` before writing direct SQL against the DB.

| Table | Purpose |
|-------|---------|
| `list_sources` | Registry per indexed repo or doc set. `kind` = `code` or `doc`. |
| `symbols` | One row per indexed code symbol or doc record. |
| `symbols_fts` | FTS5 over symbol signature and body. |
| `defs` | Definition locations. |
| `find_references` | Name occurrence locations. |
| `edges` | Symbol relationships: `inherits`, `contains`. |+

Human views: `v_symbols`, `v_defs`, `v_def_refs`, `v_repos`.

## Troubleshooting

Stale or missing results: run `dq-scan refresh && dq-sql index`, or rebuild manually with `dq-sql index --repo <current-repo>` (runnable forms in [examples/commands.md#recover-stale-or-missing-results](../examples/commands.md#recover-stale-or-missing-results)). The SQLite DB is a derived cache - rebuild with `dq-sql index` or `dq-sql rebuild` rather than hand-editing rows.
