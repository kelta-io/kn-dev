"""T15 (spec ops/monorepo D11): the CODEOWNERS generator and its path check."""
from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import codeowners  # noqa: E402

FILES = ["kn/src/serve.rs", "kn-shell/package.json", "kn-shell/mfe/setup/package.json", "kn-identity/crates/a/src/lib.rs"]


class CodeownersTest(unittest.TestCase):
    def test_the_committed_file_is_generated(self):
        owners, entries = codeowners.parse(codeowners.SOURCE.read_text())
        self.assertEqual(codeowners.TARGET.read_text(), codeowners.generate(owners, entries))

    def test_the_ui_core_paths_are_owned(self):
        # Spec p2/46 R60: the two boundaries, the egress module and the web driver's host.
        _, entries = codeowners.parse(codeowners.SOURCE.read_text())
        paths = {entry["path"] for entry in entries}
        for path in ("/kn-ui-core/crates/kn-ui-core-ffi/", "/kn-ui-core/crates/kn-ui-core-wasm/",
                     "/kn-ui-core/crates/kn-ui-core/src/egress/", "/kn-sdk-web/packages/ui-core/src/host/"):
            with self.subTest(path=path):
                self.assertIn(path, paths)
                self.assertIn(f"{path} ", codeowners.TARGET.read_text())

    def test_always_paths_lead(self):
        text = codeowners.generate("@o", [{"path": "/x/", "spec": "s", "reason": "r"}])
        lines = [line for line in text.splitlines() if line and not line.startswith("#")]
        self.assertEqual(lines[:4], ["/.github/ @o", "/.github/CODEOWNERS @o", "/.github/security-paths.yaml @o", "/monorepo/ @o"])
        self.assertEqual(lines[-1], "/x/ @o")

    def test_matching(self):
        self.assertTrue(codeowners.matches("/kn/src/serve.rs", FILES))
        self.assertTrue(codeowners.matches("/kn-identity/", FILES))
        self.assertTrue(codeowners.matches("/kn-shell/mfe/*/package.json", FILES))
        self.assertTrue(codeowners.matches("package.json", FILES))
        self.assertFalse(codeowners.matches("/kn/src/gone.rs", FILES))
        self.assertFalse(codeowners.matches("/kn/src/serve.rs/", FILES))

    def test_format_errors(self):
        for bad in ('owners: "@o"\npaths:\n  - spec: x\n', 'owners: "@o"\npaths:\n  - path: /a\n    spec: x\n',
                    'paths:\n  - path: /a\n    spec: x\n    reason: y\n', 'owners: "@o"\npaths:\n  - path: a/b\n    spec: x\n    reason: y\n'):
            with self.subTest(bad=bad), self.assertRaises(codeowners.FormatError):
                codeowners.parse(bad)


if __name__ == "__main__":
    unittest.main()
