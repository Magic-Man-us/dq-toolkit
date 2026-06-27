# Code Search Examples

Use these when a concrete tool-call pattern is needed.

## Symbol Search & Navigation

```
mcp__plugin_dq-toolkit_dq__search("index_repo Shard", kind="code", limit=5)
mcp__plugin_dq-toolkit_dq__def("index_repo")
mcp__plugin_dq-toolkit_dq__refs("DocRecord", site="dq-toolkit")
mcp__plugin_dq-toolkit_dq__get("<url from a truncated search hit>")
```

## Raw Search

```
mcp__plugin_dq-toolkit_dq__grep("struct .*Config", lang="rust", site="dq-toolkit")
mcp__plugin_dq-toolkit_dq__ast("(function_item name: (identifier) @name)", lang="rust", site="dq-toolkit")
```

## Discovery & Schema

```
mcp__plugin_dq-toolkit_dq__schema()
mcp__plugin_dq-toolkit_dq__manifest()
mcp__plugin_dq-toolkit_dq__sources(kind="code")
mcp__plugin_dq-toolkit_dq__search("BM25 index", site="dq-toolkit")
```

## Refresh

```bash
dq-scan refresh && dq-sql index    # sync clone cache + index
dq-sql index --repo /path/to/repo  # single repo, bypasses HEAD gate
```
