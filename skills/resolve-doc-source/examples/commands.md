# Command Examples

Runnable `dq-ingest` sequences. The method behind them is in
[references/resolution.md](../references/resolution.md) and
[references/quality-gates.md](../references/quality-gates.md).

## Find candidates for an arbitrary source

```bash
# repo URL from a registry
curl -s https://pypi.org/pypi/httpx/json        | jq -r '.info.project_urls, .info.home_page'
curl -s https://registry.npmjs.org/express      | jq -r '.repository.url'
curl -s https://crates.io/api/v1/crates/serde   | jq -r '.crate.repository'

# does the docs host publish an index?
curl -sL -o /dev/null -w '%{http_code}\n' https://www.python-httpx.org/llms.txt

# framework markers (probe raw, a prior only)
curl -sL -o /dev/null -w '%{http_code}\n' https://raw.githubusercontent.com/owner/repo/HEAD/book.toml
```

## Sample-ingest each candidate and read the audit

```bash
# candidate A: the llms.txt
dq-ingest url https://www.python-httpx.org/llms.txt \
  --site httpx --base-url https://www.python-httpx.org \
  --audit-json -o /tmp/httpx-url.jsonl

# candidate B: the git docs dir
dq-ingest git https://github.com/encode/httpx.git \
  --site httpx --base-url https://www.python-httpx.org --docs-path docs \
  --audit-json -o /tmp/httpx-git.jsonl
```

Compare the JSON: pick the candidate with the lowest bodyless/stub-ratio and highest coverage.

## Gate the winner, then load and ship

```bash
dq-ingest normalize data/httpx.jsonl -i
dq-ingest validate data/httpx.jsonl
dq-ingest quality data/httpx.jsonl --threshold 50 --fix
dq-sql rebuild
make deploy
```

## Re-ingest one set after editing its recipe

```bash
dq-ingest refresh --source httpx --force --print-changed
dq-sql rebuild
```
