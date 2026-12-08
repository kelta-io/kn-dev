"""Phase-selected compose services, stack files and the history form's phase default."""
from pathlib import Path
import contextlib
import io
from unittest.mock import patch
import tempfile
import unittest

import distribution as d


class ComposePhaseTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / "compose" / "overlays").mkdir(parents=True)
        for name in ('compose/overlays/test.yaml', 'compose/overlays/gate.yaml', 'compose.split.yaml', 'compose/overlays/split.test.yaml', 'compose/overlays/split.gate.yaml'):
            (self.root / name).write_text('services: {}\n')
        for name in ('compose/overlays/split.p2.yaml', 'compose/overlays/p2.gate.yaml'):
            (self.root / name).write_text('x-kn-phase: 2\nservices: {}\n')
        (self.root / 'compose.yaml').write_text('services:\n  kn:\n    image: ${KN_IMAGE}\n')
        (self.root / 'compose/overlays/p2.yaml').write_text(
            'x-kn-phase: 2\nservices:\n  kn-notify:\n    image: ${KN_NOTIFY_IMAGE}\n'
            '  mailpit:\n    image: mailpit@sha256:' + 'a' * 64 + '\n')

    def test_historical_release_default_remains_phase_one(self):
        data = {'services': {'kn': {}}, 'infrastructure': {}}
        self.assertEqual(d.distribution_phase(data), 1)
        self.assertEqual(d.compose_problems(data, self.root), [])
        self.assertEqual(d.platform_service_names(self.root, 1), ['kn'])

    def test_phase_two_requires_every_phase_two_image_and_infrastructure(self):
        data = {'phase': 2, 'services': {'kn': {}}, 'infrastructure': {}}
        self.assertEqual(d.platform_service_names(self.root, 2), ['kn', 'kn-notify'])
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

    def test_a_later_phase_overrides_an_earlier_image_only_in_that_phase(self):
        (self.root / 'compose.yaml').write_text('services:\n  store:\n    image: stock@sha256:' + 'b' * 64 + '\n')
        (self.root / 'compose/overlays/p2.yaml').write_text(
            'x-kn-phase: 2\nservices:\n  store:\n    image: clock@sha256:' + 'c' * 64 + '\n')
        first, problems = d.compose_infrastructure(self.root, 1)
        self.assertEqual((first['store'], problems), ('stock@sha256:' + 'b' * 64, []))
        second, problems = d.compose_infrastructure(self.root, 2)
        self.assertEqual((second['store'], problems), ('clock@sha256:' + 'c' * 64, []))

    def test_two_files_of_one_phase_still_conflict(self):
        (self.root / 'compose.yaml').write_text('services:\n  store:\n    image: stock@sha256:' + 'b' * 64 + '\n')
        (self.root / 'compose.split.yaml').write_text('services:\n  store:\n    image: other@sha256:' + 'c' * 64 + '\n')
        _, problems = d.compose_infrastructure(self.root, 1)
        self.assertTrue(any('store' in problem for problem in problems))

    def test_later_overlays_do_not_enter_an_earlier_phase(self):
        (self.root / 'compose/overlays/p3.yaml').write_text('x-kn-phase: 3\nservices:\n  kn-jobs:\n    image: ${KN_JOBS_IMAGE}\n')
        self.assertNotIn('kn-jobs', d.platform_service_names(self.root, 2))
        self.assertIn('kn-jobs', d.platform_service_names(self.root, 3))

    def test_invalid_overlay_phase_fails_closed_even_for_legacy_selection(self):
        for value in ('true', '0', '-1', '"2"', 'null'):
            with self.subTest(value=value):
                (self.root / 'compose/overlays/p2.yaml').write_text(f'x-kn-phase: {value}\nservices: {{}}\n')
                with self.assertRaisesRegex(d.Problem, 'x-kn-phase'):
                    d.compose_services(self.root, 1)

    def test_invalid_selected_phase_is_rejected(self):
        for phase in (True, 0, -1, '2'):
            with self.subTest(phase=phase):
                with self.assertRaises(d.Problem):
                    d.distribution_phase({'phase': phase})
                with self.assertRaises(d.Problem):
                    d.compose_services(self.root, phase)

    def test_gate_overlay_order_is_explicit_for_both_topologies(self):
        self.assertEqual(d.gate_stack_files(self.root, 'all-in-one', 1),
                         ['compose.yaml', 'compose/overlays/test.yaml', 'compose/overlays/gate.yaml'])
        self.assertEqual(d.gate_stack_files(self.root, 'all-in-one', 2)[3:],
                         ['compose/overlays/p2.yaml', 'compose/overlays/p2.gate.yaml'])
        self.assertEqual(d.gate_stack_files(self.root, 'split', 2)[3:],
                         ['compose/overlays/p2.yaml', 'compose/overlays/split.p2.yaml', 'compose/overlays/p2.gate.yaml'])

    def test_a_gate_phase_runs_on_its_own_or_a_later_distribution_never_an_earlier_one(self):
        d.check_gate_phase(4, 4)
        d.check_gate_phase(5, 4)
        with self.assertRaisesRegex(d.Problem, 'gate phase 5 is above distribution phase 4'):
            d.check_gate_phase(4, 5)

    def test_missing_or_wrong_phase_overlay_never_falls_back_to_phase_one(self):
        overlay = self.root / 'compose/overlays/p2.gate.yaml'
        overlay.unlink()
        with self.assertRaisesRegex(d.Problem, 'unavailable'):
            d.gate_stack_files(self.root, 'split', 2)
        overlay.write_text('x-kn-phase: 1\nservices: {}\n')
        with self.assertRaisesRegex(d.Problem, 'must declare'):
            d.gate_stack_files(self.root, 'split', 2)

    def phase_three_overlays(self):
        for name in ('compose/overlays/p3.test.yaml', 'compose/overlays/split.p3.yaml', 'compose/overlays/split.p3.test.yaml',
                     'compose/overlays/p3.gate.yaml'):
            (self.root / name).write_text('x-kn-phase: 3\nservices: {}\n')

    def test_phase_3_stack_files_layer_the_test_overlay_before_the_gate_overlay(self):
        # Spec p3/16 C4: a later phase's overlays are each optional (no compose/overlays/p3.yaml here).
        self.phase_three_overlays()
        self.assertEqual(d.gate_stack_files(self.root, 'all-in-one', 3)[5:],
                         ['compose/overlays/p3.test.yaml', 'compose/overlays/p3.gate.yaml'])
        self.assertEqual(d.gate_stack_files(self.root, 'split', 3)[6:],
                         ['compose/overlays/split.p3.yaml', 'compose/overlays/split.p3.test.yaml', 'compose/overlays/p3.gate.yaml'])
        (self.root / 'compose/overlays/p3.yaml').write_text('x-kn-phase: 3\nservices: {}\n')
        self.assertEqual(d.gate_stack_files(self.root, 'all-in-one', 3)[5:],
                         ['compose/overlays/p3.yaml', 'compose/overlays/p3.test.yaml', 'compose/overlays/p3.gate.yaml'])
        self.assertEqual(d.gate_stack_files(self.root, 'split', 3)[6:],
                         ['compose/overlays/p3.yaml', 'compose/overlays/split.p3.yaml', 'compose/overlays/split.p3.test.yaml',
                          'compose/overlays/p3.gate.yaml'])
        # Phase 2's stack is unchanged by phase 3's files.
        self.assertEqual(d.gate_stack_files(self.root, 'split', 2)[3:],
                         ['compose/overlays/p2.yaml', 'compose/overlays/split.p2.yaml', 'compose/overlays/p2.gate.yaml'])

    def test_this_checkouts_phase_3_stacks_are_the_specs(self):
        self.assertEqual(d.gate_stack_files(d.ROOT, 'all-in-one', 3), [
            'compose.yaml', 'compose/overlays/test.yaml', 'compose/overlays/gate.yaml', 'compose/overlays/p2.yaml',
            'compose/overlays/p2.gate.yaml', 'compose/overlays/p3.test.yaml', 'compose/overlays/p3.gate.yaml'])
        self.assertEqual(d.gate_stack_files(d.ROOT, 'split', 3), [
            'compose.split.yaml', 'compose/overlays/split.test.yaml', 'compose/overlays/split.gate.yaml',
            'compose/overlays/p2.yaml', 'compose/overlays/split.p2.yaml', 'compose/overlays/p2.gate.yaml',
            'compose/overlays/split.p3.yaml', 'compose/overlays/split.p3.test.yaml', 'compose/overlays/p3.gate.yaml'])

    def test_a_split_gate_overlay_replaces_the_shared_one_in_the_split_stack(self):
        # Spec p4/01 C24: compose/overlays/p4.gate.yaml changes `kn`, which the split stack does not run, so
        # the split stack layers compose/overlays/split.p4.gate.yaml in its place.
        self.phase_three_overlays()
        for name in ('compose/overlays/p4.test.yaml', 'compose/overlays/split.p4.test.yaml', 'compose/overlays/p4.gate.yaml',
                     'compose/overlays/split.p4.gate.yaml'):
            (self.root / name).write_text('x-kn-phase: 4\nservices: {}\n')
        self.assertEqual(d.gate_stack_files(self.root, 'all-in-one', 4)[7:],
                         ['compose/overlays/p4.test.yaml', 'compose/overlays/p4.gate.yaml'])
        self.assertEqual(d.gate_stack_files(self.root, 'split', 4)[9:],
                         ['compose/overlays/split.p4.test.yaml', 'compose/overlays/split.p4.gate.yaml'])
        # Without it, the split stack takes the shared one, as in phases 2 and 3.
        (self.root / 'compose/overlays/split.p4.gate.yaml').unlink()
        self.assertEqual(d.gate_stack_files(self.root, 'split', 4)[9:],
                         ['compose/overlays/split.p4.test.yaml', 'compose/overlays/p4.gate.yaml'])
        (self.root / 'compose/overlays/split.p4.gate.yaml').write_text('x-kn-phase: 3\nservices: {}\n')
        with self.assertRaisesRegex(d.Problem, 'compose/overlays/split.p4.gate.yaml: phase overlay must declare x-kn-phase: 4'):
            d.gate_stack_files(self.root, 'split', 4)

    def test_this_checkouts_phase_4_stacks_are_the_specs(self):
        self.assertEqual(d.gate_stack_files(d.ROOT, 'all-in-one', 4)[5:], [
            'compose/overlays/p3.test.yaml', 'compose/overlays/p3.gate.yaml', 'compose/overlays/p4.test.yaml', 'compose/overlays/p4.gate.yaml'])
        self.assertEqual(d.gate_stack_files(d.ROOT, 'split', 4)[6:], [
            'compose/overlays/split.p3.yaml', 'compose/overlays/split.p3.test.yaml', 'compose/overlays/p3.gate.yaml',
            'compose/overlays/split.p4.yaml', 'compose/overlays/split.p4.test.yaml', 'compose/overlays/split.p4.gate.yaml'])

    def test_a_phase_overlay_without_its_marker_is_refused(self):
        self.phase_three_overlays()
        for name in ('compose/overlays/p3.test.yaml', 'compose/overlays/split.p3.test.yaml', 'compose/overlays/p3.gate.yaml'):
            topology = 'split' if '/split.' in name else 'all-in-one'
            for text in ('services: {}\n', 'x-kn-phase: 2\nservices: {}\n'):
                with self.subTest(name=name, text=text):
                    (self.root / name).write_text(text)
                    with self.assertRaisesRegex(d.Problem, f'{name}: phase overlay must declare x-kn-phase: 3'):
                        d.gate_stack_files(self.root, topology, 3)
                    (self.root / name).write_text('x-kn-phase: 3\nservices: {}\n')

    def test_the_stand_in_is_phase_3_infrastructure(self):
        (self.root / 'compose').mkdir(exist_ok=True)
        (self.root / 'compose' / 'stand-in.yaml').write_text(
            'x-kn-phase: 3\nservices:\n  stand-in:\n    image: stand-in@sha256:' + 'd' * 64 + '\n')
        for phase in (1, 2):
            self.assertNotIn('stand-in', d.compose_infrastructure(self.root, phase)[0])
        self.assertEqual(d.compose_infrastructure(self.root, 3)[0]['stand-in'], 'stand-in@sha256:' + 'd' * 64)
        # This checkout's compose/github-stand-in.yaml, by its marker.
        for phase in (1, 2):
            self.assertNotIn('github-stand-in', d.compose_infrastructure(d.ROOT, phase)[0])
        infra, problems = d.compose_infrastructure(d.ROOT, 3)
        self.assertEqual(problems, [])
        self.assertRegex(infra['github-stand-in'], r'^ghcr\.io/kelta-io/kn-github-stand-in:[0-9a-f]{40}@sha256:[0-9a-f]{64}$')

    def test_get_phase_preserves_the_history_default(self):
        self.assertEqual(d.get({}, 'phase'), 1)
        self.assertEqual(d.get({'phase': 3}, 'phase'), 3)

    def test_offline_stack_cli_binds_the_distribution_and_requested_phase(self):
        path = self.root / 'candidate.yaml'
        path.write_text('phase: 1\n')
        output, errors = io.StringIO(), io.StringIO()
        with patch.object(d, 'ROOT', self.root), contextlib.redirect_stdout(output), contextlib.redirect_stderr(errors):
            result = d.main(['--file', str(path), 'stack-files', 'split', '--phase', '2'])
        self.assertEqual(result, 1)
        self.assertEqual(output.getvalue(), '')
        self.assertIn('gate phase 2 is above distribution phase 1', errors.getvalue())
        path.write_text('phase: 2\n')
        with patch.object(d, 'ROOT', self.root), contextlib.redirect_stdout(output):
            result = d.main(['--file', str(path), 'stack-files', 'split', '--phase', '2'])
        self.assertEqual(result, 0)
        self.assertEqual(output.getvalue().splitlines(), d.gate_stack_files(self.root, 'split', 2))
        # An earlier phase's stack on a later distribution: phase 2's files, not phase 3's.
        self.phase_three_overlays()
        path.write_text('phase: 3\n')
        output = io.StringIO()
        with patch.object(d, 'ROOT', self.root), contextlib.redirect_stdout(output):
            result = d.main(['--file', str(path), 'stack-files', 'split', '--phase', '2'])
        self.assertEqual(result, 0)
        self.assertEqual(output.getvalue().splitlines(), d.gate_stack_files(self.root, 'split', 2))
