import { execFileSync } from 'node:child_process';
import { test } from 'node:test';

test('retained-output scanner detects compressed credentials and fails closed on incomplete inspection', () => {
  execFileSync('python3', [new URL('./compressed_scan_test.py', import.meta.url).pathname], { stdio: 'pipe' });
});
