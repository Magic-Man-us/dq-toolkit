# Schemas

Use this file when the exact output or storage shape matters.

## Search Output

Every `search` hit is the same uniform record, for both code and docs. The envelope carries
`total` (the full match count, before `limit`/`offset`) and a `note` (non-null when a queried
source is stale).

```json
{
  "results": [
    {
      "repo": "pydantic",
      "path": "docs/concepts/models",
      "lang": "md",
      "signature": "Section heading",
      "url": "https://docs.example.com/page#anchor",
      "snippet": "Match-centered excerpt (~2000 chars)",
      "truncated": true,
      "retrieve": "get(\"https://docs.example.com/page#anchor\")"
    }
  ],
  "total": 128,
  "note": null
}
```

When a hit is `truncated`, call `get(url)` (or pass `full=true` to `search`) for the complete
`body`; with `full=true` each hydrated hit gains a `body` field.

## Sources / manifest output

`sources` and `manifest` return one row per indexed doc set or code repo:

```json
{ "results": [{ "repo": "pydantic", "symbols": 4761 }], "note": null }
```

`schema` returns each table/view with its columns (the `symbols` table has 17, abbreviated here): `{ "results": [{ "type": "table", "name": "symbols", "columns": ["id", "repo", "path", "lang", "signature", "body"] }] }`.

## JSONL Record

```json
{
  "title": "Section heading",
  "anchor": "url-fragment",
  "heading_level": 2,
  "md_text": "Searchable body text",
  "url": "https://full-canonical-url#anchor",
  "page": "docs/page-name",
  "source_site": "identifier",
  "category": "docs"
}
```

`category` is present on every record — a string (derived from the set's `category_prefix`/`origin_rules`) or `null` when unset. `DocRecord` fields default when deserialized, but validation should treat empty title, text, site, URL, or anchor as repair issues.

## Config Shape

```toml
[[sets]]
name = "library-name"
display_name = "Library Display Name"
description = "One-line summary shown in the catalog"
tags = ["python"]
data_dir = "data"
jsonl_files = ["library.jsonl"]
category_prefix = "docs/"

[[sets.origin_rules]]
prefix = "docs/"
value = "docs"
description = "User-facing documentation"

# One ingest recipe per output JSONL — how the set is (re)populated by refresh.
[[sets.ingest]]
kind = "git"                                    # git | url | pkg | local
location = "https://github.com/owner/library.git"
docs_path = "docs"
output = "library.jsonl"
site = "library-name"
base_url = "https://library.example.com"
```

Filter behavior:

- `category_prefix = "docs/"` means `page = "docs/concepts/models"` yields category `concepts`.
- `origin_rules` are ordered; first matching prefix wins.
- Empty origin prefix is a catch-all fallback.
