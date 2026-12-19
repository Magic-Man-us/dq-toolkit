"""Install the release wheel outside the repository with a fresh DQ index."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from bench_mcp import ROOT, session

wheel = Path(sys.argv[1]).resolve(strict=True)
version = json.loads((ROOT / ".claude-plugin/plugin.json").read_text())["version"]
with tempfile.TemporaryDirectory() as scratch:
    home = Path(scratch)
    os.chdir(home)
    subprocess.run(["uv", "venv", "env"], check=True)
    binary = home / "env/bin"
    subprocess.run(
        ["uv", "pip", "install", "--no-index", "--python", binary / "python", wheel],
        check=True,
    )
    env = dict(
        os.environ,
        HOME=scratch,
        XDG_DATA_HOME=str(home / "data"),
        XDG_CACHE_HOME=str(home / "cache"),
    )
    for var in ("DQ_DQ_SQL_BIN", "DQ_DOCS_ROOT", "CLAUDE_PLUGIN_ROOT"):
        env.pop(var, None)
    for name in ("dq-sql", "dq-scan", "dq-ingest"):
        subprocess.run(
            [binary / name, "--help"], env=env, check=True, capture_output=True
        )
    subprocess.run([binary / "dq-sql", "rebuild"], env=env, check=True, timeout=240)
    init = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
    response = subprocess.check_output(
        [binary / "dq-mcp"],
        env=env,
        input=json.dumps(init) + "\n",
        text=True,
        timeout=20,
    )
    if json.loads(response)["result"]["serverInfo"]["version"] != version:
        raise RuntimeError("Installed MCP version does not match the plugin")
    with session(binary, env) as (call, _):
        sources = call("list_sources", kind="doc")["results"]
        if not any(row["repo"] == "pydantic" and row["symbols"] > 0 for row in sources):
            raise RuntimeError("Missing bundled Pydantic sources")
        hits = call(
            "search_index", query="model_validate", site="pydantic", mode="lexical"
        )["results"]
        if not hits or not hits[0]["url"].startswith("https://"):
            raise RuntimeError("No citation from the installed wheel")
    subprocess.run(
        [
            "uv",
            "pip",
            "install",
            "--python",
            binary / "python",
            f"dq-toolkit[sdk] @ {wheel.as_uri()}",
        ],
        check=True,
    )
    subprocess.run(
        [binary / "python", "-I", ROOT / "python/tests/test_sdk.py"],
        env=env,
        check=True,
    )
    print(f"Verified DQ {version} with {len(sources)} documentation sets")
