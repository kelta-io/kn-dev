import contextlib
import gzip
import importlib.util
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

SOURCE = Path(__file__).resolve().parents[1] / 'scan-output.py'
spec = importlib.util.spec_from_file_location('scanner', SOURCE)
scanner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(scanner)
SECRET = b'gate-compressed-secret-canary-43-characters'


def zipped(body, name='trace.trace'):
    stream = io.BytesIO()
    with zipfile.ZipFile(stream, 'w', compression=zipfile.ZIP_DEFLATED) as archive:
        archive.writestr(name, body)
    return stream.getvalue()


class CompressedScan(unittest.TestCase):
    def scan(self, values):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            patterns = root / 'patterns'
            patterns.write_bytes(SECRET + b'\n')
            output = root / 'out'
            output.mkdir()
            for name, value in values.items():
                (output / name).write_bytes(value)
            return self.invoke(patterns, output)

    def invoke(self, patterns, output):
        stdout, stderr = io.StringIO(), io.StringIO()
        with patch.object(scanner.sys, 'argv', [str(SOURCE), str(patterns), str(output)]), contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = scanner.main()
        self.assertNotIn(SECRET.decode(), stdout.getvalue() + stderr.getvalue())
        return code, stdout.getvalue(), stderr.getvalue()

    def test_plain_and_clean_compressed(self):
        self.assertEqual(self.scan({'trace.zip': zipped(b'clean'), 'log.gz': gzip.compress(b'clean')})[0], 0)
        self.assertEqual(self.scan({'plain': SECRET})[0], 1)

    def test_actual_deflated_trace_reports_outer_file_only(self):
        value = zipped(b'POST /claim newPassword=' + SECRET)
        self.assertNotIn(SECRET, value)
        code, output, _ = self.scan({'trace.zip': value})
        self.assertEqual(code, 1)
        self.assertTrue(output.rstrip().endswith('/trace.zip'))
        self.assertNotIn('trace.trace', output)

    def test_compression_detected_without_extension_and_nested(self):
        for value in (gzip.compress(SECRET), zipped(zipped(SECRET)), zipped(gzip.compress(SECRET))):
            self.assertEqual(self.scan({'opaque-resource': value})[0], 1)

    def test_zip_probe_that_leaves_eof_cannot_bypass_gzip_scan(self):
        original = scanner.zipfile.is_zipfile

        def destructive_probe(stream):
            answer = original(stream)
            stream.seek(0, 2)
            return answer

        with patch.object(scanner.zipfile, 'is_zipfile', destructive_probe):
            self.assertEqual(self.scan({'gzip': gzip.compress(SECRET)})[0], 1)
            self.assertEqual(self.scan({'bad-gzip': b'\x1f\x8btruncated'})[0], 2)

    def test_archive_names_are_also_secret_bearing(self):
        self.assertEqual(self.scan({'trace.zip': zipped(b'clean', SECRET.decode())})[0], 1)

    def test_encrypted_flag_refuses_content_instead_of_skipping_it(self):
        value = bytearray(zipped(b'clean'))
        value[6] |= 1
        central = value.index(b'PK\x01\x02')
        value[central + 8] |= 1
        self.assertEqual(self.scan({'encrypted': bytes(value)})[0], 2)

    def test_truncation_or_crc_corruption_fails_closed(self):
        value = zipped(b'x' * 1000)
        broken = bytearray(value)
        broken[40] ^= 0xff
        for data in (value[:20], bytes(broken), b'\x1f\x8btruncated'):
            code, output, _ = self.scan({'trace.zip': data})
            self.assertEqual(code, 2)
            self.assertEqual(output, '')

    def test_expansion_depth_and_total_budgets_fail_closed(self):
        value = SECRET
        for _ in range(scanner.DEPTH_LIMIT + 1):
            value = zipped(value)
        self.assertEqual(self.scan({'deep': value})[0], 2)
        with patch.object(scanner, 'FILE_LIMIT', 1024):
            self.assertEqual(self.scan({'bomb': zipped(b'x' * 1025)})[0], 2)
        with patch.object(scanner, 'TOTAL_LIMIT', 10):
            self.assertEqual(self.scan({'one': b'123456', 'two': b'123456'})[0], 2)
        with patch.object(scanner, 'MEMBER_LIMIT', 0):
            self.assertEqual(self.scan({'zip': zipped(b'clean')})[0], 2)

    def test_symlink_is_not_followed_and_secret_path_is_not_printed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            patterns = root / 'patterns'
            patterns.write_bytes(SECRET + b'\n')
            output = root / 'out'
            output.mkdir()
            (output / 'link').symlink_to(patterns)
            self.assertEqual(self.invoke(patterns, output)[0], 2)
            (output / 'link').unlink()
            (output / SECRET.decode()).write_bytes(b'clean')
            self.assertEqual(self.invoke(patterns, output)[0], 2)

    def test_later_error_never_emits_partial_hit_report(self):
        code, output, _ = self.scan({'a-secret': SECRET, 'z-broken': b'PK\x03\x04bad'})
        self.assertEqual(code, 2)
        self.assertEqual(output, '')

    def test_dynamic_capture_failure_or_unfinished_observer_blocks_all_output(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixtures = root / 'fixtures.env'
            patterns = root / 'patterns'
            patterns.write_bytes(SECRET + b'\n')
            output = root / 'out'
            output.mkdir()
            (output / 'trace').write_bytes(SECRET)
            for suffix in ('.minted.incomplete', '.capture-canary'):
                marker = Path(str(fixtures) + suffix)
                marker.write_text('capture incomplete')
                with patch.dict(os.environ, {'KN_GATE_SECRETS': str(fixtures)}):
                    code, stdout, stderr = self.invoke(patterns, output)
                self.assertEqual(code, 2)
                self.assertEqual(stdout, '')
                self.assertNotIn('capture-canary', stderr)
                marker.unlink()
            patterns.write_bytes(SECRET + b'\nKN_GATE_SECRET_CAPTURE_INCOMPLETE\n')
            self.assertEqual(self.invoke(patterns, output)[0], 2)

    def test_dynamic_inventory_is_scanned_and_unsafe_aliases_fail_closed(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixtures = root / 'fixtures.env'
            minted = Path(str(fixtures) + '.minted')
            patterns = root / 'patterns'
            patterns.write_bytes(b'base-fixture-canary\n')
            minted.write_bytes(SECRET + b'\n')
            minted.chmod(0o600)
            output = root / 'out'
            output.mkdir()
            (output / 'trace.zip').write_bytes(zipped(SECRET))
            with patch.dict(os.environ, {'KN_GATE_SECRETS': str(fixtures)}):
                self.assertEqual(self.invoke(patterns, output)[0], 1)
                minted.chmod(0o644)
                self.assertEqual(self.invoke(patterns, output)[0], 2)
                minted.unlink()
                minted.symlink_to(patterns)
                self.assertEqual(self.invoke(patterns, output)[0], 2)
                minted.unlink()
                os.link(patterns, minted)
                self.assertEqual(self.invoke(patterns, output)[0], 2)


if __name__ == '__main__':
    unittest.main()
