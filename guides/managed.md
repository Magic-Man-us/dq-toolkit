# Managed deployments

Use one version of all four binaries in a deployment. Run each with `--version` to verify the version. Keep the deployment's `XDG_DATA_HOME`, `XDG_CACHE_HOME` and `DQ_DOCS_ROOT` separate from individual developer indexes. Installers should verify the artifact digest before replacing any executables.

## Reader profile

Set `DQ_MCP_PROFILE=reader` for a persistent catalog reader. This profile opens the existing SQLite index read-only, omits feedback and generic batch tools, and never registers local feedback locators. It may save bounded scheduling hints under the DQ data directory for canonical Pydantic documentation pages. The hints contain page URLs without fragments. A reader uses the native session even when a standalone subprocess override is present. Leave the variable unset for the full standalone tool set.

Use `search_pydantic` for scoped documentation, including exact headings, branches and related sections. Use `scan_pydantic` for a bounded batch. The CLI equivalents return JSON.

```sh
dq-sql pydantic 'docs/ai/graph/' --scope graph
dq-sql scan-pydantic --follow 1 --max-bytes 4096 -- Graph Agent
```

MCP clients can browse `dq://index/docs`, `dq://index/code` and `dq://index/pydantic`. Discover parameterized routes with `resources/templates/list`. Follow each returned `resource_uri` as supplied. Resource reads use the local catalog.

## Managed code

Set `DQ_SNAPSHOT_ROOT` to a canonical absolute directory named `trees`. A snapshot directory has the form `trees/<64 lowercase hex>/<repository>` and contains immutable source files without a Git checkout. The publisher supplies the 40-character lowercase revision and is responsible for associating it with the source tree.

- `dq-sql index --snapshot <directory> --revision <sha>` publishes a single tree.
- `dq-sql index --retire-snapshot <directory>` requires the exact published root.
- `dq-sql index --cached-repo <directory>` rescans one Git clone directly under the configured clone cache.

For atomic multi-repository changes, point `XDG_DATA_HOME` at an empty staging directory and run `dq-sql index --init-snapshot-stage`. Copy the live `sources` catalog into the stage under one consistent read. Keep that baseline separately while applying changes to the staged index. After all stage writes, create three tables in the stage. The `baseline` table holds the original rows in the same column order as `sources`. The `replacements` and `retirements` tables each have a single primary key column named `name` listing the corresponding repositories. Use the live data root for `dq-sql index --publish-snapshots <absolute-stage-db>`. An outdated baseline or incomplete replacement aborts the batch. Recreate a stale stage from the current catalog.

## Optional journal worker

Only set `DQ_SYNC_ROOT` for deployments providing a trusted worker. It identifies an absolute installation with `sync/.venv/bin/python` and the `dq_sync` Python package under `sync/`. Worker selection is explicit. A missing configured worker fails the operation. Unset it for native standalone refresh.

The worker handles refresh, repository synchronization and rebuild commands. For code replay, DQ passes the database path, tree root, complete list of relative paths and optional previous cursor to `python -m dq_sync.code` as JSON on stdin. Return a JSON object with a boolean `snapshot`, a `cursor` with `binding` and `seq`, an `upserts` object mapping paths to source text and a `removes` array. The first result must cover every file. Changes and the new cursor commit together.

For incremental document vectors, pass a JSON array to `dq-sql embed --projection`. Each plan names a `collection`, the verified `fts` cursor, the expected `previous` vector cursor or null, the new `cursor`, and `pages` containing page URLs. Each cursor has a string `binding` and integer `seq`. Null pages request a complete collection. An empty array acknowledges removals. Failed or stale plans leave the existing checkpoint intact. Run `dq-sql embed` when changing models.

Keep consistent backups of the database and journals together. Rehearse a restore with isolated data paths before upgrading a shared installation.
