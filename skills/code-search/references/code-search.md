# Code Search Reference

MCP tool and SQLite details for repo-wide code search (see [SKILL.md](../SKILL.md)).

## MCP Tools (agent surface)

The agent queries the dq index through these MCP tools. `dq-sql` is the backend engine the
MCP shells to — not something the agent calls directly.

| Intent | MCP tool |
|--------|----------|
| Full-text over symbols/docs | `mcp__plugin_dq-toolkit_dq__search(query, kind?, site?, category?, limit?, offset?, full?, max_chars?)` |
| Fetch full record body | `mcp__plugin_dq-toolkit_dq__get(url)` |
| Fetch several bodies at once | `mcp__plugin_dq-toolkit_dq__get_many(urls, max_chars?)` |
| Go to definition | `mcp__plugin_dq-toolkit_dq__def(name)` |
| Find references / callers | `mcp__plugin_dq-toolkit_dq__refs(name, site?, context?)` |
| Definition(s) + references in one call | `mcp__plugin_dq-toolkit_dq__explore(name, site?, max_refs?, context?)` |
| Regex over raw source | `mcp__plugin_dq-toolkit_dq__grep(pattern, lang?, site?)` |
| Structural (tree-sitter) | `mcp__plugin_dq-toolkit_dq__ast(query, lang, site?)` — `lang` required |
| List indexed repos | `mcp__plugin_dq-toolkit_dq__manifest()` |
| List sources by kind | `mcp__plugin_dq-toolkit_dq__sources(kind?)` |
| Inspect DB schema | `mcp__plugin_dq-toolkit_dq__schema()` |

Typical flow:

```
search("index_repo Shard", kind="code")      # find candidates
def("index_repo")                            # go to definition
refs("DocRecord", site="dq-toolkit")         # find callers
get(url)                                     # full body when truncated=true
```

Use `grep` or `ast` only when symbol/body search is not enough.

## Refreshing the Index

Run **`dq-scan refresh && dq-sql index`** to rebuild:

```bash
dq-scan refresh              # sync GitHub clone cache (clone/pull)
dq-sql index                 # scan clone cache into code.db (HEAD-gated)
dq-sql index --repo <dir>    # index one working-tree repo, bypassing HEAD gate
dq-sql rebuild               # repopulate both code and docs
```

The SessionStart hook runs `dq-sql index --repo <active>` automatically when a session opens in a GitHub repo.

## SQLite Tables

Run `mcp__plugin_dq-toolkit_dq__schema()` before writing direct SQL against the DB.

| Table | Purpose |
|-------|---------|
| `sources` | Registry per indexed repo or doc set. `kind` = `code` or `doc`. |
| `symbols` | One row per indexed code symbol or doc record. |
| `symbols_fts` | FTS5 over symbol signature and body. |
| `defs` | Definition locations. |
| `refs` | Name occurrence locations. |
| `edges` | Symbol relationships: `inherits`, `contains`. |

Human views: `v_symbols`, `v_defs`, `v_def_refs`, `v_repos`.

## Troubleshooting

Stale or missing results — run `dq-scan refresh && dq-sql index` or rebuild manually:

```bash
dq-sql index --repo <current-repo>
dq-scan refresh && dq-sql index
```

The SQLite DB is a derived cache — rebuild with `dq-sql index` or `dq-sql rebuild` rather than hand-editing rows.
