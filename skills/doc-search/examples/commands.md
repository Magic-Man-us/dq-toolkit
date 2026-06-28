# Query Examples

Use these when a concrete tool-call pattern is needed.

## Doc Search

```
mcp__plugin_dq-toolkit_dq__search("field_validator mode before", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("Iterator collect Result Vec", site="rust", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("plugin skills SKILL.md frontmatter", site="claude-code", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__sources(kind="doc")
```

For a concept/intent query, put the salient identifiers in the query string - search is BM25
lexical, so it matches terms the docs contain, not paraphrases. Split a broad question into
the specific names involved and search them separately.

## Scoped By Set

```
mcp__plugin_dq-toolkit_dq__search("BaseModel", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("model_validate", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("validators", site="pydantic", kind="doc", limit=5)
```

## Fetch Full Body

```
mcp__plugin_dq-toolkit_dq__get("<url from a truncated search hit>")
```

## Refresh A Stale Or Truncated Record Live

`get` returns the stored body; `fetch` re-fetches the record's current page (cleaned to
text). Only a url already in the index, taken verbatim from a hit.

```
mcp__plugin_dq-toolkit_dq__fetch("<doc-record url from a search/get hit>")
```

## No Results: Confirm The Set Is Loaded

```
mcp__plugin_dq-toolkit_dq__search("<query>", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__sources(kind="doc")   # confirm the set is loaded
mcp__plugin_dq-toolkit_dq__manifest()            # list all sources
```

## Repair Stale Doc Records And Rebuild

```bash
dq-ingest normalize data/<name>.jsonl -i
dq-ingest validate data/<name>.jsonl
dq-ingest quality data/<name>.jsonl --threshold 50 --fix
dq-sql rebuild
make deploy
```
