# Python search SDK

[Overview](../README.md) · [Package guide](../python/README.md) · [MCP server](mcp.md)

## Install

Use Python 3.10 or newer on Linux x86-64 or ARM64. Start in a project directory.

```bash
uv venv --python 3.12
uv pip install 'dq-toolkit[sdk]==0.2.0rc5'
source .venv/bin/activate
```

To build from source, substitute `uv pip install '.[sdk]'` from the repository root. This requires Rust, Cargo and a C/C++ compiler.

This installs the optional Pydantic models into the virtual environment. A separate `uv tool install` puts commands on your path in an isolated environment.

## Run a search

Build an isolated trial index in this shell. Skip these two commands to query an existing DQ index.

```bash
export XDG_DATA_HOME="$(mktemp -d)"
dq-sql rebuild
```

Run the following with the environment’s `python`.

```python
from dq_toolkit.sdk import Kind, Mode, SearchRequest, search

page = search(SearchRequest(
    query="model_validate",
    site="pydantic",
    kind=Kind.DOC,
    mode=Mode.LEXICAL,
    limit=3,
))

for hit in page.results:
    print(hit.signature, hit.url)
```

## API

Import from `dq_toolkit.sdk`. The public API consists of `search`, `SearchRequest`, `SearchPage`, `SearchHit`, `SearchError`, `Kind` and `Mode`. The base package can run all four commands without installing Pydantic.

`search(request)` runs one bundled `dq-sql` process per call. For repeated queries, a persistent [MCP session](mcp.md) can reuse the reader and model.

| Request field | Meaning |
|---|---|
| `query` | Required nonempty search text |
| `site` | Optional documentation set or repository name |
| `category` | Optional section family, such as `ai` |
| `kind` | `Kind.DOC` or `Kind.CODE`. Omit to search both. |
| `mode` | `Mode.HYBRID`, `Mode.LEXICAL` or `Mode.VECTOR`. Omit to use the engine default. |
| `limit` | 1 to 50 results, default 5 |

The returned `SearchPage` includes `results`, `total`, the actual `mode` and an optional `note`. Each `SearchHit` includes a signature, snippet, URL, record ID and revision. An empty list is a valid result. Search can save local [record locations](mcp.md#local-storage).

Invalid request values raise `pydantic.ValidationError`. A failed command, 30-second timeout or invalid response raises `dq_toolkit.sdk.SearchError`.
