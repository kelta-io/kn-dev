/** Draft P2/37 managed-by-git contracts. Real Next HTTP against a stack. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { admin, attributesOf, call, errorWithCode, isRecord, resourceId, show, uniqueName, type ApiResult, type Client } from '../support/api';
import { platformAdmin, tenantSlug } from '../support/platform';
import { bundleOf, manifest, planBundle } from '../support/bundle';
import { createCollection, describeCollection, dropCollection, type Built } from '../support/fixtures';
import { applyTree, authored, exportTree, withItem } from '../support/tree';
import { forSlice } from '../support/slices';

const KEY = 'config.managed-by-git';

/** Sets the tenant's mode through the settings API (spec p2/40 → Settings: `/api/admin/setting-values`). */
async function setMode(request: APIRequestContext, value: 'off' | 'warn' | 'block', client: Client = admin): Promise<ApiResult> {
  const found = await call(request, 'GET', `/api/admin/setting-values?filter[key]=${encodeURIComponent(KEY)}`, undefined, client);
  const row = Array.isArray(found.body.data)
    ? found.body.data.filter(isRecord).find((entry) => isRecord(entry.attributes) && entry.attributes.key === KEY && entry.attributes.scope === 'tenant')
    : undefined;
  if (row === undefined) {
    return call(request, 'POST', '/api/admin/setting-values', { data: { type: 'setting-values', attributes: { key: KEY, scope: 'tenant', value } } }, client);
  }
  const id = String(row.id);
  return call(request, 'PATCH', `/api/admin/setting-values/${id}`, { data: { type: 'setting-values', id, attributes: { value } } }, client);
}

/** API_BASE_URL's tenant id, as the platform admin's tenant list names it. */
async function tenantId(request: APIRequestContext, operator: Client): Promise<string> {
  const slug = tenantSlug();
  const tenants = await call(request, 'GET', `/api/admin/tenants?filter[slug]=${encodeURIComponent(slug)}&page[size]=200`, undefined, operator);
  expect(tenants.status, show(tenants)).toBe(200);
  const row = (Array.isArray(tenants.body.data) ? tenants.body.data.filter(isRecord) : []).find(
    (entry) => isRecord(entry.attributes) && entry.attributes.slug === slug,
  );
  if (row === undefined) throw new Error(`no tenant ${slug}: ${show(tenants)}`);
  return String(row.id);
}

/** Back to `off` by the break-glass route (`/api/admin/tenants/{id}/setting-values`), whatever a case left behind. */
async function reset(request: APIRequestContext): Promise<void> {
  if (platformAdmin === null) return;
  const id = await tenantId(request, platformAdmin);
  const values = `/api/admin/tenants/${id}/setting-values`;
  const found = await call(request, 'GET', `${values}?filter[key]=${encodeURIComponent(KEY)}`, undefined, platformAdmin);
  expect(found.status, show(found)).toBe(200);
  const row = (Array.isArray(found.body.data) ? found.body.data.filter(isRecord) : []).find(
    (entry) => isRecord(entry.attributes) && entry.attributes.key === KEY,
  );
  if (row === undefined) return;
  const result = await call(request, 'DELETE', `${values}/${String(row.id)}`, undefined, platformAdmin);
  expect(result.status, show(result)).toBe(204);
}

test.describe('managed by git', forSlice('p2/37'), () => {
  let built: Built;

  test.beforeAll(async ({ request }) => {
    built = await createCollection(request, ['title']);
  });
  test.afterEach(async ({ request }) => {
    await reset(request);
  });
  test.afterAll(async ({ request }) => {
    await dropCollection(request, built);
  });

  const write = (request: APIRequestContext) =>
    call(request, 'PATCH', `/api/collections/${built.id}`, {
      data: { type: 'collections', id: built.id, attributes: { description: uniqueName('direct') } },
    });

  test('block refuses a config write', async ({ request }) => {
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    errorWithCode(await write(request), 403, 'CONFIG_MANAGED_BY_GIT');
  });

  test('block refuses a delete and a revert', async ({ request }) => {
    await describeCollection(request, built, 'version to revert');
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    errorWithCode(await call(request, 'DELETE', `/api/collections/${built.id}?confirmDestructive=true`), 403, 'CONFIG_MANAGED_BY_GIT');
    const revert = await call(request, 'POST', `/api/collections/${built.id}/_revert`, {
      data: { type: 'metadata-reverts', attributes: { version: 1 } },
    });
    errorWithCode(revert, 403, 'CONFIG_MANAGED_BY_GIT');
  });

  test('off and warn allow it', async ({ request }) => {
    const off = await write(request);
    expect(off.status, show(off)).toBe(200);
    expect((await setMode(request, 'warn')).status).toBeLessThan(300);
    const warned = await write(request);
    expect(warned.status, show(warned)).toBe(200);
  });

  test('apply still works under block', async ({ request }) => {
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    const files = withItem(authored(await exportTree(request)), 'collections', built.name, (item) => {
      item.description = uniqueName('applied');
    });
    const result = await applyTree(request, files);
    expect(result.status, show(result)).toBe(201);
  });

  // R14: `list-views` declares `personalField: ownerId`, so a saved view of one's own is not
  // config; a shared view of the same type is.
  test('a personal item is exempt', async ({ request }) => {
    const view = (label: string) => ({
      data: {
        type: 'list-views',
        // A list view's `name` is `^[a-z][a-z0-9-]*$` (spec p2/28): no underscores.
        attributes: { name: uniqueName(label).replaceAll('_', '-'), displayName: 'Managed by git', columns: ['title'] },
        relationships: { collectionId: { data: { type: 'collections', id: built.id } } },
      },
    });
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    const mine = await call(request, 'POST', '/api/me/list-views', view('personal'));
    expect(mine.status, show(mine)).toBe(201);
    errorWithCode(await call(request, 'POST', '/api/list-views', view('shared')), 403, 'CONFIG_MANAGED_BY_GIT');
    const id = resourceId(mine);
    const removed = await call(request, 'DELETE', `/api/me/list-views/${id}`);
    expect(removed.status, show(removed)).toBe(204);
  });

  test('a bundle is refused under block', async ({ request }) => {
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    // A bundle's tree is sealed (spec p2/36): the export as it comes.
    const refused = await planBundle(request, await exportTree(request), bundleOf(manifest('any-bundle', '1.0.0')));
    errorWithCode(refused, 403, 'CONFIG_MANAGED_BY_GIT');
  });

  test('a tenant admin cannot leave block', async ({ request }) => {
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    errorWithCode(await setMode(request, 'off'), 403, 'CONFIG_MANAGED_BY_GIT');
  });

  test('a platform admin can', async ({ request }) => {
    test.skip(platformAdmin === null, 'PLATFORM_TOKEN is not set');
    expect((await setMode(request, 'block')).status).toBeLessThan(300);
    await reset(request);
    const direct = await write(request);
    expect(direct.status, show(direct)).toBe(200);
  });

  test('state counts changes since the last apply', async ({ request }) => {
    const files = withItem(authored(await exportTree(request)), 'collections', built.name, (item) => {
      item.description = uniqueName('applied');
    });
    expect((await applyTree(request, files)).status).toBe(201);
    await describeCollection(request, built, uniqueName('ui'));
    const state = await call(request, 'GET', '/api/admin/config/state');
    const attributes = attributesOf(state);
    expect(attributes.changesSinceApply).toBe(1);
    expect(attributes.lastApply).not.toBeNull();
  });
});
