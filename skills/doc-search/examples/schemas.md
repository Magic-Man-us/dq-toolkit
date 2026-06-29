# Schema Shapes

Concrete output and storage shapes referenced by [references/schemas.md](../references/schemas.md).

## Search Output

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
      "retrieve": "get_record(\"https://docs.example.com/page#anchor\")"
    }
  ],
  "total": 128,
  "note": null
}
```

## Sources / Manifest Output

```json
{ "results": [{ "repo": "pydantic", "symbols": 4761 }], "note": null }
```

## Schema Output

```json
{ "results": [{ "type": "table", "name": "symbols", "columns": ["id", "repo", "path", "lang", "signature", "body"] }] }
```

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

# One ingest recipe per output JSONL - how the set is (re)populated by refresh.
[[sets.ingest]]
kind = "git"                                    # git | url | pkg | local
location = "https://github.com/owner/library.git"
docs_path = "docs"
output = "library.jsonl"
site = "library-name"
base_url = "https://library.example.com"
```
