# dq-toolkit

Local-first **documentation and code search** for Claude Code. It indexes curated library docs and your own source code into a single SQLite store, then exposes both to the agent through the **dq MCP server** (a typed surface over the `dq-sql` engine). Search runs offline against the local store; only ingest/refresh and the opt-in `fetch_doc_page` touch the network.

## Tools

| Tool | Kind | What it does |
|------|------|--------------|
| `dq` | MCP server | The agent's query surface (`dq-mcp`, stdio JSON-RPC): tools `search_index`, `get_record`, `fetch_doc_page`, `goto_definition`, `find_references`, `explore_symbol`, `get_records`, `grep_source`, `ast_query`, `list_repos`, `list_sources`, `inspect_schema` over `code.db`. Shells to `dq-sql`; read-only except `fetch_doc_page` (live-fetches an already-indexed doc url). |
| `dq-sql` | CLI binary | The engine behind the MCP + the indexer. The unified SQLite store (`~/.local/share/dq/code.db`): `index [--repo <dir>]`, `rebuild`, plus the query commands the MCP calls (`search`/`get`/`fetch`/`def`/`refs`/`grep`/`ast`/`manifest`/`sources`/`schema`) and `export`/`import` |
| `dq-scan` | CLI binary | Syncs the GitHub clone cache: `dq-scan refresh [--full]` (clone/pull repos into `~/.cache/dq/repos`) |
| `dq-ingest` | CLI binary | Ingests docs (`url` / `git` / `local` / `pkg`) → JSONL, then `normalize` / `validate` / `quality` |
| `doc-search`, `code-search`, `resolve-doc-source` | Plugin skills | Drive the dq MCP tools from a Claude Code session |

The agent queries through the **dq MCP tools**; `dq-sql` is the engine they shell to. The plugin installs a **SessionStart hook** that indexes the active repo's working tree into `code.db` and injects the code and doc catalog into Claude's context.

## Install

Use it as a standalone CLI, as a Claude Code plugin, or both — the plugin just wraps the same binaries.

**Standalone (CLI):** build from source (needs a recent stable Rust toolchain):

```bash
git clone <this-repo> dq-toolkit && cd dq-toolkit
make plugin                 # builds dq-scan, dq-sql, dq-mcp, dq-ingest into bin/
export PATH="$PWD/bin:$PATH"
dq-sql rebuild              # populate the index from config/doc_sets.toml + data/
dq-sql search "your query" --kind doc -k 5
```

`dq-sql` resolves the doc root from `--docs-root`, then `$DQ_DOCS_ROOT`, then `$CLAUDE_PLUGIN_ROOT`, then the current directory — so running from the checkout just works.

**As a Claude Code plugin** — one line (macOS/Linux; needs `claude`, `cargo`, `git`):

```bash
curl -fsSL https://raw.githubusercontent.com/Magic-Man-us/dq-toolkit/main/install.sh | bash
```

[install.sh](install.sh) adds the marketplace, installs the plugin, validates it, and prints these steps. (While the repo is private the `curl` needs auth — collaborators can `git clone … && ./install.sh`, or run `claude plugin marketplace add Magic-Man-us/dq-toolkit && claude plugin install dq-toolkit@dq-toolkit` directly.) Then:

1. Start Claude Code in any repo. A SessionStart hook builds the binaries for your platform in the background (`cargo` required; ~a minute, watch `~/.cache/dq/build.log`).
2. Run `/reload-plugins` once the build finishes.
3. Ask a doc or code question — *"signature of `model_validate` in pydantic", "where is `open` defined"* — and Claude answers from the offline index, cited. The `doc-search`, `code-search`, and `resolve-doc-source` skills trigger automatically; add a doc set with `/resolve-doc-source <library-or-url>`.

The repo is private, so the command works for collaborators now and for everyone once it's public. Updates: `claude plugin update dq-toolkit@dq-toolkit` (the next session rebuilds if the source changed).

For local dev, `make plugin && make deploy` builds into `bin/` and syncs to the cache; the launcher prefers the data-dir binaries, falls back to `bin/`.

## How It Works

### Feed pipelines

```mermaid
flowchart LR
    subgraph Code["Code feed"]
        GH["GitHub repos"]
        SCAN["dq-scan refresh"]
        CACHE["~/.cache/dq/repos"]
        IDX["dq-sql index"]
    end

    subgraph Docs["Doc feed"]
        ING["dq-ingest"]
        JSONL[("data/*.jsonl")]
        CFG[("config/doc_sets.toml")]
        RB["dq-sql rebuild"]
    end

    DB[("~/.local/share/dq/code.db")]
    ENGINE["dq-sql<br/>(engine)"]
    MCP["dq MCP<br/>(agent surface)"]
    AGENT["Claude Code agent"]

    GH --> SCAN --> CACHE --> IDX --> DB
    ING --> JSONL
    JSONL --> RB
    CFG --> RB
    RB --> DB

    AGENT -->|"tool call"| MCP
    MCP -->|"dq-sql … --json"| ENGINE
    ENGINE -->|"SQL + FTS5"| DB

    style Code fill:#4a90d9,color:#fff
    style Docs fill:#e67e22,color:#fff
    style DB fill:#e74c3c,color:#fff,stroke:#e74c3c
    style MCP fill:#2ecc71,color:#fff
```

