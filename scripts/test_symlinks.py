"""The symlink rule (spec ops/monorepo D6) on scratch trees."""
from __future__ import annotations

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import symlinks  # noqa: E402


def repo(files: dict[str, str], links: dict[str, str], listed: list[str]) -> Path:
    root = Path(tempfile.mkdtemp())
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    for path, body in files.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(body)
    for link, target in links.items():
        (root / link).parent.mkdir(parents=True, exist_ok=True)
        os.symlink(target, root / link)
    (root / "monorepo").mkdir(exist_ok=True)
    (root / "monorepo" / "symlinks.txt").write_text("\n".join(listed) + "\n")
    subprocess.run(["git", "-C", str(root), "add", "-A"], check=True)
    return root


class SymlinksTest(unittest.TestCase):
    def test_the_tree_follows_the_rule(self):
        self.assertEqual(symlinks.problems(symlinks.ROOT), [])

    def test_a_listed_inside_link_passes(self):
        root = repo({"p/a.json": "{}"}, {"c/a.json": "../p/a.json"}, ["c/a.json"])
        self.assertEqual(symlinks.problems(root), [])

    def test_violations(self):
        root = repo({"p/a.json": "{}", "p/d/x": ""}, {"c/a.json": "../p/a.json", "c/out": "../../etc", "p/d/l": "x", "c/d": "../p/d"},
                    ["c/out", "c/d", "p/d/l"])
        probs = "\n".join(symlinks.problems(root))
        self.assertIn("c/a.json: a symlink not listed", probs)
        self.assertIn("c/out: resolves outside the repo", probs)
        self.assertIn("c/d: its directory holds a symlink", probs)


if __name__ == "__main__":
    unittest.main()
