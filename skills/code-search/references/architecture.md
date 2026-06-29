# Architecture

Use this file when modifying dq-toolkit internals.

## Crates

| Crate | Role | Key files |
|-------|------|-----------|
| `dq-engine` | Shared types: `DocRecord`, `doc_sets` TOML parser, untrusted-recipe validation. | `src/models.rs`, `src/doc_sets.rs`, `src/validate.rs` |
| `dq-ingest` | Ingestion, parsers, JSONL repair. | `src/main.rs`, `src/commands/*`, `src/parsers/*` |
| `dq-scan` | tree-sitter extraction library (`index_repo` -> in-memory `Shard`) + `rawsearch` (grep/ast) + `dq-scan` clone-cache sync binary. | `src/lib.rs`, `src/extract*.rs`, `src/bin/dq-scan.rs` |
| `dq-sql` | SQLite index + `dq-sql` CLI. Backend engine the MCP server shells to. | `src/bin/dq-sql.rs`, `src/db.rs`, `src/query.rs` |
| `dq` (MCP) | dq-mcp stdio JSON-RPC server - the agent's query surface. Shells to `dq-sql` for all queries. | `crates/dq-mcp` |

## Data Flow

1. `dq-scan refresh` clones/pulls GitHub repos into `~/.cache/dq/repos`.
2. `dq-sql index [--root <dir>] [--repo <dir>]` walks the clone cache with tree-sitter, extracts symbols, and upserts them into `code.db` as `kind='code'` rows.
3. `dq-ingest` fetches and normalizes docs into `data/*.jsonl`. `dq-sql rebuild` loads those into `code.db` as `kind='doc'` rows.
4. The `dq` MCP server exposes the index through 12 typed tools - `search_index`, `get_record`, `fetch_doc_page`, `goto_definition`, `find_references`, `explore_symbol`, `get_records`, `grep_source`, `ast_query`, `list_repos`, `list_sources`, `inspect_schema`. Agents call these tools; the MCP shells to `dq-sql` internally.
5. `dq-sql` reads `code.db` directly (engine only - not the agent-facing surface).

The SessionStart hook runs `dq-sql index --repo <active>` to keep the current working tree indexed at its live state (not clone-cache HEAD).

## Parser Registry

Parser registry source: `crates/dq-ingest/src/parsers/mod.rs`.

Current parser order:

1. RST
2. HTML
3. AsciiDoc
4. man pages
5. Jupyter
6. XML
7. YAML
8. Protobuf
9. SQL
10. GraphQL
11. Org
12. Markdown fallback

Markdown is last and handles `.md`, `.mdx`, `.txt`, and unknown extensions.

## Adding A Parser

1. Add `crates/dq-ingest/src/parsers/<name>.rs`.
2. Implement the `Parser` trait.
3. Add `mod <name>;` in `parsers/mod.rs`.
4. Register it in `all_parsers()`.
5. Add tests for edge cases.

## Plugin Hooks

- [hooks/hooks.json](../../../hooks/hooks.json) wires three scripts to the `SessionStart` event.
- [scripts/code-index.sh](../../../scripts/code-index.sh) reports `code.db` status at SessionStart.
- [scripts/doc-catalog.sh](../../../scripts/doc-catalog.sh) lists installed doc sets from `dq-sql sources --kind doc` at SessionStart.
- [scripts/code-index-bg.sh](../../../scripts/code-index-bg.sh) runs `dq-sql index --repo <active>` in the background for the active GitHub repo.
