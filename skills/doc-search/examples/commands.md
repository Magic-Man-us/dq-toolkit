# Query Examples

Use these when a concrete tool-call pattern is needed.

## Doc Search

```
mcp__plugin_dq-toolkit_dq__search("field_validator mode before", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("Iterator collect Result Vec", site="rust", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("plugin skills SKILL.md frontmatter", site="claude-code", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__sources(kind="doc")
```

## Semantic / Hybrid (concept queries)

```
mcp__plugin_dq-toolkit_dq__search("stop the model before it runs a shell command", site="claude-code", mode="hybrid", limit=5)
mcp__plugin_dq-toolkit_dq__search("pause and get human approval mid-run", site="strands", mode="hybrid", limit=5)
```

`mode="hybrid"` (and `"vector"`) are doc-only and embed the query — use them when the intent
won't match a literal keyword; stay on the default `lexical` for an exact identifier/config/error.

## Scoped By Set

```
mcp__plugin_dq-toolkit_dq__search("BaseModel", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("model_validate", site="pydantic", kind="doc", limit=5)
mcp__plugin_dq-toolkit_dq__search("validators", site="pydantic", kind="doc", limit=5)
```

## Fetch Full Body

```
mcp__plugin_dq-toolkit_dq__get("<url from a truncated search hit>")
```
