# Command line

[Overview](../README.md) · [MCP server](mcp.md) · [Index and storage](index.md)

Start with the [quickstart](../README.md#quickstart). Each command accepts `--help`. The Claude Code plugin manages its own binaries. Install the standalone commands if you also want them on your shell path.

| Command | Use it to |
|---|---|
| `dq-sql` | Build, inspect and search the local index |
| `dq-mcp` | Serve the index to a stdio MCP client |
| `dq-scan` | Clone or refresh GitHub repositories |
| `dq-ingest` | Prepare documentation sources in a writable checkout |

## Find documentation

```bash
dq-sql sources --kind doc
dq-sql search model_validate --kind doc --site pydantic --mode lexical -k 3
dq-sql search 'overriding dependencies in tests' --site pydantic --category ai --json
```

Copy the `url` of a result into `dq-sql get '<url>' --json`. Use `--json --full --max-chars 4000` on a search to include text for truncated hits.

The `pydantic` site contains validation, AI, settings and overview records. Use `pydantic_ai`, `pydantic_settings` or `pydantic_hub` as shortcuts for the `ai`, `settings` or `overview` category. Results show the canonical site name. Explicit category filters still apply.

## Search a repository

Run this from a Git working tree you want to index. DQ stores source text in the [local index](index.md). Replace `index_repo` with a symbol from your project.

```bash
dq-sql index --repo "$PWD"
dq-sql sources --kind code
dq-sql def index_repo --json
dq-sql refs index_repo --limit 20 --context --json
```

With a positive `--limit`, reference lookups report `truncated` in JSON. Only the returned references load source lines. Omit the limit to get every reference.

For a GitHub clone cache, review `dq-scan --help` first. The optional `dq-scan refresh` command uses Git and the authenticated GitHub CLI to clone or update repositories. Run `dq-sql index` afterward. Local indexing alone requires no GitHub login.

## Choose a mode

Use `--mode lexical` for exact names. The default `hybrid` combines keyword and semantic matching. Use `--mode vector` for documentation similarity alone. Code search uses keywords. Inspect `mode` in JSON output for the mode actually used.

## Search performance and ranking

For repeated lookups, keep one MCP session open. Use `scan_index` for several checks with a shared response budget. To try experimental ranking for documentation identifiers, pass `rerank=true` to `search_index` or `scan_index`. The CLI equivalent is `dq-sql search ModelInstructions --site pydantic --rerank --json`.

This option reorders documentation within the first 20 candidates using headings, URL anchors, nearby sections and links. It leaves code slots fixed. Keep the default for general questions. The experiment improved identifier lookups and lost one first-place answer on the Pydantic question set.

To experiment with prose questions, set `hierarchical=true` on either tool or use `dq-sql search 'how do I override dependencies' --site pydantic --hierarchical --json`. This option searches documentation only. It scores sections using their parent page and fills sparse results with neighboring sections. The reported total covers the bounded candidate pool. Search was faster on the independent questions, but one fewer answer appeared in the first five.

See the [search goal and release checklist](../benchmarks/search-goal.md) for measurements, cache behavior and reproduction steps.
