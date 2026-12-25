# Claude Code plugin

[Overview](../README.md) · [MCP setup](mcp.md) · [Index and storage](index.md)

The plugin registers a local MCP server, three skills and startup hooks. It builds its own Rust commands. A separate PyPI installation is optional.

## Install from the marketplace

You need Claude Code, Git, Rust with Cargo and a C/C++ compiler. Use Xcode Command Line Tools on macOS or the compiler tools provided by your Linux distribution.

```bash
claude plugin marketplace add Magic-Man-us/dq-toolkit
claude plugin install dq-toolkit@dq-toolkit
claude plugin list
```

The marketplace tracks the default GitHub branch. For the release candidate or local changes, use the checkout instructions below instead. The [installer](../install.sh) checks prerequisites and skips existing installations. Run `bash install.sh` from a checkout to use it.

## Try a specific checkout

For the published preview, clone its tag into a new directory.

```bash
git clone --branch dq-toolkit--v0.2.0-rc.5 --depth 1 https://github.com/Magic-Man-us/dq-toolkit.git
claude --plugin-dir "$PWD/dq-toolkit"
```

To test changes in an existing checkout, run `claude --plugin-dir "$PWD"` from its root. Load only one copy of DQ per session.

## Verify the first session

The plugin builds the binaries and loads bundled documentation in the background. The initial embedding step downloads the model. Run `/reload-plugins` after setup completes. Ask Claude to list DQ documentation sources, then try one of these requests.

| Skill | Example |
|---|---|
| `doc-search` | Find the signature of Pydantic’s `field_validator` and cite its source. |
| `code-search` | Where is `index_repo` defined in this checkout? |
| `resolve-doc-source` | Find an ingestion recipe for a library I want to add. |

Automatic code indexing requires a GitHub origin and an available `dq-sql` binary at startup. If the first build is still running, start another session after it finishes. For other local repositories, use the [standalone CLI](cli.md#search-a-repository). Indexing copies source text to your [local data directory](index.md).

## Troubleshooting

The default log directory is `~/.cache/dq`. Setting `XDG_CACHE_HOME` moves it to `$XDG_CACHE_HOME/dq`.

| Symptom | Check |
|---|---|
| Server fails to start | Check `build.log` for the compiler or Cargo error. Fix it and reload. |
| Missing documentation | Check `docs-load.log` and ask for `list_sources` with `kind="doc"`. |
| Repository absent | Check `git remote get-url origin` and `index-bg.log`. |
| Unexpected results across clients | Check that both use the same `XDG_DATA_HOME`. |

With `jq` installed, usage hooks record local subagent call counts, response sizes and timing in `usage.log`. To update a marketplace install, run `claude plugin update dq-toolkit@dq-toolkit` and reload the plugin.
