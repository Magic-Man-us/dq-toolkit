# /// script
# requires-python = ">=3.11"
# dependencies = ["jsonschema>=4.18,<5"]
# ///
"""Check the real MCP wire contracts. Run after cargo build with uv run --script."""

import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator

BIN = Path(os.environ.get("DQ_TEST_BIN_DIR", "target/debug")).resolve()
URL = "https://pydantic.dev/docs/ai/graph/intro/#widget"
CALLS: dict[str, dict[str, Any]] = {
    "search_index": {"query": "quince", "full": True},
    "search_pydantic": {"query": "Widget", "related": 1},
    "scan_pydantic": {"queries": ["Widget", "UnknownItem"], "mode": "fast"},
    "get_record": {"url": URL},
    "get_records": {"urls": [URL, URL], "max_chars": 3},
    "goto_definition": {"name": "quince"},
    "find_references": {"name": "quince", "limit": 1, "context": True},
    "explore_symbol": {"name": "quince"},
    "grep_source": {"pattern": "quince"},
    "ast_query": {"query": "(function_definition) @func", "lang": "python"},
    "list_repos": {},
    "list_sources": {},
    "inspect_schema": {},
}


class OutputContracts(unittest.TestCase):
    """Exercise both DQ profiles against disposable code and documentation."""

    def setUp(self) -> None:
        """Index a real Python file and one stale document without network access."""
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": str(self.root),
            "XDG_DATA_HOME": str(self.root),
            "DQ_SEARCH_MODE": "lexical",
        }
        repo = self.root / "example"
        repo.mkdir()
        (repo / "fruit.py").write_text(
            "def quince():\n    return 42\n\ndef caller():\n    return quince()\n"
        )
        subprocess.run(["git", "init", "-q", repo], env=self.env, check=True)
        subprocess.run(
            [BIN / "dq-sql", "index", "--repo", repo], env=self.env, check=True
        )
        with closing(sqlite3.connect(self.root / "dq/code.db")) as db, db:
            db.execute(
                "INSERT INTO sources(name,kind,record_count,meta) "
                "VALUES('pydantic','doc',1,?)",
                (json.dumps({"dq_freshness": {"status": "stale", "extra": 1}}),),
            )
            db.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url,"
                "kind,category,heading_level) VALUES('pydantic',"
                "'docs/ai/graph/intro','doc','Widget','Fruit tree',?,"
                "'doc','ai',1)",
                (URL,),
            )

    def invoke(
        self, calls: list[tuple[str, dict[str, Any]]], **options: str
    ) -> list[dict[str, Any]]:
        """List tools and invoke the batch in a single stdio session."""
        requests = [
            ("initialize", {"protocolVersion": "2025-06-18"}),
            ("tools/list", {}),
            *(("tools/call", {"name": n, "arguments": a}) for n, a in calls),
        ]
        lines = [
            json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=params))
            for i, (method, params) in enumerate(requests)
        ]
        output = subprocess.check_output(
            [BIN / "dq-mcp"],
            input="\n".join(lines) + "\n",
            text=True,
            cwd=self.root,
            timeout=30,
            env=self.env | options,
        )
        replies = [json.loads(line)["result"] for line in output.splitlines()]
        self.assertEqual(len(replies), len(requests))
        return replies[1:]

    def check_reply(
        self, schema: dict[str, Any], reply: dict[str, Any], *, empty: bool = False
    ) -> None:
        """Validate both representations and reject missing or mistyped rows."""
        self.assertFalse(reply["isError"], reply["content"])
        value = reply["structuredContent"]
        self.assertEqual(value, json.loads(reply["content"][0]["text"]))
        validator = Draft202012Validator(schema)
        validator.validate(value)
        key = "definitions" if "definitions" in value else "results"
        if empty:
            self.assertEqual(value[key], [])
            return
        self.assertTrue(value[key])
        self.assertFalse(validator.is_valid({}))
        self.assertFalse(validator.is_valid(value | {key: [{}]}))
        bad = dict.fromkeys(value[key][0], [])
        self.assertFalse(validator.is_valid(value | {key: [bad]}))

    def test_profiles(self) -> None:
        """Match nested outputs including omitted fields, warning notes and nulls."""
        for reader in (True, False):
            with self.subTest(reader=reader):
                options = {"DQ_MCP_PROFILE": "reader"} if reader else {}
                catalog, *responses, refs, miss, error = self.invoke(
                    [
                        *CALLS.items(),
                        ("find_references", {"name": "quince"}),
                        ("search_index", {"query": "NotIndexedAnywhere"}),
                        ("get_record", {}),
                    ],
                    **options,
                )
                schemas = {
                    t["name"]: t["outputSchema"]
                    for t in catalog["tools"]
                    if "outputSchema" in t
                }
                self.assertEqual(set(schemas), set(CALLS) | {"fetch_doc_page"})
                for schema in schemas.values():
                    Draft202012Validator.check_schema(schema)
                    self.assertEqual(schema["type"], "object")
                for name, reply in zip(CALLS, responses, strict=True):
                    with self.subTest(tool=name):
                        self.check_reply(schemas[name], reply)
                self.check_reply(schemas["find_references"], refs)
                self.assertNotIn("truncated", refs["structuredContent"])
                self.check_reply(schemas["search_index"], miss, empty=True)
                self.assertTrue(error["isError"])
                self.assertNotIn("structuredContent", error)

    def test_nested_fields(self) -> None:
        """Reject a malformed nested passage even with a valid outer envelope."""
        catalog, hit, branch = self.invoke(
            [
                ("search_pydantic", {"query": "Widget", "related": 1}),
                ("search_pydantic", {"query": "docs/ai/"}),
            ],
            DQ_MCP_PROFILE="reader",
        )
        tool = next(t for t in catalog["tools"] if t["name"] == "search_pydantic")
        validator = Draft202012Validator(tool["outputSchema"])
        validator.validate(branch["structuredContent"])
        data = hit["structuredContent"]
        validator.validate(data)
        data["results"][0]["passage"]["clipped"] = "false"
        self.assertFalse(validator.is_valid(data))

    def test_fetch_doc_page(self) -> None:
        """Use the standalone engine override to keep live HTTP out of CI."""
        engine = self.root / "fetch"
        page = {"results": [{"url": URL, "body": "Current text"}]}
        engine.write_text(f"#!/bin/sh\necho '{json.dumps(page)}'\n")
        engine.chmod(0o700)
        catalog, response = self.invoke(
            [("fetch_doc_page", {"url": URL})], DQ_DQ_SQL_BIN=str(engine)
        )
        fetch = next(t for t in catalog["tools"] if t["name"] == "fetch_doc_page")
        self.check_reply(fetch["outputSchema"], response)

        engine.write_text("#!/bin/sh\necho '[]'\n")
        _, error = self.invoke(
            [("fetch_doc_page", {"url": URL})], DQ_DQ_SQL_BIN=str(engine)
        )
        self.assertTrue(error["isError"])
        self.assertNotIn("structuredContent", error)


if __name__ == "__main__":
    unittest.main()
