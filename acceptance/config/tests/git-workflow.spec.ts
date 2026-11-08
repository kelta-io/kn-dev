/** Draft P2/37 checkout contracts against the candidate `kn` binary and a real stack. */
import { execFile } from 'node:child_process';
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { promisify } from 'node:util';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { admin, errorWithCode, uniqueName } from '../support/api';
import { kn } from '../support/cli';
import { createCollection, describeCollection, dropCollection, withEnvironmentValue, type Built } from '../support/fixtures';
import { applyTree, authored, exportTree, MANIFEST, plan, planRaw, withItem } from '../support/tree';
import { forSlice } from '../support/slices';

const git = promisify(execFile);

test.describe('the managed checkout', forSlice('p2/37'), () => {
  let built: Built;
  let root = '';

  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title']);
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });
  test.beforeEach(async () => {
    root = await mkdtemp(join(tmpdir(), 'kn-p237-'));
    await git('git', ['init', '--quiet', root]);
    await git('git', ['-C', root, '-c', 'user.email=a@example.com', '-c', 'user.name=a', 'commit', '--quiet', '--allow-empty', '-m', 'start']);
  });
  test.afterEach(async () => {
    await rm(root, { recursive: true, force: true });
  });

  const pull = (environment = 'default') =>
    kn(['config', 'pull', '--base-url', admin.base, '--checkout', root, '--environment', environment], admin.token);

  async function commitAll(): Promise<void> {
    await git('git', ['-C', root, 'add', '-A']);
    await git('git', ['-C', root, '-c', 'user.email=a@example.com', '-c', 'user.name=a', 'commit', '--quiet', '-m', 'pull']);
  }

  async function checkoutFile(path: string): Promise<string> {
    return readFile(join(root, path), 'utf8');
  }

  test('pull makes a checkout equal the export and keeps other overlays', async ({ request }) => {
    const other = join(root, 'environments/e~other.json');
    await mkdir(dirname(other), { recursive: true });
    await writeFile(other, '{}\n');
    await commitAll();
    expect((await pull()).code).toBe(0);
    for (const file of authored(await exportTree(request))) expect(await checkoutFile(file.path)).toBe(file.content);
    await expect(checkoutFile(MANIFEST)).rejects.toThrow();
    expect(await checkoutFile('environments/e~other.json')).toBe('{}\n');
  });

  test('a new overlay value is refused elsewhere', async ({ request }) => {
    await withEnvironmentValue(request, async () => {
      const files = authored(await exportTree(request));
      const overlay = files.find((file) => file.path.startsWith('environments/'));
      if (overlay === undefined) throw new Error('the export holds no overlay');
      // A closed overlay without the entry the base names.
      const empty = files.map((file) => (file === overlay ? { path: file.path, content: '{\n  "entries": []\n}\n' } : file));
      errorWithCode(await planRaw(request, empty, { mode: 'full' }), 422, 'OVERLAY_MISMATCH');
    });
  });

  test('pull refuses a dirty checkout', async () => {
    expect((await pull()).code).toBe(0);
    await commitAll();
    await writeFile(join(root, 'collections/uncommitted.json'), '{}\n');
    expect((await pull()).code).toBe(1);
  });

  test('pull refuses a symlink', async () => {
    await mkdir(join(root, 'collections'), { recursive: true });
    await symlink('/etc/hostname', join(root, 'collections/link.json'));
    await commitAll();
    expect((await pull()).code).toBe(1);
  });

  async function head(request: APIRequestContext): Promise<ReturnType<typeof authored>> {
    return withItem(authored(await exportTree(request)), 'collections', built.name, (item) => {
      item.description = uniqueName('head');
    });
  }

  test('an applied head plans empty', async ({ request }) => {
    const files = await head(request);
    expect((await applyTree(request, files)).status).toBe(201);
    expect((await plan(request, files)).empty).toBe(true);
  });

  test('a UI edit is drift', async ({ request }) => {
    const files = await head(request);
    expect((await applyTree(request, files)).status).toBe(201);
    await describeCollection(request, built, uniqueName('ui'));
    expect((await plan(request, files)).empty).toBe(false);
  });
});
