# Resolution Reference

How to choose the source and parse for a doc source. The decision is made by measurement, not by
which marker file or llms.txt happens to exist. Concrete command sequences are in
[examples/commands.md](../examples/commands.md).

## Core insight

The source + parse choice decides ingest quality more than anything downstream. A repo's
`docs/api/*.md` may be build-time stubs (a few hundred chars, a single directive) while the
project's rendered llms.txt carries the full API - so for that project git is the wrong source
even though it exists. The reverse is also common. Measure before committing.

## Finding candidates

`dq-ingest resolve` detects the *current workspace's* dependencies; it does not resolve an
arbitrary source name. For an arbitrary library, site, or repo, discover candidates by direct
lookup:

- **Registries** - PyPI `pypi.org/pypi/<name>/json` (`info.project_urls`, `info.home_page`),
  npm `registry.npmjs.org/<name>` (`repository.url`), crates `crates.io/api/v1/crates/<name>`
  (`crate.repository`).
- **From a docs URL** - fetch the page and look for a GitHub "edit this page" / footer link;
  probe `<docs-host>/llms.txt` and `/llms-full.txt` for a published index.
- **Framework markers** (probe the raw repo for these) - they are a *prior* only, suggesting
  `url_style`/`docs_path` and which candidate to try first, never the decision:
  `book.toml` (mdBook -> `url_style=mdbook`, `docs_path=src`), `mkdocs.yml` (MkDocs),
  `<docs_path>/conf.py` (Sphinx/RST), `docusaurus.config.js` (-> `url_style=clean`).

## Decide by sample-ingest + audit

For each viable candidate, run a small sample ingest with the global `--audit-json` flag and read
the numbers. Append `--audit-json` to any ingest to print the coverage audit as JSON. The fields:

- **coverage** - percent of discovered pages that produced a usable record. Higher is better.
- **bodyless** / stub-ratio - records with empty or near-empty bodies. These are build-time stubs
  or failed parses. Lower is better; this is the strongest signal.
- **oversized** - records past the size cap (a parse that failed to split). Lower is better.
- **collisions** - distinct pages that resolved to the same URL (usually a wrong `base_url`).
  Must be near zero.
- **fetch-failures** - URLs that did not fetch (url kind).

Choose the candidate with the **lowest stub-ratio and highest coverage**. Two lessons to apply
every time: an llms.txt existing does not mean use it (most sites publish one; git is often
better), and a found git repo does not mean use it (its docs may be build-time stubs). Measure,
then choose.

## Applying and refreshing

Once a candidate wins, write its `[[sets.ingest]]` block into
[config/doc_sets.toml](../../../config/doc_sets.toml) (see [recipes.md](recipes.md) for the
shape), then populate and index: `dq-ingest refresh --source <name>` re-ingests just that set,
and `dq-sql rebuild` loads the JSONL into `code.db`. Run the quality gates first - see
[quality-gates.md](quality-gates.md).
