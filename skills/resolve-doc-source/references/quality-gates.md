# Quality Gates Reference

The checks a JSONL set passes before it is loaded into `code.db`. Runnable sequences are in
[examples/commands.md](../examples/commands.md).

## normalize

`dq-ingest normalize <files>` cleans a JSONL in place (`-i`/`--in-place`) or to a new file
(`-o`): it fills missing anchors, trims whitespace, and deduplicates records. Run it first - it
removes the easy defects so `validate` and `quality` report only the real ones.

## validate

`dq-ingest validate <files>` checks each record for the required fields and prints one line per
issue: `empty title`, `empty md_text`, `empty source_site`, `empty url`, or `missing anchor`. A
clean validate is the floor for loading a set. Note that `dq-sql rebuild` does not field-check -
it only counts records and errors on malformed JSON - so validation must happen here, before the
rebuild.

## quality

`dq-ingest quality <files>` scores each record 0-100 and finds junk data (navigation chrome,
boilerplate, stubs). `--threshold <n>` sets the minimum acceptable score and `--fix` repairs or
drops records below it. A set dominated by low scores usually means the wrong source or parse was
chosen - go back to [resolution.md](resolution.md) and re-measure rather than forcing a fix.

## refresh

`dq-ingest refresh` re-ingests doc sets whose upstreams changed. `--source <name>` scopes it to
one set, `--force` ignores the change-detection and cadence, `--print-changed` lists each updated
output, and `--docs-root <path>` sets the repo root (default `$DQ_DOCS_ROOT` or cwd). After a
refresh, `dq-sql rebuild` reloads the JSONL into the store.

## The full apply sequence

After resolution picks a winner: write the `[[sets.ingest]]` block, `dq-ingest refresh --source
<name>` to populate the JSONL, `dq-ingest normalize -i` then `validate` then `quality
--threshold 50 --fix` to gate it, then `dq-sql rebuild` to load it and `make deploy` to ship the
updated store. The runnable form is in [examples/commands.md#gate-the-winner-then-load-and-ship](../examples/commands.md#gate-the-winner-then-load-and-ship).
