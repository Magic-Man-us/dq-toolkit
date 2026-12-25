# dq-toolkit

Search indexed code and documentation with a local CLI and stdio MCP server. The wheel includes native Rust executables and a documentation snapshot.

## Install the published preview

Use Python 3.10 or newer with [uv](https://docs.astral.sh/uv/). Version `0.2.0rc5` provides Linux wheels for x86-64 and ARM64. The earlier `0.2.0rc1` macOS wheels include only the commands.

```bash
uv tool install dq-toolkit==0.2.0rc5
```

Run the first rebuild in an empty directory. RC5 refreshes changed standalone collections and preserves sync checkpoints. Avoid running older standalone rebuilds against managed indexes. To isolate a trial, set `export XDG_DATA_HOME="$(mktemp -d)"` before running DQ.

```bash
dq-sql rebuild
dq-sql search model_validate --site pydantic -k 3 --json
```

Look for `signature`, `snippet` and `url` in the results. The first rebuild attempts to download the embedding model. Keyword search remains available offline.

## Installed commands

| Command | Purpose |
|---|---|
| `dq-sql` | Build and search your index |
| `dq-mcp` | Start a stdio MCP server for an agent |
| `dq-scan` | Sync GitHub repositories with Git and GitHub CLI |
| `dq-ingest` | Prepare custom documentation in a writable checkout |

Configure a stdio client to launch `dq-mcp` with no arguments and the same data directory. Call `list_sources` with `{"kind":"doc"}` to check the connection. The default index is `~/.local/share/dq/code.db`.

## Python projects

Install the [SDK](https://github.com/Magic-Man-us/dq-toolkit/blob/dq-toolkit--v0.2.0-rc.5/guides/python.md) in your project environment. Use the same data directory as the rebuild above.

```bash
uv venv --python 3.12
uv pip install 'dq-toolkit[sdk]==0.2.0rc5'
source .venv/bin/activate
```

```python
from dq_toolkit.sdk import SearchRequest, search

page = search(SearchRequest(query="model_validate", site="pydantic", limit=3))
for hit in page.results:
    print(hit.url)
```

[Source repository](https://github.com/Magic-Man-us/dq-toolkit) · [RC5 source](https://github.com/Magic-Man-us/dq-toolkit/tree/dq-toolkit--v0.2.0-rc.5) · [Issues](https://github.com/Magic-Man-us/dq-toolkit/issues)
