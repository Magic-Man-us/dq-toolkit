# dq-toolkit

Local-first **documentation and code search** for Claude Code. Ask *"signature of `model_validate` in pydantic"* or *"where is `index_repo` defined"* and the agent answers from a local SQLite index of curated library docs and your own repos — offline, cited, in milliseconds.

## Install

### Standalone CLI and MCP server

The 0.2.0 release candidate bundles the four native commands and a documentation snapshot. Its existing macOS wheels remain available. Automated builds for subsequent releases target Linux x86-64 and ARM64. Install the exact prerelease on a supported Linux or macOS host with Python 3.10 or newer.

```bash
uv tool install dq-toolkit==0.2.0rc1
dq-sql rebuild
dq-sql search model_validate --site pydantic --json
```

Run the first rebuild from an empty directory. It replaces the documentation in the current DQ index. To keep a trial isolated, set `XDG_DATA_HOME` to a new directory before running any DQ commands. Configure a stdio MCP client to launch `dq-mcp`. The [wheel guide](python/README.md) covers the other commands.

### Claude Code plugin

One line (macOS/Linux; needs `claude`, `cargo`, `git` and a C/C++ compiler):

```bash
curl -fsSL https://raw.githubusercontent.com/Magic-Man-us/dq-toolkit/main/install.sh | bash
```

Or run the two steps [install.sh](install.sh) wraps:

```bash
claude plugin marketplace add Magic-Man-us/dq-toolkit
claude plugin install dq-toolkit@dq-toolkit
```

Then:

1. Start Claude Code in any repo. The first session builds the binaries in the background (about 3 minutes; log at `~/.cache/dq/build.log`). It then loads the bundled doc sets and embeds them for semantic search (about 15 seconds, including a one-time ~30 MB model download; log at `~/.cache/dq/docs-load.log`).
2. Run `/reload-plugins` when the build finishes.
3. Ask a doc or code question — the skills trigger automatically.

Update with `claude plugin update dq-toolkit@dq-toolkit`; the next session rebuilds if the source changed and reloads the docs if the doc sets or binaries changed.

## Use

The plugin adds three skills that route your question to the index:

| Skill | Ask it things like |
|-------|--------------------|
| `doc-search` | *"signature of `field_validator` in pydantic"*, *"what options does `reqwest::ClientBuilder` take"* |
| `code-search` | *"where is `open` defined"*, *"who calls `fetch_url`"*, *"what changed in this repo last week"* |
| `resolve-doc-source` | `/resolve-doc-source <library-or-url>` — add a new doc set to the index |

Quick lookups run inline (~6 ms); heavy multi-step research forks a `research`/`code-research` subagent that returns a tight cited answer. SessionStart hooks keep the active repo's working tree indexed, load the bundled doc sets when they change, and inject the code/doc catalog into context.

Refresh the code index any time with `dq-scan refresh && dq-sql index`.

### Pydantic documentation

Use `bin/dq-sql search RepoContext --kind doc --site pydantic --category ai -k 5 --json`.
Open a returned URL with `bin/dq-sql get '<url>' --json`. The `pydantic` doc set
groups validation, AI, settings and overview records. Search also accepts
`pydantic_ai`, `pydantic_settings` and `pydantic_hub` as shortcuts for the
`ai`, `settings` and `overview` categories. The CLI and MCP search return
the canonical site. Any explicit category still applies. Code queries retain
exact repository names.

Older unclassified JSONL records receive their category on the next documentation rebuild.

## How It Works

Two write paths fill one store; one read path serves the agent.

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
    MCP -->|"resident search and scan"| ENGINE
    MCP -->|"CLI for other tools"| ENGINE
    ENGINE -->|"SQL + FTS5"| DB

    style Code fill:#4a90d9,color:#fff
    style Docs fill:#e67e22,color:#fff
    style DB fill:#e74c3c,color:#fff,stroke:#e74c3c
    style MCP fill:#2ecc71,color:#fff
