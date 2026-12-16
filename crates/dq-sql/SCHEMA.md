# dq-sql `code.db` schema

SQLite database at `~/.local/share/dq/code.db` (override with `XDG_DATA_HOME`). It is a **derived cache**: code rows are rebuilt from the clone cache `~/.cache/dq/repos` (via `dq-sql index`), doc rows from `data/*.jsonl` + [config/doc_sets.toml](../../config/doc_sets.toml) (via `dq-sql rebuild`). It self-heals to this schema automatically: a drift confined to derived objects (the FTS table, indexes, views, triggers, e.g. a tokenizer change) recreates just those and rebuilds `symbols_fts` from the existing `symbols` table in place, with no data loss; only a base-table change (or a foreign DB) wipes and rebuilds (then run `dq-sql index` / `dq-sql rebuild` to repopulate).

Both code and documentation live in one `symbols` table, discriminated by the `kind` column (`'code'` | `'doc'`).

## Tables

- **sources**(`name` PK, `kind` `'doc'`|`'code'`, `origin_type`, `location`, `root`, `revision`, `content_sha`, `record_count`, `indexed_at` unix-secs, `meta` JSON): the registry: one row per indexed repo or doc set.
- **symbols**(`id` PK, `repo`, `path`, `lang`, `signature`, `body`, `anchor`, `heading_level`, `url`, `kind` `'code'`|`'doc'`, `category`, `origin`, `symbol_kind`, `container`, `line`, `end_line`, `meta` JSON): one row per code symbol or doc section. `signature` is the symbol/title, `body` is the searchable text; `symbol_kind`/`container`/`line`/`end_line`/`meta` carry code-symbol structure.
- **symbols_fts**: FTS5 index over `signature`+`body` (external-content mirror of `symbols`, kept in sync by triggers). Query with `MATCH`, rank with `bm25(symbols_fts)`.
- **symbols_vec**: sqlite-vec `vec0` table of doc-record vectors (`rowid` = `symbols.id`, `repo` partition key, `embedding float[256]`, cosine). Kept consistent by delete/update triggers on `symbols`; filled by `dq-sql embed` / `rebuild`. Needs the sqlite-vec extension, which `dq-sql` registers on every connection: a stock `sqlite3` shell can read the other tables but cannot query it, nor delete or update doc rows in `symbols` (the triggers reference it).
- **embed_cache**(`key` PK, `vec` BLOB): vectors keyed by model id plus embedded text, so a rebuild that renumbers doc rows re-embeds nothing unchanged.
- **defs**(`name`, `repo`, `path`, `lang`, `line`, `end_line`, `kind`): definitions.
- **refs**(`name`, `repo`, `path`, `line`, `col`): all name occurrences (unfiltered).
- **edges**(`repo`, `src` symbol id, `dst_name`, `dst_id` nullable, `kind` `'inherits'`|`'implements'`|`'imports'`|`'contains'`): the symbol relationship graph.

`lang` values: `rust`, `python`, `typescript`, `javascript`, `go`, or the lowercased file extension, or `other`.

## Views (for humans)

- **repos**: code sources only: `sources WHERE kind='code'`, exposed as `repo`, `root`, `git_remote`, `head_sha`, `symbol_count`, `indexed_at`.
- **v_symbols**: `symbols` with a readable column order.
- **v_defs**: `defs`.
- **v_def_refs**: each def joined to every reference site by name (`def_path`/`def_line` ↔ `ref_path`/`ref_line`).
- **v_repos**: `repos` with `indexed_at` rendered as a datetime.

## Example queries

```bash
DB=~/.local/share/dq/code.db
sqlite3 "$DB" "SELECT path, signature FROM v_symbols WHERE lang='rust' LIMIT 10;"
sqlite3 "$DB" "SELECT name, record_count FROM sources WHERE kind='doc' ORDER BY record_count DESC;"
sqlite3 "$DB" "SELECT * FROM v_def_refs WHERE name='index_shard';"
sqlite3 "$DB" "SELECT repo, symbol_count, indexed_at FROM v_repos ORDER BY symbol_count DESC;"
sqlite3 "$DB" "SELECT s.repo, s.path, snippet(symbols_fts,1,'[',']','…',12) FROM symbols_fts JOIN symbols s ON s.id=symbols_fts.rowid WHERE symbols_fts MATCH 'bm25' ORDER BY bm25(symbols_fts) LIMIT 5;"
```

## CLI parity

`dq-sql search|get|fetch|def|refs|grep|ast|manifest|sources|schema` answer the same questions (add `--json` for machine output; default is an aligned table). `fetch` live-fetches a doc page, but only a url already indexed as a doc record. `dq-sql export [--out f]` / `dq-sql import f` round-trip the DB through type-tagged JSONL.
