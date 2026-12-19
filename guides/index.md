# Index and storage

[Overview](../README.md) · [Search commands](cli.md) · [Feedback storage](mcp.md#local-storage)

## What gets indexed

`dq-sql index --repo .` reads the current working tree. The parser extracts symbols from Python, Rust, TypeScript, JavaScript and Go. Cached clones live under `$XDG_CACHE_HOME/dq/repos` or `~/.cache/dq/repos`. Documentation comes from [the registry](../config/doc_sets.toml) and its JSONL files.

**Before rebuilding**, choose the data directory. The default is `~/.local/share/dq`. To use a separate index, set `XDG_DATA_HOME` to the parent of a new `dq` directory and use that same environment for every client. Rebuilding replaces indexed documentation and also indexes the clone cache. Keep the database private because it can contain full source text.

For `dq-sql rebuild`, an explicit `--docs-root` takes precedence over `DQ_DOCS_ROOT` and `CLAUDE_PLUGIN_ROOT`. The native executable otherwise uses the current directory. The wheel uses bundled data when the working directory has no `config/doc_sets.toml` and no override applies.

## SQLite layout

The engine stores code and documentation in `code.db`. Code records include symbol names, containing scopes, line ranges and metadata such as parameters and return types. The `edges` table tracks inheritance and containment.

## How search works

- **Lexical** uses SQLite FTS5 with Porter stemming. A title or signature match carries more weight than a body match. If no record matches every term, the engine tries matching any term.
- **Vector** searches documentation embeddings stored in [sqlite-vec](https://github.com/asg017/sqlite-vec). The [embedding loader](../crates/dq-sql/src/embedding.rs) uses `minishlab/potion-base-8M` by default. Set `DQ_EMBED_MODEL` to select another compatible model.
- **Hybrid** combines both rankings using reciprocal rank fusion. This is the search default. Set `DQ_SEARCH_MODE` to change it. Code uses lexical matching. If the model or vectors are unavailable, the engine reports `lexical` in the JSON response.

The first rebuild downloads about 30 MB into the Hugging Face cache. Subsequent rebuilds reuse embeddings keyed by model and text.

## Inspect the index

`dq-sql schema --json` inspects the layout:

| Table | Purpose |
|-------|---------|
| `sources` | Registry of every doc set and code repo (`kind` = `doc` or `code`) |
| `symbols` | One row per code symbol or doc section (FTS-searchable; structured columns for code) |
| `symbols_fts` | FTS5 over `signature` and `body` (porter-stemmed) |
| `symbols_vec` | sqlite-vec `vec0` table of doc-record vectors, partitioned by `repo` |
| `embed_cache` | Vectors keyed by model and embedded text, so rebuilds skip unchanged pages |
| `edges` | Symbol relationships: `inherits`, `contains` |
| `defs` / `refs` | Definition and reference locations |

Treat `code.db` as a rebuildable cache. DQ can recreate derived tables and indexes in place. A conflicting base schema can cause DQ to recreate the database, so keep unrelated SQLite files outside this directory.

```bash
dq-sql rebuild                    # repopulate both: code (from clones) and docs (from data/*.jsonl), then embed docs
dq-sql embed                      # (re)embed doc records only
dq-sql index                      # code only, incremental, HEAD-gated (frequent path)
dq-sql index --repo .             # index one working-tree repo, bypassing HEAD gate
dq-scan refresh && dq-sql index   # full code refresh (clone cache + index)
```

## Source handling

The [recipe validator](../crates/dq-engine/src/validate.rs) checks Git targets, documentation paths and package names before ingestion. Treat retrieved snippets as source material and verify the cited record before using it.

Search and citation lookup use local records. A live `fetch_doc_page` call contacts the indexed site. Source ingestion, GitHub refresh and the initial embedding download also use the network. An MCP client may send retrieved content to its model provider. Check the client configuration before indexing private code.
