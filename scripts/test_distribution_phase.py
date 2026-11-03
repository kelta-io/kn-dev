"""Phase-selected actual compose services retain strict legacy and candidate validation."""
from pathlib import Path
import tempfile
import unittest

import candidate_distribution as c
import distribution as d


class ComposePhaseTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / 'compose.yaml').write_text('services:\n  kn:\n    image: ${KN_IMAGE}\n')
        (self.root / 'compose.p2.yaml').write_text(
            'x-kn-phase: 2\nservices:\n  kn-notify:\n    image: ${KN_NOTIFY_IMAGE}\n'
            '  mailpit:\n    image: mailpit@sha256:' + 'a' * 64 + '\n')

    def test_historical_release_default_remains_phase_one(self):
        data = {'services': {'kn': {}}, 'infrastructure': {}}
        self.assertEqual(d.distribution_phase(data), 1)
        self.assertEqual(d.compose_problems(data, self.root), [])
        self.assertEqual(set(c.service_set(self.root, 1)), {'kn'})

    def test_source_candidate_requires_every_phase_two_service_and_infrastructure(self):
        data = {'mode': 'source-candidate', 'services': {'kn': {}}, 'infrastructure': {}}
        self.assertEqual(d.distribution_phase(data), 2)
        self.assertEqual(set(c.service_set(self.root)), {'kn', 'kn-notify'})
        errors = d.compose_problems(data, self.root)
        self.assertTrue(any('KN_NOTIFY_IMAGE' in error for error in errors))
        self.assertTrue(any('infrastructure.mailpit' in error for error in errors))
        data['services']['kn-notify'] = {}
        data['infrastructure']['mailpit'] = 'mailpit@sha256:' + 'a' * 64
        self.assertEqual(d.compose_problems(data, self.root), [])

    def test_explicit_phase_cannot_hide_missing_candidate_services(self):
        data = {'phase': 2, 'services': {'kn': {}}, 'infrastructure': {}}
        self.assertTrue(d.compose_problems(data, self.root))
        data['phase'] = 1
        self.assertEqual(d.compose_problems(data, self.root), [])

    def test_later_overlays_do_not_enter_earlier_candidate(self):
        (self.root / 'compose.p3.yaml').write_text('x-kn-phase: 3\nservices:\n  kn-jobs:\n    image: ${KN_JOBS_IMAGE}\n')
        self.assertNotIn('kn-jobs', c.service_set(self.root, 2))
        self.assertIn('kn-jobs', c.service_set(self.root, 3))

    def test_invalid_overlay_phase_fails_closed_even_for_legacy_selection(self):
        for value in ('true', '0', '-1', '"2"', 'null'):
            with self.subTest(value=value):
                (self.root / 'compose.p2.yaml').write_text(f'x-kn-phase: {value}\nservices: {{}}\n')
                with self.assertRaisesRegex(d.Problem, 'x-kn-phase'):
                    d.compose_services(self.root, 1)

    def test_invalid_selected_phase_is_rejected(self):
        for phase in (True, 0, -1, '2'):
            with self.subTest(phase=phase):
                with self.assertRaises(d.Problem):
                    d.distribution_phase({'phase': phase})
                with self.assertRaises(d.Problem):
                    d.compose_services(self.root, phase)
