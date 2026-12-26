/** Draft P2/36 bundle contracts. Real Next HTTP against a stack; nothing here runs until the slice lands. */
import { mkdtemp, readFile, rm, writeFile, mkdir } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { expect, test } from '@playwright/test';
import { admin, call, emptyTenant, errorWithCode, member, show, uniqueName } from '../support/api';
import { bundleOf, collectionPrefix, install, manifest, planBundle, rows, sealedTree, seed, type SeedRecord } from '../support/bundle';
import { kn } from '../support/cli';
import { describeCollection, fieldKey } from '../support/fixtures';
import { exportTree, MANIFEST, plan, planOf, type TreeFile } from '../support/tree';
import { forSlice } from '../support/slices';
import { withCollectionPrefix } from '../../support/wire';

test.describe('bundles', forSlice('p2/36'), () => {
  test('the server takes files, not an archive', async ({ request }) => {
    const body = Buffer.from([0x1f, 0x8b, 0x08, 0, 0, 0, 0, 0]).toString('base64');
    const result = await call(request, 'POST', '/api/admin/config/plans', {
      data: { type: 'config-plans', attributes: { environment: 'default', archive: body } },
    });
    expect(result.status, show(result)).toBe(400);
  });

  test('a bundle tree must be sealed', async ({ request }) => {
    const name = uniqueName();
    const files = (await sealedTree(request, name)).filter((file) => file.path !== MANIFEST);
    errorWithCode(await planBundle(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'))), 422, 'TREE_INVALID');
  });

  test('a bundle never deletes on first install', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const planned = planOf(await planBundle(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'))));
    expect(planned.steps.filter((entry) => entry.action === 'delete' || entry.action === 'reset')).toEqual([]);
  });

  test('installed rows carry provenance', async ({ request }) => {
    const name = uniqueName();
    const bundleName = name.replaceAll('_', '-');
    const result = await install(request, await sealedTree(request, name), bundleOf(manifest(bundleName, '1.0.0')));
    expect(result.status, show(result)).toBe(201);
    const items = await call(request, 'GET', '/api/admin/config/types/collections/items?page[size]=1000');
    expect(JSON.stringify(items.body)).toContain(`bundle:${bundleName}`);
  });

  test('an unedited row is not in the tree', async ({ request }) => {
    const name = uniqueName();
    const result = await install(request, await sealedTree(request, name), bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0')));
    expect(result.status, show(result)).toBe(201);
    const files = await exportTree(request);
    expect(files.some((file) => file.path === `collections/k~${name}.json`)).toBe(false);
  });

  test('an existing row is adopted and listed', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const idPrefix = collectionPrefix(files, name);
    const made = await call(request, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: name, idPrefix } } });
    expect(made.status, show(made)).toBe(201);
    const planned = planOf(await planBundle(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'))));
    expect(planned.steps.find((entry) => entry.type === 'collections' && entry.key === name)?.action).toBe('adopt');
  });

  test('an upgrade keeps a tenant edit', async ({ request }) => {
    const name = uniqueName();
    const bundleName = name.replaceAll('_', '-');
    const files = await sealedTree(request, name);
    expect((await install(request, files, bundleOf(manifest(bundleName, '1.0.0')))).status).toBe(201);
    const list = await call(request, 'GET', `/api/collections?filter[name][eq]=${name}`);
    const id = String(((list.body.data as unknown[])[0] as { id?: unknown }).id);
    await describeCollection(request, { name, id }, 'the tenant wrote this');
    const planned = planOf(await planBundle(request, files, bundleOf(manifest(bundleName, '1.1.0'))));
    expect(planned.steps.find((entry) => entry.key === name)?.action).toBe('keep-modified');
  });

  test('an upgrade removes what the version dropped', async ({ request }) => {
    const name = uniqueName();
    const bundleName = name.replaceAll('_', '-');
    const first = await sealedTree(request, name, ['title', 'dropped']);
    const second = await sealedTree(request, name, ['title'], undefined, collectionPrefix(first, name));
    expect((await install(request, first, bundleOf(manifest(bundleName, '1.0.0')))).status).toBe(201);
    const planned = planOf(await planBundle(request, second, bundleOf(manifest(bundleName, '2.0.0'))));
    const removal = planned.steps.find((entry) => entry.key === fieldKey(name, 'dropped'));
    expect(removal?.action).toBe('delete');
    expect(removal?.destructive).toBe(true);
  });

  test('an unmet requirement is refused', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const unmet = manifest(name.replaceAll('_', '-'), '1.0.0', { bundles: [{ name: 'not-installed', version: '1.0.0' }] });
    const error = errorWithCode(await planBundle(request, files, bundleOf(unmet)), 422, 'BUNDLE_REQUIREMENT_UNMET');
    expect(error.detail).toContain('not-installed');
  });

  test('seed records are created once', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const bundle = bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'), [seed(name, 'one', { title: 'One' })]);
    expect((await install(request, files, bundle)).status).toBe(201);
    await install(request, files, bundle);
    expect(await rows(request, name)).toHaveLength(1);
  });

  test('a bundle publishes definition seeds after their items and applies them only once', async ({ request }) => {
    const name = uniqueName();
    const made = await withCollectionPrefix(name, (idPrefix) => call(request, 'POST', '/api/collections', {
      data: { type: 'collections', attributes: { name, displayName: name, idPrefix } },
    }));
    expect(made.status, show(made)).toBe(201);
    const owner = String((made.body.data as { id: string }).id);
    const selector = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'country', displayName: 'Country', fieldType: 'STRING' },
        relationships: { collectionId: { data: { type: 'collections', id: owner } } },
      },
    });
    expect(selector.status, show(selector)).toBe(201);
    const field = await call(request, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: 'details', displayName: 'Details', fieldType: 'DEFINED_VALUES', fieldTypeConfig: { select: { country: 'country' } } },
        relationships: { collectionId: { data: { type: 'collections', id: owner } } },
      },
    });
    expect(field.status, show(field)).toBe(201);
    const fieldId = (field.body.data as { id: string }).id;
    const version: SeedRecord = {
      ...seed('field-definition-sets', 'definition-v1', { status: 'published', effectiveFrom: '2021-01-01', selector: {} }),
      relationships: { field: { collection: 'fields', key: fieldKey(name, 'details') } },
    };
    const item: SeedRecord = {
      ...seed('field-definitions', 'definition-v1-code', { key: 'code', label: 'Code', itemType: 'STRING', required: true }),
      relationships: { set: { collection: version.collection, key: version.key } },
    };
    const files = await sealedTree(request, uniqueName());
    const bundle = bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'), [version, item]);
    const result = await install(request, files, bundle);
    expect(result.status, show(result)).toBe(201);
    const sets = () => call(request, 'GET', `/api/field-definition-sets?filter[field][eq]=${fieldId}`);
    const published = await sets();
    expect(published.status, show(published)).toBe(200);
    expect(published.body.data).toMatchObject([{ attributes: { status: 'published', version: 1 } }]);
    const again = planOf(await planBundle(request, files, bundle));
    expect(again.steps).toEqual([]);
    const replay = await install(request, files, bundle);
    expect(replay.status, show(replay)).toBe(200);
    expect(replay.body.meta).toMatchObject({ outcome: 'no-changes' });
    expect((await sets()).body.data).toMatchObject(published.body.data as object[]);

    const empty = bundleOf(manifest(`${name.replaceAll('_', '-')}-empty`, '1.0.0'), [
      { ...version, key: 'empty-version', attributes: { ...version.attributes, effectiveFrom: '2000-01-01' } },
    ]);
    const emptyFiles = await sealedTree(request, uniqueName());
    const rejected = await install(request, emptyFiles, empty);
    expect(rejected.status, show(rejected)).toBe(201);
    expect(rejected.body.meta, show(rejected)).toMatchObject({
      outcome: 'seed-failed', error: { code: 'definedSetEmpty' },
    });
    expect((await sets()).body.data).toHaveLength(1);
  });

  test('a deleted seed record is not recreated', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const bundle = bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'), [seed(name, 'one', { title: 'One' })]);
    expect((await install(request, files, bundle)).status).toBe(201);
    const [row] = await rows(request, name);
    await call(request, 'DELETE', `/api/${name}/${String(row?.id)}`);
    await install(request, files, bundle);
    expect(await rows(request, name)).toHaveLength(0);
  });

  test('seed references resolve by seed key', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name, ['title'], 'parent');
    const records: SeedRecord[] = [
      seed(name, 'parent', { title: 'Parent' }),
      { collection: name, key: 'child', attributes: { title: 'Child' }, relationships: { parent: { collection: name, key: 'parent' } } },
    ];
    const result = await install(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'), records));
    expect(result.status, show(result)).toBe(201);
    expect(result.body.meta).not.toMatchObject({ outcome: 'seed-failed' });
  });

  test('seeds reach a collection the bundle created', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const bundle = bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0'), [seed(name, 'one', { title: 'One' })]);
    expect((await install(request, files, bundle)).status).toBe(201);
    expect((await rows(request, name)).length).toBe(1);
  });

  test('a bundle installs without its seeds', async ({ request }) => {
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const result = await install(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0')));
    expect(result.status, show(result)).toBe(201);
    expect(await rows(request, name)).toHaveLength(0);
  });

  test('bundles need setup permissions', async ({ request }) => {
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    if (member === null) return;
    const name = uniqueName();
    const files = await sealedTree(request, name);
    const result = await planBundle(request, files, bundleOf(manifest(name.replaceAll('_', '-'), '1.0.0')), member);
    expect(result.status, show(result)).toBe(403);
  });

  test.describe('the CLI', () => {
    let root = '';
    test.beforeEach(async () => {
      root = await mkdtemp(join(tmpdir(), 'kn-p236-'));
    });
    test.afterEach(async () => {
      await rm(root, { recursive: true, force: true });
    });

    async function write(files: readonly TreeFile[]): Promise<string> {
      const tree = join(root, 'tree');
      for (const file of files) {
        await mkdir(dirname(join(tree, file.path)), { recursive: true });
        await writeFile(join(tree, file.path), file.content);
      }
      return tree;
    }

    test('pack is deterministic', async ({ request }) => {
      const name = uniqueName();
      const tree = await write(await sealedTree(request, name));
      const pack = (out: string) => kn(['config', 'bundle', 'pack', '--dir', tree, '--name', 'det', '--version', '1.0.0', '--out', out], null);
      expect((await pack(join(root, 'a.kn-bundle.tgz'))).code).toBe(0);
      expect((await pack(join(root, 'b.kn-bundle.tgz'))).code).toBe(0);
      const hash = async (path: string) => createHash('sha256').update(await readFile(path)).digest('hex');
      expect(await hash(join(root, 'a.kn-bundle.tgz'))).toBe(await hash(join(root, 'b.kn-bundle.tgz')));
    });

    test('the CLI imports a bundle', async ({ request }) => {
      const name = uniqueName();
      const tree = await write(await sealedTree(request, name));
      const bundle = join(root, 'x.kn-bundle.tgz');
      const out = join(root, 'plan.json');
      const bundleName = name.replaceAll('_', '-');
      expect((await kn(['config', 'bundle', 'pack', '--dir', tree, '--name', bundleName, '--version', '1.0.0', '--out', bundle], null)).code).toBe(0);
      const common = ['--base-url', admin.base, '--bundle', bundle, '--environment', 'default'];
      expect((await kn(['config', 'plan', ...common, '--out', out], admin.token)).code).toBe(0);
      expect((await kn(['config', 'apply', ...common, '--plan', out], admin.token)).code).toBe(0);
      expect((await call(request, 'GET', `/api/${name}`)).status).toBe(200);
    });
  });

  test('a sample installs into a new tenant and round-trips', async ({ request }) => {
    test.skip(emptyTenant === null, 'EMPTY_TOKEN is not set');
    test.skip(process.env.KN_SAMPLE_BUNDLE === undefined, 'KN_SAMPLE_BUNDLE is not set');
    if (emptyTenant === null || process.env.KN_SAMPLE_BUNDLE === undefined) return;
    const sample = process.env.KN_SAMPLE_BUNDLE;
    const common = ['--base-url', emptyTenant.base, '--bundle', sample, '--environment', 'default'];
    const root = await mkdtemp(join(tmpdir(), 'kn-p236-sample-'));
    const out = join(root, 'plan.json');
    try {
      const planned = await kn(['config', 'plan', ...common, '--out', out], emptyTenant.token);
      expect(planned.code, planned.stderr).toBe(0);
      const applied = await kn(['config', 'apply', ...common, '--plan', out], emptyTenant.token);
      expect(applied.code, applied.stderr).toBe(0);
      const again = await kn(['config', 'plan', ...common, '--detailed-exitcode'], emptyTenant.token);
      expect(again.code, again.stderr).toBe(0);
      // The unedited install exports nothing; a second plan is what must come back empty.
      expect((await plan(request, await exportTree(request, emptyTenant), {}, emptyTenant)).empty).toBe(true);
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  });
});
