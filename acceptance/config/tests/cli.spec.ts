/** Draft P2/31 CLI contracts against the candidate `kn` binary and a real stack. */
import { mkdir, mkdtemp, readFile, rm, stat, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { expect, test } from '@playwright/test';
import { admin } from '../support/api';
import { kn } from '../support/cli';
import { createCollection, dropCollection, type Built } from '../support/fixtures';
import { authored, exportTree, fileOf, type TreeFile } from '../support/tree';
import { forSlice } from '../support/slices';

async function writeTree(root: string, files: readonly TreeFile[]): Promise<void> {
  for (const file of files) {
    const target = join(root, file.path);
    await mkdir(dirname(target), { recursive: true });
    await writeFile(target, file.content);
  }
}

test.describe('kn config plan and apply', forSlice('p2/31'), () => {
  let built: Built;
  let root = '';

  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title']);
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });
  test.beforeEach(async () => {
    root = await mkdtemp(join(tmpdir(), 'kn-p231-'));
  });
  test.afterEach(async () => {
    await rm(root, { recursive: true, force: true });
  });

  const common = () => ['--base-url', admin.base, '--dir', join(root, 'tree'), '--environment', 'default'];

  test('an unchanged tree exits 0 and a changed one 3 with --detailed-exitcode', async ({ request }) => {
    const files = authored(await exportTree(request));
    await writeTree(join(root, 'tree'), files);
    const clean = await kn(['config', 'plan', ...common(), '--mode', 'full', '--detailed-exitcode'], admin.token);
    expect(clean.code).toBe(0);
    const item = fileOf(files, 'collections', built.name);
    const edited = { ...(JSON.parse(item.content) as Record<string, unknown>), description: 'changed by the CLI case' };
    await writeFile(join(root, 'tree', item.path), `${JSON.stringify(edited, null, 2)}\n`);
    const changed = await kn(['config', 'plan', ...common(), '--mode', 'full', '--detailed-exitcode'], admin.token);
    expect(changed.code).toBe(3);
  });

  test('a plan file is private, and apply uses it', async ({ request }) => {
    await writeTree(join(root, 'tree'), authored(await exportTree(request)));
    const out = join(root, 'plan.json');
    expect((await kn(['config', 'plan', ...common(), '--mode', 'full', '--out', out], admin.token)).code).toBe(0);
    expect((await stat(out)).mode & 0o777).toBe(0o600);
    expect((await kn(['config', 'apply', ...common(), '--plan', out], admin.token)).code).toBe(0);
  });

  test('a refused apply exits non-zero', async ({ request }) => {
    await writeTree(join(root, 'tree'), authored(await exportTree(request)));
    const out = join(root, 'plan.json');
    await kn(['config', 'plan', ...common(), '--mode', 'full', '--out', out], admin.token);
    const plan = JSON.parse(await readFile(out, 'utf8')) as Record<string, unknown>;
    await writeFile(out, JSON.stringify({ ...plan, digest: '0'.repeat(64) }));
    expect((await kn(['config', 'apply', ...common(), '--plan', out], admin.token)).code).toBe(1);
  });

  test('a symlink in the tree is refused', async ({ request }) => {
    await writeTree(join(root, 'tree'), authored(await exportTree(request)));
    await symlink('/etc/hostname', join(root, 'tree', 'link.json'));
    expect((await kn(['config', 'plan', ...common(), '--mode', 'full'], admin.token)).code).toBe(1);
  });

  test('the token never reaches the output', async ({ request }) => {
    await writeTree(join(root, 'tree'), authored(await exportTree(request)));
    const run = await kn(['config', 'plan', ...common(), '--mode', 'full'], admin.token);
    expect(run.stdout + run.stderr).not.toContain(String(admin.token));
  });

  test('no token is a failure, and usage errors exit 2', async () => {
    expect((await kn(['config', 'plan', ...common(), '--mode', 'full'], null)).code).toBe(1);
    expect((await kn(['config', 'plan', '--no-such-flag'], admin.token)).code).toBe(2);
  });
});
