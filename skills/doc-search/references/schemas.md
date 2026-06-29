# Schemas

Use this file when the exact output or storage shape matters. The concrete shapes live in
[examples/schemas.md](../examples/schemas.md); this file describes their fields.

## Search Output

Every `search_index` hit is the same uniform record, for both code and docs: `repo`, `path`, `lang`,
`signature` (the section heading), `url`, `snippet` (a match-centered ~2000-char excerpt),
`truncated`, and `retrieve`. The envelope carries `total` (the full match count, before
`limit`/`offset`) and a `note` (non-null when a queried source is stale). When a hit is
`truncated`, call `get_record(url)` (or pass `full=true` to `search_index`) for the complete `body`; with
`full=true` each hydrated hit gains a `body` field. `get_record(url)` returns the stored body;
`fetch_doc_page(url)` returns the same record's live page re-fetched and cleaned to text (for an
indexed doc url whose stored body is stale or truncated). See
[examples/schemas.md#search-output](../examples/schemas.md#search-output).

## Sources / Manifest Output

`list_sources` and `list_repos` return one row per indexed doc set or code repo, each with `repo` and
`symbols` (the record count), under the usual `results`/`note` envelope. `inspect_schema` returns each
table/view with its `type`, `name`, and `columns` (the `symbols` table has 17 columns). See
[examples/schemas.md#sources--manifest-output](../examples/schemas.md#sources--manifest-output).

## JSONL Record

A stored record carries `title`, `anchor`, `heading_level`, `md_text` (the searchable body),
`url`, `page`, `source_site`, and `category`. `category` is present on every record - a string
(derived from the set's `category_prefix`/`origin_rules`) or `null` when unset. `DocRecord`
fields default when deserialized, but validation should treat empty title, text, site, URL, or
anchor as repair issues. See [examples/schemas.md#jsonl-record](../examples/schemas.md#jsonl-record).

## Config Shape

A `[[sets]]` entry declares `name`, `display_name`, `description`, `tags`, `data_dir`,
`jsonl_files`, and `category_prefix`; each `[[sets.origin_rules]]` carries `prefix`, `value`,
and `description`; each `[[sets.ingest]]` recipe (one per output JSONL) carries `kind`
(`git` | `url` | `pkg` | `local`), `location`, `docs_path`, `output`, `site`, and `base_url`.
The full shape is in [examples/schemas.md#config-shape](../examples/schemas.md#config-shape).

Filter behavior:

- `category_prefix = "docs/"` means `page = "docs/concepts/models"` yields category `concepts`.
- `origin_rules` are ordered; first matching prefix wins.
- Empty origin prefix is a catch-all fallback.
