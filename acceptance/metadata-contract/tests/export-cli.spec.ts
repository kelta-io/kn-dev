/** Draft P2/20 installed-candidate CLI acceptance. No mocked export server or Rust implementation.
 * KN_CONFIG_EXPORT_BIN points to the actual candidate kn binary on the runner, not a command string.
 */
import { execFile } from 'node:child_process';
import { mkdtemp, readFile, readdir, lstat, rm, writeFile, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, relative, sep } from 'node:path';
import { expect, test } from '@playwright/test';
import { call, isRecord } from '../support/api';
import { forSlice } from '../support/slices';

async function cli(destination: string, extra: string[] = []): Promise<number> {
  const executable = process.env.KN_CONFIG_EXPORT_BIN;
  const base = process.env.API_BASE_URL;
  const token = process.env.API_TOKEN;
  if (!executable || !base || !token) throw new Error('P2/20 CLI gate requires actual candidate KN_CONFIG_EXPORT_BIN, API_BASE_URL and API_TOKEN');
  // Exact executable, no shell, no token argument and no service DB/NATS/bootstrap environment.
  return new Promise(resolve => execFile(executable,
    ['config', 'export', '--base-url', base, '--output', destination, ...extra],
    { timeout: 60_000, maxBuffer: 1024*1024, env: { PATH: process.env.PATH, TMPDIR: process.env.TMPDIR, LANG: 'C.UTF-8', KN_API_TOKEN: token } },
    error => resolve(error ? (typeof error.code === 'number' ? error.code : 1) : 0)));
}

async function paths(root: string, at = root): Promise<string[]> {
  const found: string[] = [];
  for (const name of await readdir(at)) {
    const full = join(at, name);
    const stat = await lstat(full);
    expect(stat.isSymbolicLink(), 'CLI creates no symlink output').toBe(false);
    if (stat.isDirectory()) found.push(...await paths(root, full));
    else {
      expect(stat.isFile(), 'only regular output files').toBe(true);
      found.push(relative(root, full).split(sep).join('/'));
    }
  }
  return found.sort();
}

test.describe('config export CLI', forSlice('p2/20'), () => {
  test('real API-client CLI writes exactly the API file bytes without database environment', async ({ request }) => {
    const result = await call(request, 'POST', '/api/admin/config/exports', { data: { type: 'config-exports', attributes: {} } });
    expect(result.status, 'API export fixture').toBe(200);
    const data = isRecord(result.body.data) ? result.body.data : {};
    const attributes = isRecord(data.attributes) ? data.attributes : {};
    expect(Array.isArray(attributes.files)).toBe(true);
    const files = Array.isArray(attributes.files) ? attributes.files : [];
    const staging = await mkdtemp(join(tmpdir(), 'kn-p220-cli-'));
    try {
      const output = join(staging, 'tree');
      expect(await cli(output), 'candidate export exits successfully').toBe(0);
      const expected: string[] = [];
      for (const file of files) {
        if (!isRecord(file) || typeof file.path !== 'string' || typeof file.content !== 'string') throw new Error('API file entry shape');
        // Refuse unsafe source paths in the acceptance reader too.
        if (file.path.startsWith('/') || file.path.includes('\\') || file.path.split('/').some(p => p === '..' || p === '.' || p === '')) throw new Error('unsafe API file path');
        expected.push(file.path);
        const actual = await readFile(join(output, file.path));
        expect(actual.equals(Buffer.from(file.content, 'utf8')), 'exact file bytes; never print configuration').toBe(true);
      }
      expect(await paths(output)).toEqual(expected.sort());
    } finally { await rm(staging, { recursive: true, force: true }); }
  });

  test('an existing destination is refused without modifying user files', async () => {
    const destination = await mkdtemp(join(tmpdir(), 'kn-p220-existing-'));
    try {
      await writeFile(join(destination, 'sentinel'), 'preserve-this\n');
      expect(await cli(destination)).toBe(1);
      expect(await readFile(join(destination, 'sentinel'), 'utf8')).toBe('preserve-this\n');
      expect(await readdir(destination)).toEqual(['sentinel']);
    } finally { await rm(destination, { recursive: true, force: true }); }
  });

  test('a symlink destination cannot redirect export into another directory', async () => {
    const root = await mkdtemp(join(tmpdir(), 'kn-p220-symlink-'));
    const target = await mkdtemp(join(tmpdir(), 'kn-p220-target-'));
    try {
      await writeFile(join(target, 'sentinel'), 'unchanged\n');
      const output = join(root, 'link');
      await symlink(target, output, 'dir');
      expect(await cli(output)).toBe(1);
      expect(await readFile(join(target, 'sentinel'), 'utf8')).toBe('unchanged\n');
      expect(await readdir(target)).toEqual(['sentinel']);
      expect((await lstat(output)).isSymbolicLink()).toBe(true);
    } finally { await rm(root, { recursive: true, force: true }); await rm(target, { recursive: true, force: true }); }
  });

  test('concurrent real exporters publish once without overwriting or partial output', async () => {
    const root = await mkdtemp(join(tmpdir(), 'kn-p220-contenders-'));
    try {
      const output = join(root, 'tree');
      const codes = await Promise.all([cli(output, ['--empty']), cli(output, ['--empty'])]);
      expect(codes.sort(), 'one complete winner and one refused contender').toEqual([0, 1]);
      const manifest = JSON.parse(await readFile(join(output, 'config-tree.json'), 'utf8')) as unknown;
      expect(isRecord(manifest) && manifest.formatVersion === 1 && Array.isArray(manifest.items) && manifest.items.length === 0).toBe(true);
      expect(await paths(output)).toEqual(['config-tree.json']);
      expect(await readdir(root), 'loser cleans only its owned stage').toEqual(['tree']);
    } finally { await rm(root, { recursive: true, force: true }); }
  });

});
