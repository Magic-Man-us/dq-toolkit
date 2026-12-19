# dq-toolkit

Search documentation and local code from the terminal or an MCP client. DQ bundles Rust commands and a documentation snapshot for Linux and macOS.

## Quick start

```sh
uv tool install dq-toolkit==0.2.0rc1
dq-sql rebuild
dq-sql search model_validate --site pydantic --kind doc -k 3 --json
```

Run the first rebuild in an empty directory to use the bundled documentation. It replaces the documentation in the local index. Set `XDG_DATA_HOME` to a fresh directory first to try DQ alongside an existing installation. The default database is `~/.local/share/dq/code.db`. The first rebuild attempts to download the embedding model. Keyword search remains available offline.

Configure a stdio MCP client to launch `dq-mcp` without arguments. Start with `search_index`, then use `get_citations` to retrieve sources for selected records. Hierarchical search and reranking are experimental and disabled by default.

For optional repository indexing, review `dq-scan --help` before syncing repositories with Git and GitHub CLI. Use `dq-ingest --help` for custom documentation sources in a writable checkout. See the [plugin and CLI guide](https://github.com/Magic-Man-us/dq-toolkit) for details.
