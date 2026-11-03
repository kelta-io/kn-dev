import io
import json
import unittest
import urllib.error
import urllib.parse
from email.message import Message

import candidate_actions as c
from distribution import Problem
from test_candidate_ci import COMMIT, LOG, REPO


class Opener:
    def __init__(self, missing=False):
        self.calls = []
        self.missing = missing
        self.run = {"id": 123, "run_attempt": 1, "run_number": 5, "path": ".github/workflows/ci.yml",
                    "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO},
                    "event": "push", "head_branch": "main", "head_sha": COMMIT,
                    "status": "completed", "conclusion": "success"}
        self.jobs = [{"id": i, "name": name, "status": "completed", "conclusion": "success"}
                     for i, name in enumerate(("ci / TypeScript", "ci / Browser", "ci / Quality Gate"), start=1)]

    def open(self, request, timeout):
        self.calls.append(request)
        if self.missing:
            raise urllib.error.HTTPError(request.full_url, 404, "not found", Message(), None)
        path = urllib.parse.urlsplit(request.full_url).path
        if path.endswith("/actions/runs"):
            value = {"workflow_runs": [self.run]}
        elif path.endswith("/jobs"):
            value = {"jobs": self.jobs}
        elif path.endswith("/logs"):
            return io.BytesIO(LOG.encode())
        else:
            raise AssertionError(path)
        return io.BytesIO(json.dumps(value).encode())


class ActionsTest(unittest.TestCase):
    def test_main_history_requires_candidate_as_current_main_merge_base(self):
        class Comparison:
            def __init__(self, status="ahead", base=COMMIT, merge_base=COMMIT):
                self.doc = {"status": status, "base_commit": {"sha": base},
                            "merge_base_commit": {"sha": merge_base}}

            def open(self, request, timeout):
                self_url = f"https://api.github.com/repos/{REPO}/compare/{COMMIT}...main"
                if request.full_url != self_url:
                    raise AssertionError(request.full_url)
                return io.BytesIO(json.dumps(self.doc).encode())

        for status in ("ahead", "identical"):
            proof = c.Actions(REPO, "test-token", opener=Comparison(status)).main_history(COMMIT)
            self.assertEqual(proof["merge_base"], COMMIT)
        for opener in (Comparison("behind"), Comparison("diverged"),
                       Comparison(base="c" * 40), Comparison(merge_base="c" * 40)):
            with self.assertRaisesRegex(Problem, "not reachable"):
                c.Actions(REPO, "test-token", opener=opener).main_history(COMMIT)

    def test_authoritative_run_jobs_and_actual_checkouts_produce_proof(self):
        opener = Opener()
        proof = c.Actions(REPO, "test-token", opener=opener).verify(COMMIT, {"ci / TypeScript", "ci / Browser"})
        self.assertEqual(proof["commit"], COMMIT)
        self.assertEqual(len(proof["jobs"]), 2)
        self.assertEqual(len(opener.calls), 4)
        self.assertTrue(all(request.get_header("Authorization") == "Bearer test-token" for request in opener.calls))
        query = urllib.parse.parse_qs(urllib.parse.urlsplit(opener.calls[0].full_url).query)
        self.assertEqual(query["event"], ["push"])
        self.assertEqual(query["head_sha"], [COMMIT])

    def test_an_unreadable_private_repo_fails_without_fabricated_proof(self):
        with self.assertRaisesRegex(Problem, "Actions-read access"):
            c.Actions(REPO, "test-token", opener=Opener(missing=True)).verify(COMMIT, {"ci / TypeScript"})

    def test_wrong_workflow_or_pr_run_is_not_source_verification(self):
        for key, value in (("path", ".github/workflows/docs.yml"), ("event", "pull_request"), ("head_branch", "feature")):
            opener = Opener()
            opener.run[key] = value
            with self.subTest(key=key), self.assertRaisesRegex(Problem, "no successful exact-commit"):
                c.Actions(REPO, "test-token", opener=opener).verify(COMMIT, {"ci / TypeScript"})
            self.assertEqual(len(opener.calls), 1)

    def test_skipped_tests_fail_even_when_the_run_summary_is_green(self):
        opener = Opener()
        opener.jobs[0]["conclusion"] = "skipped"
        with self.assertRaisesRegex(Problem, "successful ci / TypeScript"):
            c.Actions(REPO, "test-token", opener=opener).verify(COMMIT, {"ci / TypeScript"})

    def test_invalid_source_path_and_short_revision_fail_before_network(self):
        opener = Opener()
        client = c.Actions(REPO, "test-token", opener=opener)
        for commit, workflow in (("abc", ".github/workflows/ci.yml"), (COMMIT, "../../outside.yml")):
            with self.assertRaises(Problem):
                client.verify(commit, {"ci / TypeScript"}, workflow)
        self.assertEqual(opener.calls, [])


if __name__ == "__main__":
    unittest.main()
