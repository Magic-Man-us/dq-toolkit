"""Launch the bundled DQ commands with their original arguments and exit codes."""

import os
from pathlib import Path
import sys

_ROOT = Path(__file__).resolve().parent


def _exec(name: str) -> None:
    executable = _ROOT / "bin" / name
    os.execv(executable, [name, *sys.argv[1:]])


def sql() -> None:
    """Run dq-sql, using bundled docs for rebuilds outside a checkout."""
    if (
        sys.argv[1:2] == ["rebuild"]
        and not os.environ.get("DQ_DOCS_ROOT")
        and not os.environ.get("CLAUDE_PLUGIN_ROOT")
        and not Path("config/doc_sets.toml").is_file()
    ):
        os.environ["DQ_DOCS_ROOT"] = str(_ROOT)
    _exec("dq-sql")


def mcp() -> None:
    """Start the stdio MCP server."""
    _exec("dq-mcp")


def scan() -> None:
    """Run the repository scanner."""
    _exec("dq-scan")


def ingest() -> None:
    """Run the documentation ingestion tool."""
    _exec("dq-ingest")
