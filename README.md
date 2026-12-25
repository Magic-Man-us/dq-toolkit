# DQ Toolkit

Search local code and documentation from a terminal, Python or an MCP client. DQ returns source URLs for documentation and file and line locations for code. The same SQLite index serves every interface.

[PyPI](https://pypi.org/project/dq-toolkit/) · [Releases](https://github.com/Magic-Man-us/dq-toolkit/releases) · [Contributing](CONTRIBUTING.md) · [Benchmarks](benchmarks/README.md)

## Choose your setup

| I want to… | Start here |
|---|---|
| Look up an API or search a repository | [CLI quickstart](#quickstart) |
| Give an agent search and citation tools | [MCP setup](guides/mcp.md) |
| Use skills and automatic indexing in Claude Code | [Plugin setup](guides/plugin.md) |
| Call search from Python | [Python SDK setup](guides/python.md) |

## Quickstart

Install the [published preview](https://pypi.org/project/dq-toolkit/0.2.0rc5/) with [uv](https://docs.astral.sh/uv/). It includes native commands and 21 documentation sets. You need Python 3.10 or newer. RC5 provides Linux wheels for x86-64 and ARM64.

```bash
uv tool install dq-toolkit==0.2.0rc5
```

**Already using DQ?** RC5 preserves journaled collections and refreshes changed standalone documentation. RC4 and earlier replace all documentation during standalone rebuilds. See [source builds and managed indexes](guides/index.md#protecting-the-index-during-updates). For an isolated trial, run `export XDG_DATA_HOME="$(mktemp -d)"` first and keep using the same shell.

From an empty directory, build the index and find the Pydantic reference for `model_validate`.

```bash
dq-sql rebuild
dq-sql search model_validate --site pydantic --kind doc -k 3 --json
```

Open a returned `url` or pass it to `dq-sql get '<url>' --json` to read the indexed text. The first rebuild downloads an embedding model for semantic search. Keyword search works offline with `--mode lexical`.

## Claude Code plugin

For automatic indexing and skills, install from the marketplace in your terminal. This tracks the default branch and builds with Cargo. See the [plugin guide](guides/plugin.md) for prerequisites and preview checkout instructions.

```bash
claude plugin marketplace add Magic-Man-us/dq-toolkit
claude plugin install dq-toolkit@dq-toolkit
```

## What to try next

- **Find a definition.** Run `dq-sql index --repo .` in a trusted Git checkout, then `dq-sql def <symbol>`. [CLI guide](guides/cli.md)
- **Compare several APIs.** Send up to 16 questions to `scan_index` and fetch citations for the useful matches. [MCP examples](guides/mcp.md)
- **Inspect your index.** Run `dq-sql sources --kind doc` to list available documentation. [Storage and privacy](guides/index.md)

For Python applications, install `dq-toolkit[sdk]==0.2.0rc5` in the project environment. See the [Python example](guides/python.md#run-a-search).

## License

[MIT](LICENSE)

See [upgrading an existing index](guides/index.md#protecting-the-index-during-updates) before switching builds.
