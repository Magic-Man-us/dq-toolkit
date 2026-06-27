# Troubleshooting

Use this file when doc search or deploy behavior looks wrong. For stale code-search indexes, see the `code-search` skill.

## No Results

Try this sequence:

```
mcp__plugin_dq-toolkit_dq__search("<query>", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__sources(kind="doc")   # confirm the set is loaded
mcp__plugin_dq-toolkit_dq__manifest()            # list all sources
```

Then:

- Remove `site` filter and rerun.
- Search identifiers separately.
- Use API-shaped terms: function names, config keys, or error text.

## Missing Doc Set

- Check `mcp__plugin_dq-toolkit_dq__sources(kind="doc")` to confirm the set is in `code.db`.
- Run `dq-sql rebuild` to reload all doc sets from `data/*.jsonl`.
- If the JSONL is missing, run the `resolve-doc-source` skill to re-ingest.

## Stale Doc Records

Repair the JSONL and rebuild (full workflow lives in the `resolve-doc-source` skill):

```bash
dq-ingest normalize data/<name>.jsonl -i
dq-ingest validate data/<name>.jsonl
dq-ingest quality data/<name>.jsonl --threshold 50 --fix
dq-sql rebuild
make deploy
```

## Build Warnings

`dq-sql rebuild` warns about empty title, empty body, empty `source_site`, missing URL, or zero loaded records. Fix the JSONL data, then rerun `dq-sql rebuild`.
