"""Regression tests for grouped and ordinary project catalog closeout evidence."""
import unittest

from project_docs import phase_closure


class PhaseClosureTest(unittest.TestCase):
    def test_grouped_phase_requires_all_gate_reports_and_parity(self):
        decision = {
            'kind': 'gate', 'date': '2027-01-02',
            'evidence': 'reports/p6-parity.md', 'summary': 'Every named group passed.',
        }
        groups = {'files': {}, 'public-media': {}}
        files = {'path': 'reports/p6-files-gate.json', 'passed': True}
        media = {'path': 'reports/p6-public-media-gate.json', 'passed': True}
        self.assertIsNone(phase_closure(6, [files, media], groups=groups, parity_exists=True))
        with self.assertRaises(ValueError):
            phase_closure(6, [files], decision, groups, True)
        with self.assertRaises(ValueError):
            phase_closure(6, [files, {**media, 'passed': False}], decision, groups, True)
        with self.assertRaises(ValueError):
            phase_closure(6, [files, media], decision, groups, False)
        self.assertEqual(phase_closure(6, [files, media], decision, groups, True), decision)

    def test_primary_gate_and_maintainer_decision_are_preserved(self):
        gate = {'path': 'reports/p5-gate.json', 'passed': True}
        self.assertEqual(phase_closure(5, [gate])['kind'], 'gate')
        decision = {'kind': 'decision', 'date': '2026-11-12', 'evidence': 'docs/history.md', 'summary': 'Closed by decision.'}
        self.assertEqual(phase_closure(3, [], decision), decision)


if __name__ == '__main__':
    unittest.main()
