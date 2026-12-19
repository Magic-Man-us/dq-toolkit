"""Offline checks. Build with cargo build --release, then use unittest discovery in scripts/."""

from __future__ import annotations

import contextlib
import json
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import unittest

import bench_mcp as bench

BIN = Path(os.environ.get("DQ_TEST_BIN_DIR", bench.ROOT / "target/release"))


def fixture(home, label):
    home.mkdir(exist_ok=True)
    subprocess.run(
        [BIN / "dq-sql", "sources", "--json"],
        env=bench.environment(home),
        capture_output=True,
        check=True,
        timeout=30,
    )
    path = home / "dq/code.db"
    with contextlib.closing(sqlite3.connect(path)) as db, db:
        db.execute(
            "INSERT INTO sources(name,kind,indexed_at) VALUES('manual','doc',unixepoch())"
        )
        db.executemany(
            "INSERT INTO symbols(repo,path,lang,kind,signature,body,url,category) "
            "VALUES('manual','doc','doc','doc',?,?,?,'guide')",
            [
                (
                    f"Topic {i}",
                    f"needle {label} {i}",
                    f"https://example.org/{label}#{i}",
                )
                for i in range(4)
            ],
        )
    return path


class Metrics(unittest.TestCase):
    def test_page_matches_do_not_count_as_section_hits(self):
        items = [
            {"family": family, "relevant": ["guide"], "sections": ["guide#target"]}
            for family in ("ai", "ai", "graph")
        ]
        answers = {
            0: {"results": [{"url": "guide#other"}]},
            1: {"results": [{"url": "other"}, {"url": "guide#target"}]},
            2: {"results": []},
        }
        metrics = bench.relevance_metrics(items, answers)
        self.assertEqual(metrics["page_hits_at_k"], 2)
        self.assertEqual(metrics["section_hits_at_k"], 1)
        self.assertEqual(metrics["section_top1"], 0)
        self.assertEqual(metrics["section_top5"], 1 / 3)
        self.assertEqual(metrics["families"]["ai"]["section_top5"], 0.5)
        self.assertEqual(metrics["families"]["graph"]["section_top5"], 0)

    def test_quality_floor_and_release_target_are_distinct(self):
        report = dict(
            actual_modes={"hybrid": 18},
            first_search_mode="hybrid",
            n=18,
            rerank=False,
            top1=8 / 18,
            top5=15 / 18,
            distinct=dict(p50_ms=5),
            repeated=dict(p50_ms=0.2),
        )
        bench.check(report, "search_eval")
        with self.assertRaises(SystemExit):
            bench.check(report, "search_eval", goals=True)
        with self.assertRaises(SystemExit):
            bench.check(dict(report, top1=7 / 18), "search_eval")
        with self.assertRaises(SystemExit):
            bench.check(dict(report, actual_modes={"lexical": 18}), "search_eval")

    def test_ranks(self):
        rows = [{"url": "https://example.org/a"}, {"url": "https://example.org/b#ref"}]
        self.assertEqual(bench.rank(rows, ["https://example.org/b#other"]), 2)
        self.assertEqual(bench.rank(rows, ["https://example.org/missing"]), 0)
        self.assertEqual(bench.latency(range(1, 21)), {"p50_ms": 10.5, "p95_ms": 19})


