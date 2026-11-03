import copy
import unittest

import candidate_ci as c
from distribution import Problem

COMMIT = "a" * 40
REPO = "kelta-io/kn-sdk-web"
LOG = f"2026-11-03T02:41:36.4503242Z [command]/usr/bin/git log -1 --format=%H\n2026-11-03T02:41:36.4539403Z {COMMIT}\n"


class CiProofTest(unittest.TestCase):
    def setUp(self):
        self.run = {"id": 123, "run_attempt": 1, "repository": {"full_name": REPO},
                    "head_repository": {"full_name": REPO}, "event": "push", "head_branch": "main",
                    "head_sha": COMMIT, "status": "completed", "conclusion": "success"}
        self.jobs = [{"id": i, "name": name, "status": "completed", "conclusion": "success"}
                     for i, name in enumerate(("ci / TypeScript", "ci / Browser", "ci / Quality Gate"), start=1)]
        self.logs = {1: LOG, 2: LOG}

    def verify(self):
        return c.verify(self.run, self.jobs, self.logs, REPO, COMMIT, {"ci / TypeScript", "ci / Browser"})

    def test_actual_main_push_runtime_checkouts_are_recorded(self):
        proof = self.verify()
        self.assertEqual(proof["runId"], 123)
        self.assertEqual({j["checkoutCommit"] for j in proof["jobs"]}, {COMMIT})

    def test_a_change_detector_or_browser_only_is_not_a_runtime_suite_proof(self):
        for jobs in ({"ci / Changes"}, {"ci / Browser"}, set()):
            with self.subTest(jobs=jobs), self.assertRaisesRegex(Problem, "runtime jobs"):
                c.verify(self.run, self.jobs, self.logs, REPO, COMMIT, jobs)

    def test_pr_head_green_is_not_a_main_push(self):
        self.run["event"] = "pull_request"
        with self.assertRaisesRegex(Problem, "main-push CI"):
            self.verify()

    def test_synthetic_merge_checkout_is_rejected(self):
        self.logs[1] = LOG.replace(COMMIT, "b" * 40)
        with self.assertRaisesRegex(Problem, "actual checkout"):
            self.verify()

    def test_missing_or_ambiguous_checkout_proof_is_rejected(self):
        for log in ("", LOG + LOG.replace(COMMIT, "b" * 40), LOG.splitlines()[0]):
            self.logs[1] = log
            with self.subTest(log=log), self.assertRaises(Problem):
                self.verify()

    def test_skipped_or_missing_runtime_job_is_rejected(self):
        self.jobs[0]["conclusion"] = "skipped"
        with self.assertRaisesRegex(Problem, "successful ci / TypeScript"):
            self.verify()
        self.jobs.pop(0)
        with self.assertRaises(Problem):
            self.verify()

    def test_other_repo_branch_source_or_failed_run_is_rejected(self):
        original = copy.deepcopy(self.run)
        for key, value in (("head_branch", "feature"), ("head_sha", "b" * 40), ("conclusion", "failure"), ("head_repository", {"full_name": "fork/project"})):
            self.run = {**original, key: value}
            with self.subTest(key=key), self.assertRaises(Problem):
                self.verify()

    def test_failed_pending_or_duplicate_jobs_are_rejected(self):
        original = copy.deepcopy(self.jobs)
        for key, value in (("conclusion", "cancelled"), ("status", "in_progress")):
            self.jobs = copy.deepcopy(original)
            self.jobs[0][key] = value
            with self.subTest(key=key), self.assertRaises(Problem):
                self.verify()
        self.jobs = original + [original[0]]
        with self.assertRaises(Problem):
            self.verify()


if __name__ == "__main__":
    unittest.main()
