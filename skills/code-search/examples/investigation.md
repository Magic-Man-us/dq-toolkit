# Investigation Examples

Concrete patterns for the investigation workflow in
[references/investigation.md](../references/investigation.md). Single-symbol lookups are in
[commands.md](commands.md).

## Index an un-indexed target

```bash
# a local repo not yet in the index
dq-sql index --repo /path/to/repo

# a remote repo: clone into scratch, then index
git clone https://github.com/owner/repo.git /tmp/repo && dq-sql index --repo /tmp/repo
```

## Review what changed recently

```bash
git -C /tmp/repo log --oneline -n 20
git -C /tmp/repo show <sha>                 # one commit in full
git -C /tmp/repo diff <base>..<head>        # a range
gh pr diff <n>                              # a pull request, no clone needed
```

## Check a changed signature for broken callers

```
mcp__plugin_dq-toolkit_dq__explore_symbol("parse_config", context=True)   # def + body + callers
mcp__plugin_dq-toolkit_dq__find_references("parse_config", context=True)      # each call-site source line
```

Read the new signature in the definition, then read each caller's source line from `find_references` and
flag any that still pass the old argument shape.

## Trace a data path hop by hop

```
mcp__plugin_dq-toolkit_dq__goto_definition("RequestContext")                   # where the type is defined
mcp__plugin_dq-toolkit_dq__find_references("RequestContext", context=True)    # who constructs / receives it
mcp__plugin_dq-toolkit_dq__grep_source("RequestContext", lang="rust")     # raw occurrences the index may miss
```

## Find risk in raw source

```
mcp__plugin_dq-toolkit_dq__grep_source("unwrap\\(\\)", lang="rust", site="dq-toolkit")
mcp__plugin_dq-toolkit_dq__ast_query("(call_expression function: (identifier) @f)", lang="rust")
```