@unittest.skipUnless(
    all((BIN / exe).is_file() for exe in ("dq-sql", "dq-mcp")),
    "build release binaries to run MCP integration checks",
)
class LiveSession(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.path = fixture(self.home, "original")
        self.env = bench.environment(self.home)
        self.assertNotIn("DQ_DQ_SQL_BIN", self.env)
        self.args = dict(query="needle", mode="lexical", limit=4, site="manual")
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.call, _ = stack.enter_context(bench.session(BIN, self.env))

    def search(self, **kwargs):
        return self.call("search_index", **self.args, **kwargs)["results"]

    def test_hierarchy_scopes_siblings_before_paging(self):
        with contextlib.closing(sqlite3.connect(self.path)) as db, db:
            db.executemany(
                "INSERT INTO symbols(repo,path,lang,kind,signature,body,url,category) "
                "VALUES(?,'doc','doc',?,'Sibling','Unrelated text',?,?)",
                [
                    ("manual", "doc", "https://example.org/original#next", "guide"),
                    ("manual", "doc", "https://example.org/original#hidden", "api"),
                    ("other", "doc", "https://example.org/original#other", "guide"),
                    ("manual", "code", "https://example.org/original#code", "guide"),
                    ("manual", "doc", "https://example.org/original2#wrong", "guide"),
                ],
            )
        args = dict(self.args, query="needle original", limit=10, hierarchical=True)
        baseline = self.call("search_index", **dict(args, hierarchical=False))
        self.assertEqual(baseline["total"], 4)
        self.assertEqual(
            self.call("search_index", **args), bench.cli_search(BIN, self.env, args)
        )
        filtered = dict(args, category="guide")
        reply = self.call("search_index", **filtered)
        self.assertEqual(reply["total"], 5)
        self.assertIn(
            "https://example.org/original#next", [h["url"] for h in reply["results"]]
        )
        for i, hit in enumerate(reply["results"]):
            part = self.call("search_index", **dict(filtered, offset=i, limit=1))
            self.assertEqual(part["results"], [hit])
        with self.assertRaises(RuntimeError):
            self.call("search_index", **dict(args, kind="code"))
        self.assertEqual(self.search(), self.search(hierarchical=True))
        scan = self.call(
            "scan_index", queries=[args["query"]] * 2, site="manual", hierarchical=True
        )
        self.assertEqual(scan["results"][0]["id"], reply["results"][0]["id"])
        self.assertEqual([row["hit"] for row in scan["checks"]], [0, 0])

    def test_live_edit_and_replacement(self):
        expected = bench.cli_search(BIN, self.env, self.args)
        self.assertEqual(self.call("search_index", **self.args), expected)
        fresh = dict(self.args, query="edited")
        self.assertEqual(self.call("search_index", **fresh)["results"], [])
        self.assertEqual(self.call("search_index", **self.args)["total"], 4)
        # Insert through the normal FTS triggers while the reader remains open.
        with contextlib.closing(sqlite3.connect(self.path)) as db, db:
            db.execute(
                "INSERT INTO symbols(repo,path,lang,kind,signature,body,url) "
                "VALUES('manual','doc','doc','doc','Edited','needle edited','https://example.org/new')"
            )
        self.assertEqual(self.call("search_index", **self.args)["total"], 5)
        self.assertIn(
            "edited", self.call("search_index", **fresh)["results"][0]["snippet"]
        )
        # Checkpoint before replacing a WAL database. A leftover WAL belongs to
        # the original file and must never be applied to the new snapshot.
        with contextlib.closing(sqlite3.connect(self.path)) as db:
            self.assertEqual(
                db.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone()[0], 0
            )
        # Install a closed snapshot with a new inode at the same XDG path.
        other = fixture(self.home / "next", "replacement")
        other.replace(self.path)
        replaced = self.search()
        self.assertEqual(len(replaced), 4)
        for row in replaced:
            self.assertIn("replacement", row["snippet"])

    def test_ranked_pages_scan_and_recovery(self):
        with contextlib.closing(sqlite3.connect(self.path)) as db, db:
            db.execute(
                "INSERT INTO symbols(repo,path,lang,kind,signature,body,url) "
                "VALUES('manual','doc','doc','doc','Reference','needle original four extra words for a longer section','https://example.org/api#needle')"
            )
        base = self.search()
        results = self.search(rerank=True)
        self.assertNotEqual(base[0]["id"], results[0]["id"])
        self.assertEqual(results[0]["signature"], "Reference")
        self.assertEqual(base, self.search())
        for i in range(4):
            req = dict(self.args, rerank=True, limit=1, offset=i)
            self.assertEqual(self.call("search_index", **req)["results"], [results[i]])
        scan = self.call(
            "scan_index",
            queries=["needle", "needle"],
            rerank=True,
            site="manual",
            max_bytes=1024,
        )
        self.assertEqual(scan["results"][0]["id"], results[0]["id"])
        self.assertEqual([x["hit"] for x in scan["checks"]], [0, 0])
        with self.assertRaises(RuntimeError):
            self.call("scan_index", queries=[])
        self.assertEqual(results, self.search(rerank=True))

    def test_uncheckpointed_replacement_fails_closed(self):
        self.search()
        with contextlib.closing(sqlite3.connect(self.path)) as db, db:
            db.execute("UPDATE sources SET indexed_at=0")
        self.search()
        fixture(self.home / "next", "replacement").replace(self.path)
        with self.assertRaisesRegex(RuntimeError, "WAL"):
            self.search()

    def test_feedback_changes_visible_in_open_session(self):
        task = "guide"
        base = self.search(task=task)
        self.assertEqual(self.search(task=task), base)
        row = base[2]
        rating = dict(
            id=row["id"], revision=row["revision"], usefulness=5, outcome="verified"
        )
        self.call("annotate_records", task=task, records=[rating])
        self.assertEqual(self.search(task=task)[0]["id"], row["id"])
        self.assertEqual(self.search(), base)
        rating.update(usefulness=1, outcome="unhelpful")
        subprocess.run(
            [BIN / "dq-sql", "annotate-records", "--json"],
            env=self.env,
            input=json.dumps(dict(task=task, records=[rating])),
            text=True,
            capture_output=True,
            check=True,
            timeout=30,
        )
        self.assertEqual(self.search(task=task)[-1]["id"], row["id"])
        self.assertEqual(self.search(task="other"), base)


if __name__ == "__main__":
    unittest.main()
