# Contributing to DQ Toolkit

[Overview](README.md) · [Plugin setup](guides/plugin.md) · [Python SDK](guides/python.md) · [Benchmarks](benchmarks/README.md)

## Repository map

| Directory | Responsibility |
|---|---|
| [crates/](crates/) | Rust engine, ingestion, indexing, CLI and MCP server |
| [python/](python/) | Wheel build, native command launchers, optional SDK and its tests |
| [.claude-plugin/](.claude-plugin/) | Plugin and marketplace manifests |
| [hooks/](hooks/) | Plugin startup, binary checks, index refresh and usage tracking |
| [skills/](skills/) and [agents/](agents/) | Claude Code skills and research agents |
| [config/](config/) and [data/](data/) | Source definitions and bundled documentation |
| [guides/](guides/) | Setup and user reference |
| [scripts/](scripts/) | Developer checks, integration tests and benchmark drivers |
| [benchmarks/](benchmarks/) and [eval/](eval/) | Results, methodology and pinned inputs |

See the [crate map](skills/code-search/references/architecture.md) for parser and engine ownership.

## Build and check

Use Rust 1.92 or newer, a C/C++ compiler, Git and Python 3.11 or newer for contributor scripts. Install `cargo-deny` for `make audit`.

```bash
cargo build --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
make audit
python3 scripts/check_doc_links.py
python3 scripts/sync_agent_standard.py --check
scripts/check_agent_tools.sh
DQ_TEST_BIN_DIR="$PWD/target/debug" python3 -m unittest discover -s scripts -p 'test_*bench*.py'
DQ_VERIFY_QUALITY=1 scripts/test-fresh-install.sh target/debug
```

The fresh install test uses an isolated home and downloads the model. To test the plugin in a session, use `claude --plugin-dir "$PWD"` from this checkout. `make plugin` copies release binaries into `bin/`. Reserve `make deploy` for an existing local developer cache because it synchronizes files with deletion enabled.

## Build a wheel

```bash
uv build --wheel --out-dir target/wheels
PYTHONPATH="$PWD/scripts" python3 scripts/test-wheel.py target/wheels/*.whl
```

Use an output directory containing one wheel. The smoke test installs the base wheel, builds a disposable index, exercises MCP and then installs the SDK extra. A normal installation is required because the wheel hook bundles executables and data.

## Release checks

Keep the Rust workspace version and the plugin manifest aligned. The Python version comes from the plugin manifest. The [CI workflow](.github/workflows/ci.yml) checks builds, tests and links. The [wheel workflow](.github/workflows/publish.yml) tests Linux x86-64 on packaging pull requests and adds Linux ARM64 for release tags. Publishing uses a trusted publisher on matching version tags. The [dependency checks](.github/workflows/security.yml) also run weekly.

## Add a new doc set

`/resolve-doc-source <library-or-url>` automates this end to end. By hand:

```bash
# 1. Ingest
cargo run -p dq-ingest -- git https://github.com/user/library.git --name mylib

# 2. Normalize, validate, quality-check
cargo run -p dq-ingest -- normalize data/mylib.jsonl -i
cargo run -p dq-ingest -- validate data/mylib.jsonl
cargo run -p dq-ingest -- quality data/mylib.jsonl --threshold 50 --fix

# 3. Register in config/doc_sets.toml, then rebuild
cargo run -p dq-sql --bin dq-sql -- rebuild
```
