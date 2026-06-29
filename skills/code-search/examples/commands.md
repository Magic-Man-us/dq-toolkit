# Code Search Examples

Use these when a concrete tool-call pattern is needed.

## Symbol Search & Navigation

```
mcp__plugin_dq-toolkit_dq__search_index("index_repo Shard", kind="code", limit=5)
mcp__plugin_dq-toolkit_dq__goto_definition("index_repo")
mcp__plugin_dq-toolkit_dq__find_references("DocRecord", site="dq-toolkit")
mcp__plugin_dq-toolkit_dq__get_record("<url from a truncated search hit>")
```

## Raw Search

```
mcp__plugin_dq-toolkit_dq__grep_source("struct .*Config", lang="rust", site="dq-toolkit")
mcp__plugin_dq-toolkit_dq__ast_query("(function_item name: (identifier) @name)", lang="rust", site="dq-toolkit")
```

## Discovery & Schema

```
mcp__plugin_dq-toolkit_dq__inspect_schema()
mcp__plugin_dq-toolkit_dq__list_repos()
mcp__plugin_dq-toolkit_dq__list_sources(kind="code")
mcp__plugin_dq-toolkit_dq__search_index("BM25 index", site="dq-toolkit")
```

## Refresh

```bash
dq-scan refresh              # sync GitHub clone cache (clone/pull)
dq-sql index                 # scan clone cache into code.db (HEAD-gated)
dq-sql index --repo <dir>    # index one working-tree repo, bypassing HEAD gate
dq-sql rebuild               # repopulate both code and docs
```

## Recover Stale Or Missing Results

```bash
dq-sql index --repo <current-repo>
dq-scan refresh && dq-sql index
```
