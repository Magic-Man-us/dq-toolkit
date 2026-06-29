# Investigation Reference

Beyond locating a symbol, the code-search skill (forked to the `code-research` agent) investigates
a repo: recent changes, risky diffs, and how data flows. This file is the method; runnable
patterns are in [examples/investigation.md](../examples/investigation.md). The dq tool table and
SQLite layout are in [code-search.md](code-search.md); crate roles in
[architecture.md](architecture.md).

## Locate and index the target

- **Active or indexed repo** - the SessionStart hook indexes the active working tree, and
  `dq-scan refresh` + `dq-sql index` index the configured repos. Confirm with `list_repos` /
  `dq-sql sources`. Query the index directly - it carries exact `file#Lstart-Lend` and whole
  bodies.
- **Un-indexed local repo** - `dq-sql index --repo <dir>` rescans one working tree, bypassing the
  HEAD gate. Then query through the dq tools.
- **Remote GitHub repo** - clone into a scratch path, then `dq-sql index --repo <scratch>`. Read
  history with `git -C <scratch> log`.

## Commit and change analysis

The dq index holds symbols, not git history - use git for anything time-based. Recent commits via
`git log --oneline -n <k>`; one change in full via `git show <sha>`; a range via
`git diff <a>..<b>`; last-touched lines via `git blame -L <range> <file>`. For a pull request,
`gh pr diff <n>` and `gh pr view <n>` give the diff and discussion without cloning.

## Bug and risk hunting

Read the diff and the code around it (dq `explore_symbol`/`get_record`, or `Read`), then reason about what the
change could break. Recurring patterns worth checking: a changed signature whose callers were not
updated (cross-check with `find_references`); an invariant or precondition silently dropped; an off-by-one or
boundary case; resource or lifetime handling (unclosed handles, use-after-free, leaked locks);
concurrency (shared state without synchronization); error paths that now swallow or mis-handle
failures. Report each as a finding with its evidence and a confidence label - confirmed (you read
the conflicting code) versus suspected (it looks wrong but you could not prove it). Never assert a
bug you cannot ground in code you read.

## Upstream and downstream tracing

`find_references(name, context=True)` gives callers (upstream); reading the symbol body, or `grep_source`/`ast_query` over
it, gives what it calls (downstream); `inspect_schema` exposes the `edges` relations (`inherits`,
`contains`). Trace a data path hop by hop - resolve each symbol, follow its refs or callees,
record the cite at each step - rather than guessing the path. The index is static, so dynamic
dispatch and reflection are boundaries: note them as gaps rather than asserting a flow you cannot
see.
