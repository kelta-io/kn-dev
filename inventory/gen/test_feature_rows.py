from pathlib import Path
import tempfile
import unittest

from feature_rows import load, promote, resolve


class FeatureRowsTest(unittest.TestCase):
    def test_promote_preserves_legacy_and_updates_only_owned_row(self):
        with tempfile.TemporaryDirectory() as temp:
            base = Path(temp) / 'features.yaml'
            original = '- id: core.one\n  status: planned\n- id: core.two\n  status: complete\n'
            base.write_text(original)
            path = promote(base, 'core.one')
            self.assertEqual(load(base)[0]['status'], 'planned')
            path.write_text('id: core.one\nstatus: complete\n')
            (path.parent / 'core.three.yaml').write_text('id: core.three\nstatus: planned\n')
            self.assertEqual([row['id'] for row in load(base)], ['core.one', 'core.two', 'core.three'])
            self.assertEqual(load(base)[0]['status'], 'complete')
            self.assertEqual(base.read_text(), original)

    def test_legacy_duplicates_are_preserved_until_reconciled(self):
        original = '- id: core.one\n  status: planned\n- id: core.one\n  status: complete\n'
        self.assertEqual(len(resolve(original, {})), 2)
        with self.assertRaisesRegex(ValueError, 'duplicate legacy'):
            resolve(original, {'core.one': 'id: core.one\nstatus: complete\n'})
