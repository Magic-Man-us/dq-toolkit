# Index and storage

[Overview](../README.md) · [Search commands](cli.md) · [Feedback storage](mcp.md#local-storage) · [Managed deployments](managed.md)

## What gets indexed

`dq-sql index --repo .` reads the current working tree. The parser extracts symbols from Python, Rust, TypeScript, JavaScript and Go. Cached clones live under `$XDG_CACHE_HOME/dq/repos` or `~/.cache/dq/repos`. Documentation comes from [the registry](../config/doc_sets.toml) and its JSONL files.

**Before rebuilding**, choose the data directory. The default is `~/.local/share/dq`. To use a separate index, set `XDG_DATA_HOME` to the parent of a new `dq` directory and use that same environment for every client. A full rebuild refreshes documentation and also indexes the clone cache. Keep the database private because it can contain full source text.

For `dq-sql rebuild`, an explicit `--docs-root` takes precedence over `DQ_DOCS_ROOT` and `CLAUDE_PLUGIN_ROOT`. The native executable otherwise uses the current directory. The wheel uses bundled data when the working directory has no `config/doc_sets.toml` and no override applies.

## SQLite layout

The engine stores code and documentation in `code.db`. Code records include symbol names, containing scopes, line ranges and metadata such as parameters and return types. The `edges` table tracks inheritance and containment.

## How search works

- **Lexical** uses SQLite FTS5 with Porter stemming. A title or signature match carries more weight than a body match. If no record matches every term, the engine tries matching any term.
- **Vector** searches documentation embeddings stored in [sqlite-vec](https://github.com/asg017/sqlite-vec). The [embedding loader](../crates/dq-store/src/embedding.rs) uses `minishlab/potion-base-8M` by default. Set `DQ_EMBED_MODEL` to select another compatible model.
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

Back up `code.db` together with the journal directory if a worker manages any sources. DQ can recreate derived tables and indexes in place. A conflicting base schema stops the operation and leaves the database intact.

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

## Protecting the index during updates

Use `dq-sql rebuild --docs-only` to reload the manifest without scanning the clone cache. The plugin uses this path on startup. In builds from this checkout, standalone refresh checks each collection against its JSONL files. Unchanged collections keep their row IDs, search entries and vectors. A missing or unreadable required file rolls back the documentation update. A set marked `optional_until_ingested = true` can be absent on first install. This covers the Pydantic blog, which arrives through refresh.

The first refresh compares matching legacy local collections with their indexed rows and records the canonical documentation root and input digests in `sources.content_sha`. Use a stable `--docs-root`. A later removal from that manifest prunes only collections with its ownership stamp. Legacy collections omitted on the first pass, other roots, replicas, and sources with management metadata or an existing `sync/<name>/journal.db` stay in place.

Use the [configured worker](managed.md#optional-journal-worker) for journaled collections. Standalone rebuild cannot reconstruct checkpoints from JSONL. Older binaries, including the published 0.2.0rc4 preview, replace all documentation during standalone rebuilds. Keep them away from a managed index.

A cache scan prunes only missing committed clones under the scanned root. A missing cache directory leaves the index alone. Give each working tree and doc set a distinct name. Indexing a different source under an existing name returns an error.

If SQLite is busy, let the writer finish and retry. DQ can repair derived indexes, views, triggers and vector tables in place. It leaves an incompatible base schema or foreign database untouched. Before rebuilding from scratch, stop all DQ processes and preserve the database and its SQLite sidecars together.

Run `dq-sql embed` after upgrading an older index or changing the embedding model. DQ fingerprints the weights, tokenizer and effective settings. Search falls back to lexical retrieval until the active vectors match the model. Plain vector searches compute exact totals across distinct filtered documents, including pages beyond 4,096 rows. This requires ranking the full filtered set. Default hybrid search uses a bounded candidate pool and reports an estimated total.

`dq-sql export --out index.jsonl` writes a version 2 dump with both source kinds, symbol metadata, graph edges, definitions and references. Import into a fresh data directory with `dq-sql import index.jsonl`, then run `dq-sql embed` to generate vectors. Import also accepts older dumps and reconstructs document registrations from their symbols. Import rejects writes to an existing documentation set, snapshot or code source carrying management metadata. A conflict rolls back the entire import. Feedback and cached vectors are separate from the dump.
