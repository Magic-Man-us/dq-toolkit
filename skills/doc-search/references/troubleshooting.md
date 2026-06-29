# Troubleshooting

Use this file when doc search or deploy behavior looks wrong. For stale code-search indexes, see the `code-search` skill.

## No Results

Re-run the search, then `list_sources(kind="doc")` to confirm the set is loaded, then `list_repos()`
to list all sources (runnable in [examples/commands.md#no-results-confirm-the-set-is-loaded](../examples/commands.md#no-results-confirm-the-set-is-loaded)). Then:

- Remove `site` filter and rerun.
- Search identifiers separately.
- Use API-shaped terms: function names, config keys, or error text.

## Missing Doc Set

- Check `mcp__plugin_dq-toolkit_dq__list_sources(kind="doc")` to confirm the set is in `code.db`.
- Run `dq-sql rebuild` to reload all doc sets from `data/*.jsonl`.
- If the JSONL is missing, run the `resolve-doc-source` skill to re-ingest.

## Stale Doc Records

Repair the JSONL and rebuild: `dq-ingest normalize` (in place), then `dq-ingest validate`, then
`dq-ingest quality --threshold 50 --fix`, then `dq-sql rebuild`, then `make deploy`. The full
workflow lives in the `resolve-doc-source` skill; the runnable sequence is in
[examples/commands.md#repair-stale-doc-records-and-rebuild](../examples/commands.md#repair-stale-doc-records-and-rebuild).

## Validation

`dq-ingest validate <file.jsonl>` reports per-record issues - `empty title`, `empty md_text`, `empty source_site`, `empty url`, or `missing anchor` (one line each). `dq-sql rebuild` itself does not field-check; it prints only the record count it loaded (and errors out on malformed JSON). So: fix the JSONL, re-run `dq-ingest validate`, then `dq-sql rebuild`.