Two write paths fill one store; one read path serves the agent. Ingest (code via
`dq-scan`+`dq-sql index`, docs via `dq-ingest`+`dq-sql rebuild`) writes `code.db`;
the agent reads it through the MCP tools, which shell to the `dq-sql` engine.

**Code:** `dq-scan refresh` clones/pulls your GitHub repos into `~/.cache/dq/repos`. `dq-sql index` walks that cache with tree-sitter, extracts symbols, and writes them into `code.db` as `kind='code'` rows. The SessionStart hook also runs `dq-sql index --repo <active>` so the active repo's working tree is indexed at its live state.

**Docs:** `dq-ingest` fetches and normalizes documentation into `data/*.jsonl`. [config/doc_sets.toml](config/doc_sets.toml) groups those files into named sets. `dq-sql rebuild` loads them into `code.db` as `kind='doc'` rows.

### Query path

```mermaid
flowchart LR
    Q["doc / code question"] --> SK{"doc-search /<br/>code-search skill"}
    SK -->|"quick lookup"| INLINE["dq tools inline<br/>~6 ms"]
    SK -->|"heavy / multi-step"| SUB["research / code-research<br/>subagent · own context"]
    INLINE --> MCP["dq MCP"]
    SUB --> MCP
    MCP -->|"dq-sql … --json"| ENG["dq-sql engine"]
    ENG -->|"SQL + FTS5"| DB[("code.db")]
    DB -.->|"results"| MCP -.-> ANS["cited answer"]

    style SK fill:#9b59b6,color:#fff
    style MCP fill:#2ecc71,color:#fff
    style DB fill:#e74c3c,color:#fff
```

A doc/code skill routes by size: a quick lookup calls the dq tools **inline** (~6 ms); heavy multi-step research forks a `research`/`code-research` subagent that does the churn on its own context and returns a tight cited answer. Both read through the same MCP → `dq-sql` → store path.

## Unified Store (code + docs)

`~/.local/share/dq/code.db` is one SQLite + FTS5 store holding **both** code symbols (`kind='code'`) and documentation records (`kind='doc'`). The agent queries it through the dq MCP tools (`search_index`, `get_record`, `fetch_doc_page`, `goto_definition`, `find_references`, `explore_symbol`, `get_records`, `grep_source`, `ast_query`, `list_repos`, `list_sources`, `inspect_schema`); each maps to the matching `dq-sql` subcommand (e.g. `search_index` → `dq-sql search`) and returns its JSON. `fetch_doc_page` is the one non-read-only tool — it live-fetches a doc page, but only a url already present in the index. The MCP server (`dq-mcp`) is a stdio JSON-RPC surface over the engine — `serde`/`serde_json` its only dependencies.

`dq-sql index` extracts symbols with tree-sitter; the store keeps the **full structure** (not just text): `symbol_kind`, `container`/scope, line range, and a `meta` JSON of params/returns/decorators/async — plus a relationship graph in `edges` (`inherits`, `contains`). Private source bodies live under `~/.local/share/dq`, never in this repo.

Search uses FTS5 with porter stemming (so "validators" matches "validate"), ranks `signature`/title matches above body mentions, and falls back from strict AND to OR when a multi-word query would otherwise return nothing.

`dq-sql schema --json` inspects the layout:

