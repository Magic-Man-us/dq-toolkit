"""Exercise the optional public routing benchmark without provider calls."""

import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
import bench_doc_routes as bench  # noqa: E402


class RouteBenchmark(unittest.TestCase):
    """Keep labels and retrieval data out of classifier input."""

    def test_question_only(self) -> None:
        """Pass only reviewed questions and measure the full ranked list."""
        rows = bench.questions()
        self.assertEqual(len(rows), 48)
        prompts = []

        def route(question: str) -> str:
            prompts.append(question)
            return "validation"

        def call(name: str, **args: object) -> dict:
            self.assertEqual(name, "search_pydantic")
            self.assertEqual(args["scope"], "validation")
            hits = [{"url": "miss"}, {"url": rows[0]["sections"][0]}]
            return {"mode": "hybrid", "results": hits}

        report = bench.measure(call, rows[:1], route)
        self.assertEqual(prompts, [rows[0]["q"]])
        self.assertEqual((report["top1"], report["top5"]), (0, 1))

    def test_reject_changed_questions(self) -> None:
        """Reject fixture changes before a request can be sent."""
        with patch.object(Path, "read_bytes", return_value=b"changed"):
            with self.assertRaises(ValueError):
                bench.questions()
