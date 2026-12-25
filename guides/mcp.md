# MCP server

[Overview](../README.md) · [CLI](cli.md) · [Claude Code plugin](plugin.md)

Install the standalone commands and build the index with the [quickstart](../README.md#quickstart). The plugin registers its own server. For other clients, configure a stdio server named `dq`. A client that reads `mcpServers` can use this configuration.

```json
{
  "mcpServers": {
    "dq": {
      "command": "dq-mcp",
      "args": []
    }
  }
}
```

If your desktop client cannot find `dq-mcp`, use the absolute path from `command -v dq-mcp`. Set the same `XDG_DATA_HOME` for the client and the shell that built the index. Keep the server running across requests to reuse the SQLite reader and embedding model.

## Verify the connection

DQ uses the official Rust MCP SDK (`rmcp`). For stdio clients using protocol version `2025-06-18`, send `initialize` with `protocolVersion`, `capabilities` and `clientInfo`. Wait for the server reply, check the negotiated version and send `notifications/initialized` before listing or calling tools. Each request needs its own ID. Notifications have no ID.

From the repository root, run `python3 scripts/mcp_stdio.py "$(command -v dq-mcp)" tools/list '{}'` to check discovery in a fresh session.

Call `list_sources` with `{"kind":"doc"}`. Look for `pydantic`, then call `search_index` with `{"query":"model_validate","site":"pydantic","limit":3}`. Check the returned `mode` and open a result with `get_record` using its `url`.

| Goal | Tools |
|---|---|
| Inspect the index | `list_sources`, `list_repos`, `inspect_schema` |
| Search one question or a batch | `search_index`, `scan_index` |
| Look up Pydantic documentation or scan several questions | `search_pydantic`, `scan_pydantic` |
| Read indexed content by URL | `get_record`, `get_records` |
| Get a live copy of an indexed documentation page | `fetch_doc_page` |
| Navigate code | `goto_definition`, `find_references`, `explore_symbol` |
| Match text or syntax | `grep_source`, `ast_query` |
| Retrieve selected records and citations | `resolve_records`, `get_citations` |
| Save and recall task feedback | `annotate_records`, `recall_records` |

## Read structured results

All 14 tools in the [reader profile](managed.md) advertise a JSON Schema in `tools/list` under `outputSchema`. The same tools advertise schemas in standalone mode. Use the schema from the running server. For example, standalone `get_record` returns record IDs and revisions while the reader returns the indexed content without those handles.

For a successful call, validate `result.structuredContent` against the tool’s schema. The first text block contains the same JSON for existing clients. Check `isError` first. Failures carry a text message and omit `structuredContent`. The five standalone-only tools keep their existing text responses.

## Find several answers and cite the evidence

Use `scan_index` to get the top match for each question. Its `checks` follow input order. Each `hit` is a zero-based index into the shared `results` array. A `miss` means no match. For `omitted`, narrow the batch or increase `max_bytes`. Previews are optional.

| MCP tool | Example arguments |
|---|---|
| `scan_index` | `{"queries":["model_validate","field_validator"],"kind":"doc","max_bytes":4096}` |
| `resolve_records` | `{"ids":["<id>"],"max_chars":1500}` |
| `get_citations` | `{"ids":["<id>"],"format":"markdown"}` |
| `annotate_records` | `{"task":"validation","records":[{"id":"<id>","revision":"<revision>","alias":"field-check","tags":["pydantic"],"usefulness":4,"outcome":"supporting"}]}` |
| `recall_records` | `{"task":"validation","tag":"pydantic"}` |

Copy `id` and `revision` from the result. Resolve only the evidence you need. Check that the revision still matches before citing it. Missing or ambiguous records require a new search. Citations describe the indexed version. Use `format="json"` for structured locations without Markdown.

Scans accept 1–16 queries and a 1,024–16,384 byte JSON budget. The default is 4,096 bytes. Lexical search is the default for scans. Hybrid and vector scans use a local or cached model and report the actual mode if they fall back to lexical. Resolution returns up to 4,000 characters per record by default. Citation, resolution and annotation batches accept up to 16 records.

**Feedback is optional.** After checking a result, rate it from 1 to 5 and choose `verified`, `supporting`, `unhelpful` or `obsolete`. Reserve `verified` for evidence you tested. Task names, aliases and up to eight tags use lowercase letters, digits, underscores and hyphens, starting with a letter or digit, up to 64 characters. An alias is unique per task and author. Resubmitting a record replaces that author's rating and labels for the task.

Supply the same `task` to `search_index` or `scan_index` for a small ranking adjustment within the first ten candidates. Omit it for baseline ranking. Old revisions lose their influence. Recall by task, tag or alias and check for `changed` before reusing evidence.

For a single search, `full=true` returns the bodies of truncated matches in one engine call. The CLI equivalent is `dq-sql search model_validate --json --full --max-chars 4000`. If the combined response exceeds the MCP engine limit of 8,000,000 bytes, reduce `limit` or `max_chars`.

The CLI accepts the same JSON on stdin with hyphenated command names. For a human rating use `dq-sql annotate-records --human`. This label records authorship without verifying identity.

```bash
printf '%s\n' '{"queries":["model_validate","field_validator"]}' | dq-sql scan-index
dq-sql search model_validate --task validation --json
printf '%s\n' '{"alias":"field-check"}' | dq-sql recall-records
```

## Local storage

JSON search, get and scan save locators in `$XDG_DATA_HOME/dq/feedback.db` (default `~/.local/share/dq/feedback.db`). It can contain private paths, URLs and labels. Keep it out of shared folders and use non-sensitive labels. Anyone using the same DQ data directory can access this history. Set `DQ_FEEDBACK=off` to disable storage, batch scans, record resolution, citations and feedback operations. Ordinary search and get still work by URL. To clear the history, close DQ and remove the feedback database and its SQLite side files. A new search registers the locations again.
