"""Exercise the installed wheel alongside its native CLI on a disposable index."""

import json
from pathlib import Path
import subprocess
import sys
import unittest
from unittest.mock import patch

from pydantic import ValidationError

from dq_toolkit import sdk
from dq_toolkit.sdk import Kind, Mode, SearchError, SearchRequest, search


class SearchTests(unittest.TestCase):
    def test_public_api(self):
        expected = {
            "Kind",
            "Mode",
            "SearchError",
            "SearchHit",
            "SearchPage",
            "SearchRequest",
            "search",
        }
        self.assertCountEqual(sdk.__all__, expected)
        for name in expected:
            with self.subTest(name=name):
                self.assertTrue(getattr(sdk, name).__doc__)

    def test_matches_installed_command(self):
        request = SearchRequest(
            query="model_validate",
            kind=Kind.DOC,
            site="pydantic",
            mode=Mode.LEXICAL,
            limit=3,
        )
        page = search(request)
        output = subprocess.check_output(
            [
                Path(sys.executable).with_name("dq-sql"),
                "search",
                "--kind",
                "doc",
                "--site",
                "pydantic",
                "--mode",
                "lexical",
                "-k",
                "3",
                "--json",
                "--",
                request.query,
            ]
        )
        self.assertEqual(
            page.model_dump(mode="json", exclude={"note"}), json.loads(output)
        )
        self.assertEqual(len(page.results), 3)
        self.assertEqual(page.mode, Mode.LEXICAL)

    def test_query_is_positional(self):
        self.assertIsInstance(search(SearchRequest(query="--help")).results, list)

    def test_invalid_options(self):
        for options in (
            {"query": " "},
            {"site": "--full"},
            {"limit": 0},
            {"limit": 51},
            {"kind": "typo"},
        ):
            with self.subTest(options=options), self.assertRaises(ValidationError):
                SearchRequest(**{"query": "example", **options})

    @patch("dq_toolkit.sdk.subprocess.run")
    def test_reports_engine_failure(self, run):
        run.side_effect = subprocess.CalledProcessError(
            1, ["dq-sql"], stderr=b"index unavailable"
        )
        with self.assertRaisesRegex(SearchError, "index unavailable"):
            search(SearchRequest(query="example"))


if __name__ == "__main__":
    unittest.main()
