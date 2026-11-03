"""Execute real gate functions: failed producers must never reuse inherited/partial pins."""
import os
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = (ROOT / 'scripts/gate.sh').read_text()


def function(name):
    return re.search(rf'(?ms)^{name}\(\) \{{\n.*?^\}}', SCRIPT).group()


class ProducerFailureTest(unittest.TestCase):
    def run_functions(self, names, stubs, body, **changes):
        prelude = '''set -eu
LOCAL=0
COMPOSE=(-p producer-regression)
die() { printf '%s\\n' "$1" >&2; exit 2; }
say() { printf '%s\\n' "$*" >&2; }
limit() { printf '10'; }
timeout() { shift 3; "$@"; }
'''
        return subprocess.run(['bash', '-c', '\n'.join([prelude, stubs, *(function(name) for name in names), body])],
                              env={**os.environ, **changes}, capture_output=True, text=True)

    def test_failed_image_export_never_continues_with_inherited_pin(self):
        result = self.run_functions(['export_images'], 'dist() { printf "partial\\n"; return 1; }',
                                    'export_images; echo continued', KN_CORE_IMAGE='inherited-pin')
        self.assertEqual(result.returncode, 2)
        self.assertNotIn('continued', result.stdout)
        self.assertIn('cannot export', result.stderr)

    def test_empty_and_malformed_exports_are_rejected_without_evaluating_shell(self):
        for output in ('', 'export OTHER_IMAGE=anything', 'export KN_CORE_IMAGE=$(printf injected)',
                       'export KN_CORE_IMAGE=mutable:latest'):
            with self.subTest(output=output):
                result = self.run_functions(['export_images'], 'dist() { printf "%s" "$TEST_EXPORT"; }',
                                            'export_images; echo continued', TEST_EXPORT=output)
                self.assertEqual(result.returncode, 2)
                self.assertNotIn('continued', result.stdout)
                self.assertNotIn('injected', result.stdout)

    def test_successful_exports_forward_new_platform_images_dynamically(self):
        image = 'ghcr.io/kelta-io/kn-notify@sha256:' + 'a' * 64
        result = self.run_functions(['export_images'], 'dist() { printf "%s" "$TEST_EXPORT"; }',
                                    'export_images; printf "%s\\n" "${IMAGE_ENV[@]}" "$KN_NOTIFY_IMAGE"',
                                    TEST_EXPORT=f'export KN_NOTIFY_IMAGE={image}')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['-e', 'KN_NOTIFY_IMAGE', image])

    def test_diagnostic_local_override_keeps_value_but_still_forwards_its_name(self):
        image = 'ghcr.io/kelta-io/kn-notify@sha256:' + 'a' * 64
        result = self.run_functions(['export_images'], 'dist() { printf "%s" "$TEST_EXPORT"; }',
                                    'LOCAL=1; export_images; printf "%s\\n" "${IMAGE_ENV[@]}" "$KN_NOTIFY_IMAGE"',
                                    TEST_EXPORT=f'export KN_NOTIFY_IMAGE={image}', KN_NOTIFY_IMAGE='local-diagnostic')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), ['-e', 'KN_NOTIFY_IMAGE', 'local-diagnostic'])

    def test_pinned_image_producer_propagates_failure_without_partial_output(self):
        result = self.run_functions(['pinned_images'], 'dist() { printf "partial\\n"; return 1; }', 'pinned_images')
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, '')

    def test_prepare_does_not_pull_a_partial_image_list(self):
        stubs = '''acceptance() { :; }
phase_matches() { :; }
pinned_images() { printf 'partial-image\\n'; return 1; }
docker() { printf 'unexpected-docker-call'; }
'''
        result = self.run_functions(['cmd_prepare'], stubs, 'cmd_prepare')
        self.assertEqual(result.returncode, 2)
        self.assertNotIn('unexpected-docker-call', result.stdout)
        self.assertIn('complete pinned image list', result.stderr)

    def test_partial_container_listing_cannot_create_a_partial_provenance_receipt(self):
        self.assert_failed_container_producer('''docker() {
  if [[ "$1" == compose ]]; then printf 'partial-container\\n'; return 1; fi
  printf 'unexpected-inspect';
}''', 'cannot list')

    def test_failed_container_inspection_cannot_create_a_provenance_receipt(self):
        self.assert_failed_container_producer('''docker() {
  if [[ "$1" == compose ]]; then printf 'container\\n'; return 0; fi
  return 1;
}''', 'cannot inspect')

    def assert_failed_container_producer(self, stub, diagnostic):
        with tempfile.TemporaryDirectory() as temporary:
            receipt = Path(temporary) / 'receipt.json'
            result = self.run_functions(['check_digests'], stub,
                                        'check_digests unused "$TEST_RECEIPT"', TEST_RECEIPT=str(receipt))
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(diagnostic, result.stderr)
            self.assertNotIn('unexpected-inspect', result.stdout)
            self.assertFalse(receipt.exists())
