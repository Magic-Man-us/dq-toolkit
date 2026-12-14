# Query Examples

Use these when a concrete tool-call pattern is needed.

## Doc Search

```
mcp__plugin_dq-toolkit_dq__search_index("field_validator mode before", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search_index("Iterator collect Result Vec", site="rust", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search_index("plugin skills SKILL.md frontmatter", site="claude-code", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__list_sources(kind="doc")
```

For a concept/intent query, the default hybrid mode tolerates paraphrase, but salient
identifiers in the query string still rank best. Split a broad question into the specific
names involved and search them separately, and use `mode="lexical"` when you know the exact name.

## Scoped By Set

```
mcp__plugin_dq-toolkit_dq__search_index("BaseModel", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search_index("model_validate", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search_index("validators", site="pydantic", kind="doc", limit=5)
```

## Fetch Full Body

```
mcp__plugin_dq-toolkit_dq__get_record("<url from a truncated search hit>")
```

## Refresh A Stale Or Truncated Record Live

`get_record` returns the stored body; `fetch_doc_page` re-fetches the record's current page (cleaned to
text). Only a url already in the index, taken verbatim from a hit.

```
mcp__plugin_dq-toolkit_dq__fetch_doc_page("<doc-record url from a search/get hit>")
```

## No Results: Confirm The Set Is Loaded

```
mcp__plugin_dq-toolkit_dq__search_index("<query>", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__list_sources(kind="doc")   # confirm the set is loaded
mcp__plugin_dq-toolkit_dq__list_repos()            # list all sources
```

## Repair Stale Doc Records And Rebuild

```bash
dq-ingest normalize data/<name>.jsonl -i
dq-ingest validate data/<name>.jsonl
dq-ingest quality data/<name>.jsonl --threshold 50 --fix
dq-sql rebuild
make deploy
```
