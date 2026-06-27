# Schemas

Use this file when the exact output or storage shape matters.

## Search Output

```json
{
  "results": [
    {
      "title": "Section heading",
      "url": "https://docs.example.com/page#anchor",
      "snippet": "Matched text with surrounding context",
      "source_site": "site_identifier",
      "origin": "docs",
      "anchor": "url-fragment",
      "category": "topic-area"
    }
  ]
}
```

## Info Output

```json
{
  "set_name": "pydantic",
  "display_name": "Pydantic Documentation",
  "record_count": 4761,
  "build_date": "2026-03-20",
  "data_hash": "385b6fd88c6d240c",
  "live_record_count": 4761
}
```

## Filters Output

```json
{
  "sites": [{"value": "pydantic", "count": 1689}],
  "categories": [{"value": "concepts", "site": "pydantic", "count": 271}],
  "origins": [{"value": "docs", "description": "User-facing docs", "count": 2285}]
}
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
  "source_site": "identifier"
}
```

`DocRecord` fields default when deserialized, but validation should treat empty title, text, site, URL, or anchor as repair issues.

## Config Shape

```toml
[[sets]]
name = "library-name"
display_name = "Library Display Name"
data_dir = "data"
jsonl_files = ["library.jsonl"]
category_prefix = "docs/"

[[sets.origin_rules]]
prefix = "docs/"
value = "docs"
description = "User-facing documentation"
```

Filter behavior:

- `category_prefix = "docs/"` means `page = "docs/concepts/models"` yields category `concepts`.
- `origin_rules` are ordered; first matching prefix wins.
- Empty origin prefix is a catch-all fallback.
