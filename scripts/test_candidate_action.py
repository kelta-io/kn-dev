"""Exercise the actual composite action caller guard before any credential use."""

import os
import subprocess
import unittest
from pathlib import Path

import yaml


class CallerTest(unittest.TestCase):
    def test_only_main_push_or_manual_dispatch_can_reach_verification(self):
        action = Path(__file__).resolve().parents[1] / ".github/actions/verify-candidate-source/action.yml"
        steps = yaml.safe_load(action.read_text())["runs"]["steps"]
        script = steps[0]["run"]
        for ref, event, allowed in (
            ("refs/heads/main", "push", True),
            ("refs/heads/main", "workflow_dispatch", True),
            ("refs/pull/1/merge", "pull_request", False),
            ("refs/heads/main", "pull_request_target", False),
            ("refs/heads/feature", "workflow_dispatch", False),
            ("refs/tags/v1.0", "push", False),
        ):
            with self.subTest(ref=ref, event=event):
                result = subprocess.run(["bash", "-c", script], capture_output=True, timeout=5,
                                        env={**os.environ, "CALLER_REF": ref, "CALLER_EVENT": event})
                self.assertEqual(result.returncode == 0, allowed)


if __name__ == "__main__":
    unittest.main()
