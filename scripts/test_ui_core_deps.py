"""Tests of scripts/ui_core_deps.py (kn-dev spec p2/46 R2), negative on purpose."""
from __future__ import annotations

import shutil
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ui_core_deps  # noqa: E402

CLEAN = """kn-ui-core v0.0.0 (/kn-dev/kn-ui-core/crates/kn-ui-core)
core-views v0.0.0 (/kn-dev/kn-core/crates/core-views)
serde_json v1.0.154
jiff v0.2.38
"""


class UiCoreDepsTest(unittest.TestCase):
    def test_tokio_in_the_cores_graph_fails(self):
        found = ui_core_deps.problems_in('kn-ui-core', CLEAN + 'tokio v1.50.0\nmio v1.1.0\n')
        self.assertEqual(found, [
            'kn-ui-core depends on mio (spec p2/46 R2)',
            'kn-ui-core depends on tokio (spec p2/46 R2)',
        ])

    def test_getrandom_in_the_wasm_graph_fails(self):
        trees = {'kn-chart': 'serde_json v1.0.154\n', 'kn-ui-core': CLEAN, 'kn-ui-core-wasm': CLEAN + 'getrandom v0.3.4\nopenssl-sys v0.9.1\n'}
        self.assertEqual(ui_core_deps.problems(trees.__getitem__), [
            'kn-ui-core-wasm depends on getrandom (spec p2/46 R2)',
            'kn-ui-core-wasm depends on openssl-sys (spec p2/46 R2)',
        ])

    def test_a_name_that_only_starts_like_one_passes(self):
        self.assertEqual(ui_core_deps.problems_in('kn-ui-core', CLEAN + 'ringbuf v0.4.0\nuuid-simd v0.8\n'), [])

    @unittest.skipUnless(shutil.which('cargo'), 'needs cargo')
    def test_current_tree_passes(self):
        self.assertEqual(ui_core_deps.problems(), [])


if __name__ == '__main__':
    unittest.main()