```

**Code:** `dq-scan refresh` clones/pulls your GitHub repos into `~/.cache/dq/repos`. `dq-sql index` walks that cache with tree-sitter, extracts symbols from Python, Rust, TypeScript, JavaScript (including JSX and CommonJS-style `exports.x = function …` assignments) and Go, and writes them into `code.db` as `kind='code'` rows. The SessionStart hook also indexes the active repo's working tree at its live state.

**Docs:** `dq-ingest` fetches and normalizes documentation into `data/*.jsonl`. [config/doc_sets.toml](config/doc_sets.toml) groups those files into named sets. `dq-sql rebuild` loads them into `code.db` as `kind='doc'` rows.

**Query** — The MCP server keeps the SQLite reader and local embedding model open for searches and scans. Other tools can call the local CLI. Search and retrieval can save record locations. Only `annotate_records` writes ratings. A live `fetch_doc_page` request requires a URL already in the index. Ingest, refresh and the first model download also use the network.

### Find several answers and cite the evidence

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

The CLI accepts the same JSON on stdin with hyphenated command names. For a human rating use `dq-sql annotate-records --human`. This is an attribution label. It does not verify identity.

```bash
printf '%s\n' '{"queries":["model_validate","field_validator"]}' | dq-sql scan-index
dq-sql search model_validate --task validation --json
printf '%s\n' '{"alias":"field-check"}' | dq-sql recall-records
```

**Local storage** — JSON search, get and scan save locators in `$XDG_DATA_HOME/dq/feedback.db` (default `~/.local/share/dq/feedback.db`). It can contain private paths, URLs and labels. Keep it out of shared folders and use non-sensitive labels. Anyone using the same DQ data directory can access this history. Set `DQ_FEEDBACK=off` to disable storage and the five tools. Ordinary search and get still work by URL. To clear the history, close DQ and remove the feedback database and its SQLite side files. A new search registers the locations again.


### The binaries

| Binary | Role |
|--------|------|
| `dq-mcp` | Local stdio MCP server with resident search and batch scans |
| `dq-sql` | Engine + indexer for the SQLite store: `index`, `rebuild`, `search`, `get`, `def`, `refs`, `grep`, `ast`, `sources`, `schema`, `export`/`import` |
| `dq-scan` | Syncs the GitHub clone cache: `dq-scan refresh [--full]` |
| `dq-ingest` | Ingests docs (`url` / `git` / `local` / `pkg`) → JSONL, then `normalize` / `validate` / `quality` |

## Standalone CLI (without the plugin)

Build from source (requires Rust 1.92 or newer):

```bash
git clone https://github.com/Magic-Man-us/dq-toolkit.git && cd dq-toolkit
make plugin                 # build dq-scan, dq-sql, dq-mcp, dq-ingest into bin/
export PATH="$PWD/bin:$PATH"
dq-sql rebuild              # populate the index from config/doc_sets.toml + data/
```

Then query directly:

```bash
dq-sql search "BaseModel validation" --kind doc --json -k 5
dq-sql search "field_validator mode before" --site pydantic --json -k 5
dq-sql def index_repo --json
dq-sql refs DocRecord --site dq-toolkit --json
dq-sql grep "struct .*Config" --lang rust --site dq-toolkit --json
dq-sql sources --kind doc   # list installed doc sets
```

`dq-sql` finds the doc root from `--docs-root`, then `$DQ_DOCS_ROOT`, then `$CLAUDE_PLUGIN_ROOT`, then the current directory.

## The Store

`~/.local/share/dq/code.db` (path from `XDG_DATA_HOME`) is one SQLite + FTS5 store holding both code symbols (`kind='code'`) and documentation records (`kind='doc'`). Indexing keeps the full structure, not just text: `symbol_kind`, `container`/scope, line range, a `meta` JSON of params/returns/decorators/async, and a relationship graph in `edges` (`inherits`, `contains`). Private source bodies live under `~/.local/share/dq`, never in this repo.

Search uses FTS5 with porter stemming (so "validators" matches "validate"), ranks title/signature matches above body mentions, and falls back from strict AND to OR when a multi-word query would otherwise return nothing.

Doc records also carry a semantic vector, stored in [sqlite-vec](https://github.com/asg017/sqlite-vec) and made by a static Model2Vec model loaded through [Kitoken and SafeTensors](crates/dq-sql/src/embedding.rs) (default `minishlab/potion-base-8M`, override with `$DQ_EMBED_MODEL`). By default `search` runs **hybrid**: the BM25 candidates and the nearest doc vectors are fused by reciprocal rank, so a question phrased differently from the page still finds it: "persist agent state to disk" reaches strands' session-management and state pages, which BM25 alone does not return. `--mode lexical` is BM25 only, which is right for exact identifiers, and `--mode vector` is vectors only. Code symbols are always matched lexically. Every mode falls back to lexical when no vectors are stored or the model can't load, and `--json` output reports the `mode` that actually ran. `$DQ_SEARCH_MODE` sets the default mode.

`rebuild` embeds the doc records after loading them, and `dq-sql embed` does it on its own. The first run downloads the model (about 30 MB) into the Hugging Face cache. Vectors are cached by model and text, so a rebuild only re-embeds pages whose text changed.

`dq-sql schema --json` inspects the layout:

| Table | Purpose |
|-------|---------|
| `sources` | Registry of every doc set and code repo (`kind` = `doc` or `code`) |
| `symbols` | One row per code symbol or doc section (FTS-searchable; structured columns for code) |
| `symbols_fts` | FTS5 over `signature` and `body` (porter-stemmed) |
| `symbols_vec` | sqlite-vec `vec0` table of doc-record vectors, partitioned by `repo` |
| `embed_cache` | Vectors keyed by model and embedded text, so rebuilds skip unchanged pages |
| `edges` | Symbol relationships: `inherits`, `contains` |
| `defs` / `refs` | Definition and reference locations |

### Protecting the index during updates

Use `dq-sql rebuild --docs-only` to reload the manifest without scanning the clone cache. The plugin uses this path on startup. Removing a set from the manifest deliberately removes its indexed rows. A missing or unreadable declared file instead rolls back the reload. A set marked `optional_until_ingested = true` can be absent on first install. This covers the Pydantic blog, which arrives through refresh.

A cache scan prunes only missing committed clones under the scanned root. A missing cache directory leaves the index alone. Give each working tree and doc set a distinct name. Indexing a different source under an existing name returns an error.

If SQLite is busy, let the writer finish and retry. DQ can repair derived indexes, views, triggers and vector tables in place. It leaves an incompatible base schema or foreign database untouched. Before rebuilding from scratch, stop all DQ processes and preserve the database and its SQLite sidecars together.

Run `dq-sql embed` after upgrading an older index or changing the embedding model. DQ fingerprints the weights, tokenizer and effective settings. Search falls back to lexical retrieval until the active vectors match the model. Plain vector searches compute exact totals across distinct filtered documents, including pages beyond 4,096 rows. This requires ranking the full filtered set. Default hybrid search uses a bounded candidate pool and reports an estimated total.

`dq-sql export --out index.jsonl` writes a version 2 dump with both source kinds, symbol metadata, graph edges, definitions and references. Import into a fresh data directory with `dq-sql import index.jsonl`, then run `dq-sql embed` to generate vectors. Import also accepts older dumps and reconstructs document registrations from their symbols. Feedback and cached vectors are separate from the dump.

### Updating the index

```bash
dq-sql rebuild --docs-only        # update docs and preserve working trees
dq-sql rebuild                    # repopulate both: code (from clones) and docs (from data/*.jsonl), then embed docs
dq-sql embed                      # (re)embed doc records only
dq-sql index                      # code only, incremental, HEAD-gated (frequent path)
dq-sql index --repo .             # index one working-tree repo, bypassing HEAD gate
dq-scan refresh && dq-sql index   # full code refresh (clone cache + index)
```

## Trust Model

Ingestion treats recipes ([config/doc_sets.toml](config/doc_sets.toml)) and the sources they
point at as untrusted. Recipe fields are validated at the parse boundary
([crates/dq-engine/src/validate.rs](crates/dq-engine/src/validate.rs)): git targets are
scheme-allowlisted and rejected if option-like, `docs_path` can't traverse, package names are
charset-constrained, and every git/tool subprocess runs as an argv array with a `--`
end-of-options marker. HTTP fetches are `http(s)`-only and blocked from loopback/internal
addresses, on the initial URL and every redirect. Search uses bound SQL parameters, and indexed text reaches the agent as data.

## Search performance and ranking

For repeated lookups, keep one MCP session open. Use `scan_index` for several checks with a shared response budget. To try experimental ranking for documentation identifiers, pass `rerank=true` to `search_index` or `scan_index`. The CLI equivalent is `dq-sql search ModelInstructions --site pydantic --rerank --json`.

This option reorders documentation within the first 20 candidates using headings, URL anchors, nearby sections and links. It leaves code slots fixed. Keep the default for general questions. The experiment improved identifier lookups and lost one first-place answer on the Pydantic question set.

To experiment with prose questions, set `hierarchical=true` on either tool or use `dq-sql search 'how do I override dependencies' --site pydantic --hierarchical --json`. This option searches documentation only. It scores sections using their parent page and fills sparse results with neighboring sections. The reported total covers the bounded candidate pool. Search was faster on the independent questions, but one fewer answer appeared in the first five.

See the [search goal and release checklist](benchmarks/search-goal.md) for measurements, cache behavior and reproduction steps.

## Optional Decisions benchmark

Compare local hybrid search with [Decisions](https://developers.openai.com/api/docs/guides/decisions) on the [18 labeled questions](eval/search_eval.json). This experiment runs separately from the MCP tools. It never changes saved feedback or production rankings.

Build with `cargo build --workspace --release --locked` and run from the repository root. Use a temporary, docs-only index. The first rebuild may download the embedding model.

```bash
work=$(mktemp -d /tmp/dq-eval.XXXXXXXX)
XDG_DATA_HOME="$work/data" XDG_CACHE_HOME="$work/cache" \
  target/release/dq-sql rebuild --docs-root "$PWD"
python3 scripts/decisions_bench.py --bin target/release/dq-sql --data-home "$work/data"
```

For a paid comparison, supply `OPENAI_API_KEY` through your secret manager and append `--send` to the Python command. Try `--limit 1` first. A full run makes up to 18 API requests. Each request includes one public benchmark question, a product name and up to five headings and excerpts from hash-checked public fixtures. Labels and local paths stay on the machine.

The JSON report includes aggregate token counts when available and a response count for each reported field. Compare first-hit accuracy, mean reciprocal rank at five and median and p95 latency. Reranking the same five passages cannot increase top-five recall. A failed or refused judgment keeps the original order and marks the run incomplete. A local baseline alone cannot establish an improvement. These questions cover Claude Code and Strands. Assess other collections separately.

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
plus `cargo-deny`, with a weekly re-scan. Dependabot opens grouped weekly cargo/actions updates.

### Add a new doc set

`/resolve-doc-source <library-or-url>` automates this end to end. By hand:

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

## Project Layout

```
dq-toolkit/
├── crates/
│   ├── dq-engine/     # Shared types: DocRecord, doc_sets.toml parser, recipe validation
│   ├── dq-scan/       # tree-sitter extraction lib + dq-scan clone-cache binary
│   ├── dq-sql/        # SQLite index + query engine (dq-sql CLI, behind the MCP)
│   ├── dq-ingest/     # Ingestion pipeline (fetch, parse, normalize)
│   └── dq-mcp/        # dq MCP server (stdio JSON-RPC), the agent's typed query surface
├── config/
│   └── doc_sets.toml          # Doc set registry (name, JSONL files, metadata)
├── data/
│   └── *.jsonl                # Curated documentation records
├── bin/
│   └── dq-{scan,sql,mcp,ingest}  # Compiled binaries (gitignored; built on install)
├── hooks/
│   └── hooks.json             # SessionStart (build, index, docs load, catalog) + usage tracking
├── scripts/                   # Hook scripts (ensure-binaries, launch-mcp, code-index, doc-load-bg, doc-catalog, usage-*) + dev/CI helpers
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
