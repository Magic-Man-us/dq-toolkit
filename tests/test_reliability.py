"""Offline black-box regression cases for DQ Toolkit.

With built dq-sql and dq-ingest on PATH, point DQ_EMBED_MODEL at an
existing local potion-base-8M snapshot and run this file with Python 3.11+.
Each test uses a separate disposable database. No checkout is modified.
"""

import json
import os
import sqlite3
import subprocess
import tempfile
import unittest
from contextlib import closing
from pathlib import Path
from urllib.parse import quote


class Reliability(unittest.TestCase):
    """Exercise only test-owned indexes and a local documentation source."""

    def setUp(self) -> None:
        """Build small independent input trees and an empty data directory."""
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / "cache/dq/repos").mkdir(parents=True)
        self.db = self.root / "state/dq/code.db"
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": str(self.root),
            "XDG_DATA_HOME": str(self.root / "state"),
            "XDG_CACHE_HOME": str(self.root / "cache"),
            "DQ_SEARCH_MODE": "lexical",
            "DQ_MAX_THREADS": "1",
            "DQ_EMBED_MODEL": str(self.root),
        }
        self.src = self.root / "inputs"
        self.src.mkdir()
        self.doc = self.src / "intro.md"
        self.doc.write_text(
            "# Guide\n\nThe new value is blue and present. "
            "This documented example has enough content to be indexed. "
            "The guide explains how to submit and retrieve a result.\n"
        )
        self.out = self.root / "data/guide.jsonl"
        self.out.parent.mkdir()
        self.manifest = self.root / "config/doc_sets.toml"
        self.manifest.parent.mkdir()
        self.manifest.write_text(
            '[[sets]]\nname="guide"\ndata_dir="data"\n'
            'jsonl_files=["guide.jsonl"]\n[[sets.ingest]]\n'
            f'kind="local"\nlocation="{self.src}"\n'
            'base_url="https://example.org/"\n'
            'output="guide.jsonl"\ncadence_days=0\n'
        )
        self.repo = self.root / "work/example"
        self.repo.mkdir(parents=True)
        (self.repo / "main.py").write_text("def quince():\n    return 42\n")
        self.call("git", "init", "-q", self.repo)

    def call(
        self, *args: str | Path, check: bool = True
    ) -> subprocess.CompletedProcess[str]:
        """Run only the requested CLI against this test's XDG directories."""
        result = subprocess.run(
            args,
            env=self.env,
            cwd=self.root,
            capture_output=True,
            timeout=60,
            text=True,
        )
        if check and result.returncode:
            self.fail(result.stderr or result.stdout)
        return result

    def sources(self, kind: str) -> list[dict[str, object]]:
        """List matching registered sources and their symbol counts."""
        raw = self.call("dq-sql", "sources", "--kind", kind, "--json")
        return json.loads(raw.stdout)["results"]

    def seed_docs(self) -> None:
        """Set up one small test corpus."""
        self.call("dq-ingest", "refresh")
        self.assertTrue(self.out.is_file())
        self.call("dq-sql", "rebuild")
        self.assertEqual(self.sources("doc")[0]["symbols"], 1)

    def test_changed_length_control(self) -> None:
        """A length-changing edit should reach the generated file."""
        self.seed_docs()
        self.doc.write_text(self.doc.read_text().replace("blue", "orange"))
        self.call("dq-ingest", "refresh")
        self.assertIn("orange", self.out.read_text())

    def test_invalid_json_control(self) -> None:
        """Malformed JSON should roll back the docs transaction."""
        self.seed_docs()
        before = self.sources("doc")
        self.out.write_text("{")
        result = self.call("dq-sql", "rebuild", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.sources("doc"), before)

    def snapshot_tree(self, digest: str, repo: str = "sample") -> Path:
        """Create a source tree independent of the working copy."""
        trees = self.root / "trees"
        self.env["DQ_SNAPSHOT_ROOT"] = str(trees)
        tree = trees / (digest * 64) / repo
        tree.mkdir(parents=True)
        (tree / "main.js").write_text("function orchard() { return 42; }\n")
        (tree / "code.py").write_text("class A:\n    def run(self): pass\n")
        return tree

    def test_snapshot_ownership(self) -> None:
        """A failed replacement and stale retirement preserve the last tree."""
        old = self.snapshot_tree("a")
        new = self.snapshot_tree("b")
        cmd = ("dq-sql", "index")
        self.call(*cmd, "--snapshot", old, "--revision", "1" * 40)
        before = self.sources("code")
        self.assertGreaterEqual(before[0]["symbols"], 3)
        (new / "code.py").write_bytes(b"\xff")
        for args in (
            ("--snapshot", new, "--revision", "2" * 40),
            ("--snapshot", old, "--revision", "invalid"),
            ("--retire-snapshot", new),
            ("--repo", old),
            ("--init-snapshot-stage",),
        ):
            self.assertNotEqual(
                self.call(*cmd, *args, check=False).returncode, 0
            )
            self.assertEqual(self.sources("code"), before)
        self.call(*cmd, "--retire-snapshot", old)
        self.assertFalse(self.sources("code"))

    def test_snapshot_batch(self) -> None:
        """Publish a complete batch only against its original catalog."""
        self.seed_docs()
        self.call("dq-sql", "index", "--repo", self.repo)
        docs = self.sources("doc")
        code = self.sources("code")
        tree = self.snapshot_tree("c")
        stage = self.root / "stage"
        original = self.env["XDG_DATA_HOME"]
        self.env["XDG_DATA_HOME"] = str(stage)
        self.call("dq-sql", "index", "--init-snapshot-stage")
        batch = stage / "dq/code.db"
        with closing(sqlite3.connect(batch)) as db, db:
            db.execute("ATTACH DATABASE ? AS live", (str(self.db),))
            db.execute("INSERT INTO sources SELECT * FROM live.sources")
        self.call(
            "dq-sql", "index", "--snapshot", tree, "--revision", "3" * 40
        )
        self.env["XDG_DATA_HOME"] = original
        with closing(sqlite3.connect(batch)) as db, db:
            db.execute("ATTACH DATABASE ? AS live", (str(self.db),))
            db.executescript(
                "CREATE TABLE baseline AS SELECT * FROM live.sources;"
                "CREATE TABLE replacements(name TEXT PRIMARY KEY);"
                "CREATE TABLE retirements(name TEXT PRIMARY KEY);"
                "INSERT INTO replacements VALUES ('sample');"
                "UPDATE sources SET record_count=999 WHERE name='sample';"
            )
        publish = ("dq-sql", "index", "--publish-snapshots", batch)
        self.assertNotEqual(self.call(*publish, check=False).returncode, 0)
        self.assertEqual(self.sources("code"), code)
        with closing(sqlite3.connect(batch)) as db, db:
            db.execute(
                "UPDATE sources SET record_count="
                "(SELECT count(*) FROM symbols WHERE repo='sample') "
                "WHERE name='sample'"
            )
        self.call(*publish)
        self.assertNotEqual(self.call(*publish, check=False).returncode, 0)
        self.assertEqual(self.sources("doc"), docs)
        self.assertEqual(len(self.sources("code")), 2)
        with closing(sqlite3.connect(self.db)) as db:
            self.assertEqual(
                db.execute(
                    "SELECT count(*) FROM edges e "
                    "JOIN symbols a ON a.id=e.src "
                    "JOIN symbols b ON b.id=e.dst_id "
                    "WHERE a.repo='sample' AND b.repo='sample'"
                ).fetchone(),
                (1,),
            )
            self.assertEqual(
                db.execute(
                    "SELECT count(*) FROM symbols_fts "
                    "WHERE symbols_fts MATCH 'orchard'"
                ).fetchone(),
                (1,),
            )

    def test_worker_unavailable(self) -> None:
        """A missing configured worker must stop indexing."""
        self.env["DQ_SYNC_ROOT"] = str(self.root / "missing")
        result = self.call("dq-sql", "index", "--repo", self.repo, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("DQ_SYNC_ROOT", result.stderr)
        self.assertFalse(self.sources("code"))

    def test_mcp_reader(self) -> None:
        """Read scoped sections and freshness without feedback writes."""
        self.call("dq-sql", "index", "--repo", self.repo)
        url = "https://pydantic.dev/docs/ai/graph/intro/#widget"
        with closing(sqlite3.connect(self.db)) as db, db:
            db.execute(
                "INSERT INTO sources(name,kind,record_count,meta) "
                "VALUES('pydantic','doc',1,?)",
                (json.dumps({"dq_freshness": {"status": "stale"}}),),
            )
            db.execute(
                "INSERT INTO symbols(repo,path,lang,signature,body,url,"
                "kind,category,heading_level) VALUES('pydantic',"
                "'docs/ai/graph/intro','doc','Widget','Fruit tree',?,"
                "'doc','ai',1)",
                (url,),
            )

        self.env["DQ_MCP_PROFILE"] = "reader"
        self.env["DQ_DQ_SQL_BIN"] = str(self.root / "missing")

        def tool(name: str, **args: object) -> tuple[str, dict]:
            return "tools/call", {"name": name, "arguments": args}

        def resource(route: str) -> tuple[str, dict]:
            return "resources/read", {"uri": "dq://index/" + route}

        requests = [
            ("initialize", {}),
            ("tools/list", {}),
            tool("search_pydantic", query="Widget", scope="graph"),
            tool("scan_pydantic", queries=["Widget", "Widget"]),
            tool("annotate_records"),
            resource("docs"),
            resource("code"),
            resource("pydantic"),
            resource("pydantic/Widget"),
            resource("definition/quince"),
            resource("docs/pydantic/Fruit"),
            resource("record/" + quote(url, safe="")),
        ]
        lines = [
            json.dumps(dict(jsonrpc="2.0", id=i, method=method, params=params))
            for i, (method, params) in enumerate(requests)
        ]
        output = subprocess.run(
            ["dq-mcp"],
            input="\n".join(lines) + "\n",
            capture_output=True,
            check=True,
            text=True,
            env=self.env,
            cwd=self.root,
            timeout=20,
        )
        replies = [json.loads(s)["result"] for s in output.stdout.splitlines()]
        self.assertEqual(len(replies), len(requests))
        self.assertIn("resources", replies[0]["capabilities"])
        names = {t["name"] for t in replies[1]["tools"]}
        self.assertEqual(len(names), 14)
        self.assertNotIn("annotate_records", names)
        lookup = json.loads(replies[2]["content"][0]["text"])
        self.assertEqual(lookup["results"][0]["url"], url)
        self.assertIn("stale", lookup["note"])
        scan = json.loads(replies[3]["content"][0]["text"])
        self.assertEqual([c["hit"] for c in scan["checks"]], [0, 0])
        self.assertTrue(replies[4]["isError"])
        docs, code, tree, hit, symbol, search, record = [
            json.loads(reply["contents"][0]["text"]) for reply in replies[5:]
        ]
        self.assertEqual(docs["results"][0]["freshness"]["status"], "stale")
        self.assertEqual(code["results"][0]["repo"], "example")
        self.assertIn("branches", tree)
        self.assertEqual(hit["results"][0]["url"], url)
        self.assertEqual(symbol["results"][0]["name"], "quince")
        self.assertIn("resource_uri", search["results"][0])
        self.assertEqual(record["results"][0]["body"], "Fruit tree")
        self.assertFalse(self.db.with_name("feedback.db").exists())

    def test_locked_index(self) -> None:
        """A temporary lock should preserve the index inode and contents."""
        self.call("dq-sql", "index", "--repo", self.repo)
        old = self.db.stat().st_ino
        conn = sqlite3.connect(self.db)
        try:
            conn.execute("PRAGMA locking_mode=EXCLUSIVE")
            conn.execute("BEGIN EXCLUSIVE")
            result = self.call("dq-sql", "sources", check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(
                self.db.stat().st_ino, old, result.stderr + result.stdout
            )
        finally:
            conn.close()
        self.assertTrue(self.sources("code"))

    def test_absent_root(self) -> None:
        """An absent cache root is not evidence of a deleted repository."""
        self.call("dq-sql", "index", "--root", self.repo.parent)
        before = self.sources("code")
        self.assertTrue(before)
        result = self.call(
            "dq-sql", "index", "--root", self.root / "absent", check=False
        )
        self.assertEqual(self.sources("code"), before, result.stderr)

    def test_unrelated_cache_root(self) -> None:
        """A successful scan must only prune its own cache."""
        self.call(
            "git",
            "-C",
            self.repo,
            "-c",
            "user.name=DQ",
            "-c",
            "user.email=dq@example.org",
            "commit",
            "-qm",
            "initial",
            "--allow-empty",
        )
        self.call("dq-sql", "index", "--root", self.repo.parent)
        before = self.sources("code")
        self.assertTrue(before)
        self.call("dq-sql", "index", "--root", self.root / "cache/dq/repos")
        self.assertEqual(self.sources("code"), before)

    def test_docs_only(self) -> None:
        """The docs hook must leave even a populated clone cache alone."""
        self.repo.rename(self.root / "cache/dq/repos/example")
        self.call("dq-ingest", "refresh")
        self.call("dq-sql", "rebuild", "--docs-only")
        self.assertTrue(self.sources("doc"))
        self.assertFalse(self.sources("code"))

    def test_working_tree_survives_doc_rebuild(self) -> None:
        """Loading documentation must preserve an independent working tree."""
        self.call("dq-sql", "index", "--repo", self.repo)
        before = self.sources("code")
        self.seed_docs()
        self.assertEqual(self.sources("code"), before)

    def test_named_collision(self) -> None:
        """Code must not overwrite docs with the same name."""
        self.seed_docs()
        self.repo = self.repo.rename(self.repo.with_name("guide"))
        self.call("dq-sql", "index", "--repo", self.repo, check=False)
        self.assertTrue(self.sources("doc"))

    def test_missing_doc_file(self) -> None:
        """Preserve the last good corpus on a missing input."""
        self.seed_docs()
        old = self.sources("doc")
        self.out.rename(self.out.with_suffix(".bak"))
        result = self.call("dq-sql", "rebuild", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.sources("doc"), old, result.stderr)

    def test_same_length_refresh(self) -> None:
        """Equal-length edits must invalidate a local recipe."""
        self.seed_docs()
        self.doc.write_text(self.doc.read_text().replace("blue", "pink"))
        result = self.call("dq-ingest", "refresh")
        self.assertIn("pink", self.out.read_text(), result.stderr)

    def test_help_is_read_only(self) -> None:
        """Requesting help must not execute the refresh recipe."""
        result = self.call("dq-ingest", "refresh", "--help", check=False)
        self.assertFalse(self.out.exists(), result.stderr)

    def test_invalid_flag_does_not_refresh(self) -> None:
        """A typo or incomplete filter must not refresh all sources."""
        for flag in ("--soucre", "--source", "--docs-root"):
            result = self.call("dq-ingest", "refresh", flag, check=False)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse(self.out.exists())

    def test_refresh_recreates_output(self) -> None:
        """Restore missing output even if the recipe is still fresh."""
        self.manifest.write_text(
            self.manifest.read_text().replace(
                "cadence_days=0", "cadence_days=30"
            )
        )
        self.seed_docs()
        self.out.rename(self.out.with_suffix(".bak"))
        self.call("dq-ingest", "refresh")
        self.assertTrue(self.out.is_file())

    def test_first_ingest(self) -> None:
        """An optional first load must become mandatory after ingestion."""
        self.manifest.write_text(
            self.manifest.read_text().replace(
                "[[sets.ingest]]",
                "optional_until_ingested=true\n[[sets.ingest]]",
            )
        )
        self.call("dq-sql", "rebuild", "--docs-only")
        self.assertFalse(self.sources("doc"))
        self.seed_docs()
        old = self.sources("doc")
        self.out.rename(self.out.with_suffix(".bak"))
        result = self.call("dq-sql", "rebuild", "--docs-only", check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.sources("doc"), old)

    def test_worktree_name_conflict(self) -> None:
        """Protect working trees with identical basenames."""
        self.call("dq-sql", "index", "--repo", self.repo)
        twin = self.root / "other/example"
        twin.mkdir(parents=True)
        self.call("git", "init", "-q", twin)
        result = self.call("dq-sql", "index", "--repo", twin, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.sources("code")[0]["symbols"], 1)

    def test_legacy_import(self) -> None:
        """Old dumps lacked document source rows and symbol IDs."""
        self.seed_docs()
        before = self.sources("doc")
        self.call("dq-sql", "export", "--out", "new.dump")
        lines = (self.root / "new.dump").read_text().splitlines()
        row = next(r for r in map(json.loads, lines) if r["type"] == "symbol")
        for field in (
            "kind",
            "id",
            "origin",
            "container",
            "symbol_kind",
            "meta",
        ):
            row.pop(field)
        (self.root / "old.dump").write_text(json.dumps(row))
        self.env["XDG_DATA_HOME"] = str(self.root / "other")
        self.call("dq-sql", "import", "old.dump")
        self.assertEqual(self.sources("doc"), before)

    def test_headerless_collision_rolls_back(self) -> None:
        """Protect an existing source even if a dump omits its header."""
        self.seed_docs()
        row = dict(type="ref", path="f", name="symbol", line=1, col=1)
        dump = self.root / "refs.dump"
        dump.write_text(
            json.dumps(dict(row, repo="first"))
            + "\n"
            + json.dumps(dict(row, repo="guide"))
        )
        result = self.call("dq-sql", "import", dump, check=False)
        self.assertNotEqual(result.returncode, 0)
        with sqlite3.connect(self.db) as db:
            self.assertEqual(
                db.execute("SELECT count(*) FROM refs").fetchone()[0], 0
            )
        self.assertEqual(self.sources("doc")[0]["symbols"], 1)

    def test_export_roundtrip(self) -> None:
        """A clean import must preserve the documentation registry."""
        self.seed_docs()
        before = self.sources("doc")
        self.call("dq-sql", "export", "--out", "guide.dump")
        self.env["XDG_DATA_HOME"] = str(self.root / "other")
        result = self.call("dq-sql", "import", "guide.dump")
        self.assertIn("1 symbols", result.stderr)
        self.assertEqual(self.sources("doc"), before)

    def test_distinct_containers(self) -> None:
        """A class must own the methods defined in its own file."""
        for file, method in [("a.py", "save"), ("b.py", "load")]:
            (self.repo / file).write_text(
                f"class Widget:\n    def {method}(self): pass\n"
            )
        self.call("dq-sql", "index", "--repo", self.repo)
        conn = sqlite3.connect(self.db)
        try:
            edges = conn.execute(
                "SELECT a.path,b.path FROM edges e "
                "JOIN symbols a ON a.id=e.src "
                "JOIN symbols b ON b.id=e.dst_id WHERE e.kind='contains'"
            ).fetchall()
        finally:
            conn.close()
        self.assertEqual(sorted(edges), [("a.py", "a.py"), ("b.py", "b.py")])
        self.call("dq-sql", "export", "--out", "graph.dump")
        self.env["XDG_DATA_HOME"] = str(self.root / "other")
        self.seed_docs()
        self.call("dq-sql", "import", "graph.dump")
        conn = sqlite3.connect(self.root / "other/dq/code.db")
        try:
            restored = conn.execute(
                "SELECT a.path,b.path FROM edges e JOIN symbols a "
                "ON a.id=e.src JOIN symbols b ON b.id=e.dst_id "
                "WHERE e.kind='contains' AND b.container='Widget'"
            ).fetchall()
        finally:
            conn.close()
        self.assertEqual(sorted(restored), sorted(edges))

    def vectors(self, rows: list[tuple[str, str, str]]) -> Path:
        """Build a small vector index with the specified local snapshot."""
        model = Path(os.environ.get("DQ_EMBED_MODEL", "")).resolve()
        if not (model / "model.safetensors").is_file():
            self.skipTest("Set DQ_EMBED_MODEL to the local snapshot path")
        self.env["DQ_EMBED_MODEL"] = str(model)
        with self.out.open("w") as f:
            for i, (title, body, category) in enumerate(rows):
                row = dict(
                    title=title,
                    anchor=str(i),
                    heading_level=1,
                    md_text=body,
                    url=f"https://example.org/howto#{i}",
                    page="guide",
                    source_site="guide",
                    category=category,
                )
                print(json.dumps(row), file=f)
        status = self.call("dq-sql", "rebuild")
        self.assertNotIn("vectors skipped", status.stderr)
        return model

    def search(self, text: str, *args: str) -> dict:
        """Ensure this is vector retrieval rather than lexical fallback."""
        response = self.call(
            "dq-sql",
            "search",
            text,
            "--mode",
            "vector",
            "--json",
            "--site",
            "guide",
            "-k",
            "1",
            *args,
        )
        page = json.loads(response.stdout)
        self.assertEqual(page["mode"], "vector")
        return page

    def test_filtered_vector_search(self) -> None:
        """A restricted top-one search should find the only eligible row."""
        self.vectors(
            [("apple", "apple fruit", "food")] * 59
            + [("grape", "grape vine", "plants")]
        )
        self.assertEqual(
            self.search("grape", "--category", "plants")["total"], 1
        )
        self.assertEqual(
            self.search("apple", "--category", "plants")["total"], 1
        )

    def test_filtered_hybrid_search(self) -> None:
        """The dense side should reach a category with no lexical match."""
        self.vectors(
            [("apple", "apple fruit", "food")] * 59
            + [("grape", "grape vine", "plants")]
        )
        result = self.call(
            "dq-sql",
            "search",
            "apple",
            "--mode",
            "hybrid",
            "--json",
            "--category",
            "plants",
            "--site",
            "guide",
        )
        self.assertEqual(
            json.loads(result.stdout)["results"][0]["signature"], "grape"
        )

    def test_vector_total(self) -> None:
        """Total count cannot exclude a row available on a later page."""
        self.vectors([("apple", "apple fruit", "food")] * 60)
        first = self.search("apple")
        later = self.search("apple", "--offset", "50")
        self.assertTrue(later["results"])
        self.assertNotEqual(first["results"], later["results"])
        self.assertEqual(first["total"], 60)
        self.assertEqual(first["total"], later["total"])

    def test_deep_vector_page(self) -> None:
        """Every counted row must remain reachable beyond vec0's KNN cap."""
        self.vectors([("apple", "apple fruit", "food")] * 4100)
        page = self.search("apple", "--offset", "4099")
        self.assertEqual(page["total"], 4100)
        self.assertEqual(len(page["results"]), 1)
        self.assertFalse(self.search("apple", "--offset", "4100")["results"])

    def test_embedding_model_change(self) -> None:
        """Changing the embedding config should agree with a clean rebuild."""
        model = self.vectors(
            [
                ("apple", "grape " * 40, "food"),
                ("grape", "apple " * 40, "food"),
            ]
        )
        other = self.root / "short-model"
        other.mkdir()
        for name in ["tokenizer.json", "model.safetensors"]:
            (other / name).symlink_to(model / name)
        config = json.loads((model / "config.json").read_text())
        config["max_length"] = 1
        (other / "config.json").write_text(json.dumps(config))
        self.env["DQ_EMBED_MODEL"] = str(other)
        response = self.call(
            "dq-sql", "search", "apple", "--mode", "vector", "--json"
        )
        self.assertEqual(json.loads(response.stdout)["mode"], "lexical")
        result = self.call("dq-sql", "embed")
        actual = self.search("apple")["results"][0]["signature"]
        self.call("dq-sql", "rebuild")
        expected = self.search("apple")["results"][0]["signature"]
        self.assertEqual(actual, expected, result.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
