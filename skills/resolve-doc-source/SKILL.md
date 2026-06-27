---
name: resolve-doc-source
description: Use when adding a documentation source to the dq doc pipeline or asking the best way to ingest a library or site's docs — e.g. 'add docs for X', 'what's the right recipe for <docs-url>', 'resolve doc source'. Dispatches the doc-source-resolver agent to pick the optimal ingest strategy by measurement and returns a validated [[sets.ingest]] block.
allowed-tools:
- Task
- Read
- Edit
---

# Resolve Doc Source

## When to use
When the user wants to add docs for a library, package, docs website, or git
repo to the dq doc pipeline, or asks the best way to ingest a given source.

## Steps
1. Take the doc source the user named — a library/package name, a docs website
   URL, or a git repo URL. If none was given, ask for it.
2. Dispatch the `doc-source-resolver` agent via the Task tool with that source.
   The agent resolves candidate sources, decides by measurement (sample-ingests
   each candidate with `dq-ingest --audit-json`, picks lowest stub-ratio /
   highest coverage), and returns a validated `[[sets.ingest]]` TOML block with
   the measured numbers and rationale. Do not re-derive that logic here.
3. Present the agent's recommended `[[sets.ingest]]` block, the measured
   numbers, and the rationale to the user.
4. On the user's confirmation, add the block to `config/doc_sets.toml` — append
   to the matching set's `jsonl_files` and ingest list, or create a new
   `[[sets]]` — then tell them to run `make refresh` (or `dq-ingest refresh` +
   `dq-sql rebuild`) to ingest and index it.

## Output
The agent's recommended `[[sets.ingest]]` block with its measured numbers and
rationale, and — once the user confirms — that block appended to
`config/doc_sets.toml` with the `make refresh` follow-up.

## Boundary
This skill delegates probing and measurement to the doc-source-resolver agent
and only applies the result. It never probes sources or runs dq-ingest itself.
Never edit `config/doc_sets.toml` without the user's confirmation.
