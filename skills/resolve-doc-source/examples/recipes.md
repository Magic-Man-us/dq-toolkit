# Recipe Examples

Concrete `[[sets.ingest]]` blocks for each kind. Field meanings are in
[references/recipes.md](../references/recipes.md). These go in
[config/doc_sets.toml](../../../config/doc_sets.toml) under their `[[sets]]` entry.

## url (llms.txt index)

```toml
[[sets.ingest]]
kind = "url"
location = "https://docs.pydantic.dev/latest/llms.txt"
output = "pydantic.jsonl"
site = "pydantic"
base_url = "https://docs.pydantic.dev/latest"
```

## git (clone a docs subdir)

```toml
[[sets.ingest]]
kind = "git"
location = "https://github.com/pydantic/pydantic-settings.git"
output = "pydantic_settings.jsonl"
docs_path = "docs"
exclude = ["theme"]
site = "pydantic_settings"
base_url = "https://docs.pydantic.dev/latest"
```

## git with a non-default url_style (mdBook)

```toml
[[sets.ingest]]
kind = "git"
location = "https://github.com/owner/book.git"
docs_path = "src"
url_style = "mdbook"
output = "book.jsonl"
site = "book"
base_url = "https://owner.github.io/book"
```

## pkg (docstrings / API)

```toml
[[sets.ingest]]
kind = "pkg"
location = "httpx"
lang = "python"
output = "httpx.jsonl"
site = "httpx"
base_url = "https://www.python-httpx.org"
```

## local (a directory of files)

```toml
[[sets.ingest]]
kind = "local"
location = "./vendor/some-docs"
glob = "*.md"
output = "some_docs.jsonl"
site = "some-docs"
base_url = "https://example.com/docs"
```
