"""Offline tests for the opt-in public benchmark."""

import json
import unittest
from unittest.mock import patch

import decisions_bench as bench


class BenchmarkTests(unittest.TestCase):
    def setUp(self):
        self.urls = ["https://example.com/a", "https://example.com/b"]
        self.item = {
            "site": "strands",
            "q": "sample question",
            "relevant": [self.urls[1]],
        }
        self.docs = {("strands", u): ("Section", "example" * 1000) for u in self.urls}
        self.payload = bench.request(self.item, self.urls, self.docs)

    @patch.dict("os.environ", {"OPENAI_API_KEY": "unused"})
    @patch.object(bench.http.client, "HTTPSConnection")
    def test_usage_counts_only_returned_token_fields(self, connection):
        response = connection.return_value.getresponse.return_value
        response.status = 200
        response.read.return_value = (
            b'{"answers":[],"usage":{"input_tokens":100,"output_tokens":0,"unused":1}}'
        )
        usage = {}
        bench.post(self.payload, usage)
        bench.post(self.payload, usage)
        self.assertEqual(
            usage,
            {
                "input_tokens": 200,
                "input_tokens_responses": 2,
                "output_tokens": 0,
                "output_tokens_responses": 2,
            },
        )

    def test_pinned_sources_only(self):
        with self.assertRaises(KeyError):
            bench.request(self.item, ["unknown"], self.docs)
        self.assertNotIn("example.com", json.dumps(self.payload))
        self.assertNotIn("relevant", json.dumps(self.payload))
        self.assertLess(len(json.dumps(self.payload)), 3000)

    @patch.object(bench, "post")
    def test_reordered_answers(self, post):
        post.return_value = (
            [
                {"type": "predicate", "name": "c1", "probability": 0.8},
                {"type": "predicate", "name": "c0", "probability": 0.2},
            ],
            None,
        )
        hits, error = bench.rerank(self.urls, self.payload)
        self.assertIsNone(error)
        self.assertEqual(bench.rank(self.item, self.urls), 2)
        self.assertEqual(bench.rank(self.item, hits), 1)
        self.assertEqual(bench.summary([0, 2], [0, 1])["mrr5"], 0.25)

    @patch.object(bench, "post")
    def test_fallback(self, post):
        candidate = {"type": "predicate", "name": "c0", "probability": 0.2}
        for response in [
            ([candidate, {"type": "refusal", "name": "c1"}], None),
            ([candidate, candidate], None),
            ([candidate], None),
            ([candidate, dict(candidate, name="c1", probability=1.1)], None),
            (None, "http_429"),
        ]:
            post.return_value = response
            hits, error = bench.rerank(self.urls, self.payload)
            self.assertEqual(hits, self.urls)
            self.assertTrue(error)
        post.side_effect = TimeoutError("private error")
        self.assertEqual(
            bench.rerank(self.urls, self.payload), (self.urls, "request_failed")
        )

    @patch.object(bench, "post", return_value=(None, "http_401"))
    def test_bad_credentials_stop_after_first_request(self, post):
        with (
            patch.dict(bench.os.environ, {"OPENAI_API_KEY": "fixture"}),
            patch(
                "sys.argv",
                ["bench", "--send", "--bin", "example", "--data-home", "/tmp/example"],
            ),
            patch.object(bench, "validate_home"),
            patch.object(
                bench, "fixtures", return_value=([self.item, self.item], self.docs)
            ),
            patch.object(bench, "search", return_value=self.urls),
            self.assertRaisesRegex(SystemExit, "http_401"),
        ):
            bench.main()
        self.assertEqual(post.call_count, 1)

    @patch.object(bench, "post")
    def test_dry_run(self, post):
        with (
            patch(
                "sys.argv", ["bench", "--bin", "example", "--data-home", "/tmp/example"]
            ),
            patch.object(bench, "validate_home"),
            patch.object(bench, "fixtures", return_value=([self.item], self.docs)),
            patch.object(bench, "search", return_value=self.urls),
            patch("builtins.print"),
        ):
            bench.main()
        post.assert_not_called()


if __name__ == "__main__":
    unittest.main()
