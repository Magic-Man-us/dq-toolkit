# Recipe Reference

The shape of a doc set in [config/doc_sets.toml](../../../config/doc_sets.toml) and the four
ingest kinds. Concrete blocks are in [examples/recipes.md](../examples/recipes.md).

## The three blocks of a set

A `[[sets]]` entry groups one or more output JSONL files under a searchable name. Its fields:
`name` (the `--site`/filter id), `display_name`, `description`, `tags`, `data_dir` (always
`data`), `jsonl_files` (the outputs this set owns), and `category_prefix` (the path prefix that
becomes a record's category - e.g. `docs/` turns `page = "docs/concepts/models"` into category
`concepts`).

Each `[[sets.origin_rules]]` maps a `prefix` to a `value` (with a `description`); rules are
ordered and the first matching prefix wins, with an empty prefix as the catch-all fallback. They
classify a record's origin (e.g. user docs vs source docstrings).

Each `[[sets.ingest]]` is one recipe - one per output JSONL - describing how `dq-ingest refresh`
re-populates that file. A set with three `jsonl_files` has three `[[sets.ingest]]` blocks.

## Ingest kinds

The `kind` field selects the source, and each kind reads a different subset of the recipe fields:

- **`url`** - fetch an llms.txt / doc-index URL and ingest every page it links. Reads `location`
  (the index URL), `base_url`, `exclude`. Best when a project publishes a complete llms.txt.
- **`git`** - clone a repo and ingest a docs subdirectory. Reads `location` (repo URL),
  `docs_path` (default `docs`), `branch` (default the repo default), `base_url`, `url_style`,
  `exclude`, `glob`. Best when the docs live as markdown/rst in the repo.
- **`pkg`** - install a package and extract its docstrings / API docs. Reads `location` (the
  package name), `lang` (`python` | `rust` | `node`), `base_url`. Best when the API reference is
  in docstrings, not prose pages.
- **`local`** - ingest a local directory of supported files. Reads `location` (a path),
  `glob`, `exclude`, `base_url`.

Every recipe also carries `output` (the JSONL filename, written under `data_dir`) and `site`
(the `source_site` id stamped on each record).

## url_style (git kind): how a file path becomes a link

`url_style` controls how a repo file path is turned into the record's canonical `url` on top of
`base_url`:

- `path` (default) - the file path as-is.
- `clean` - drop a trailing `/index` (Docusaurus-style routes).
- `mdbook` - mdBook's `src/` layout to its rendered paths.
- `github_blob` - link back to the file on GitHub.
- `docsrs` - docs.rs-style paths for Rust crates.

## base_url is load-bearing

`base_url` is the prefix every generated link is built on. For the **`url`** kind it must match
the host the llms.txt's own links use - if the index lists `https://x.dev/page` links, a
`base_url` on a different host makes every record resolve to the same collapsed URL and the set
becomes unusable. Verify the link host in the index before setting it - check `collisions` in the
audit (see [resolution.md](resolution.md)); a nonzero count is the signature of a wrong base_url.