| Table | Purpose |
|-------|---------|
| `sources` | Registry of every doc set and code repo (`kind` = `doc` or `code`). `repos` is a read-only view of `kind='code'` rows. |
| `symbols` | One row per code symbol or doc section (FTS-searchable; structured columns for code) |
| `symbols_fts` | FTS5 over `signature` and `body` (porter-stemmed; a record's title is stored in `signature`) |
| `edges` | Symbol relationships — `inherits`, `contains` |
| `defs` / `refs` | Definition and reference locations |

The DB is a derived cache. Build/refresh:

```bash
dq-sql rebuild          # repopulate both: code (from clones) and docs (from data/*.jsonl)
dq-sql index            # code only, incremental, HEAD-gated (frequent path)
dq-sql index --repo .   # index one working-tree repo, bypassing HEAD gate
dq-scan refresh && dq-sql index   # full code refresh (clone cache + index)
```

`dq-sql sources` prints a one-line summary per indexed repo or doc set; `dq-sql sources --kind doc` lists only doc sets. The DB path is derived from `XDG_DATA_HOME`: `$XDG_DATA_HOME/dq/code.db`, defaulting to `~/.local/share/dq/code.db`.

### Self-heal

`code.db` self-heals to the current schema. If only derived objects drift (the FTS table, indexes, views, triggers — e.g. a tokenizer change), `dq-sql` recreates just those and rebuilds `symbols_fts` from the existing `symbols` table in place — no re-clone, no re-index. Only a base-table change (or a foreign DB) triggers a full wipe-and-repopulate.

### Trust model

Ingestion treats recipes ([config/doc_sets.toml](config/doc_sets.toml)) and the sources they
point at as untrusted. Recipe fields are validated at the parse boundary
([crates/dq-engine/src/validate.rs](crates/dq-engine/src/validate.rs)): git targets are
scheme-allowlisted and rejected if option-like, `docs_path` can't traverse, package names are
charset-constrained — and every git/tool subprocess runs as an argv array with a `--`
end-of-options marker. HTTP fetches are `http(s)`-only and blocked from loopback/internal
addresses, on the initial URL and every redirect. The query path is read-only: the MCP shells
to `dq-sql` with bound SQL parameters, and indexed text reaches the agent as data.

## Usage

### Search docs

```bash
dq-sql search "BaseModel validation" --kind doc --json -k 5
dq-sql search "field_validator mode before" --site pydantic --json -k 5
dq-sql sources --kind doc                                    # list installed doc sets
```

### Search code

```bash
dq-sql search "index_repo extract" --kind code --json -k 5
dq-sql def index_repo --json
dq-sql refs DocRecord --site dq-toolkit --json
dq-sql grep "struct .*Config" --lang rust --site dq-toolkit --json
```

### As a Claude Code plugin

The plugin works automatically — start a session and the `doc-search`, `code-search`, and `resolve-doc-source` skills are available. `doc-search`/`code-search` answer quick lookups by calling the dq tools inline, and dispatch a forked `research`/`code-research` subagent only for heavy multi-step work; `resolve-doc-source` always runs as a forked `doc-source-resolver` agent. `dq-scan refresh && dq-sql index` refreshes the code index.

## Development

```bash
make plugin    # build dq-scan, dq-sql, dq-mcp, dq-ingest into bin/
make deploy    # build, then sync binaries/skills/commands/hooks to the plugin cache
make test      # cargo test --workspace
make lint      # cargo fmt + clippy -D warnings
make audit     # cargo-deny: advisories, sources, bans, licenses
```

After `make deploy`, run `/reload-plugins` in active sessions.

CI (`.github/workflows/`) runs the same gates on every push and PR: `ci.yml` is
build + `clippy -D warnings` + test; `security.yml` is OSV-Scanner over `Cargo.lock`
plus `cargo-deny`, with a weekly re-scan. Dependabot (`.github/dependabot.yml`)
opens grouped weekly cargo/actions updates.

### Add a new doc set

```bash
# 1. Ingest
cargo run -p dq-ingest -- git https://github.com/user/library.git --name mylib

# 2. Normalize, validate, quality-check
cargo run -p dq-ingest -- normalize data/mylib.jsonl -i
cargo run -p dq-ingest -- validate data/mylib.jsonl
cargo run -p dq-ingest -- quality data/mylib.jsonl --threshold 50 --fix

# 3. Register in config/doc_sets.toml, then rebuild
dq-sql rebuild
```

The `resolve-doc-source` skill automates this end to end.

## Project Layout

```
dq-toolkit/
├── crates/
│   ├── dq-engine/     # Shared types: DocRecord, doc_sets.toml parser, recipe validation
│   ├── dq-scan/       # tree-sitter extraction lib + dq-scan clone-cache binary
│   ├── dq-sql/        # SQLite index + query engine (dq-sql CLI, behind the MCP)
│   ├── dq-ingest/     # Ingestion pipeline (fetch, parse, normalize)
│   └── dq-mcp/        # dq MCP server (stdio JSON-RPC) — the agent's typed query surface
├── config/
│   └── doc_sets.toml          # Doc set registry (name, JSONL files, metadata)
├── data/
│   └── *.jsonl                # Curated documentation records
├── bin/
│   └── dq-{scan,sql,mcp,ingest}  # Compiled binaries (gitignored; built on install)
├── hooks/
│   └── hooks.json             # SessionStart (build, index, catalog) + usage tracking (PostToolUse/SubagentStop)
├── scripts/                   # Hook scripts (ensure-binaries, launch-mcp, code-index, doc-catalog, usage-*) + dev/CI helpers
├── skills/
│   ├── doc-search/            # Library/API doc lookup
│   ├── code-search/           # Repo-wide code navigation
│   └── resolve-doc-source/    # Add a doc set by measured ingest
├── agents/
│   ├── dq-research.md             # research: cited doc/code retrieval from the dq index
│   ├── dq-code-research.md        # code-research: investigate a repo (commits, bugs, upstream/downstream)
│   └── dq-doc-source-resolver.md  # doc-source-resolver: resolve a library to its doc source
├── .github/
│   ├── workflows/             # ci.yml (build/clippy/test) + security.yml (OSV + cargo-deny)
│   └── dependabot.yml         # Grouped weekly cargo + actions updates
├── deny.toml                  # cargo-deny policy (advisories, sources, bans, licenses)
└── Makefile                   # Build, deploy, test, lint, audit
```

## License

[MIT](LICENSE) © Magic-Man
