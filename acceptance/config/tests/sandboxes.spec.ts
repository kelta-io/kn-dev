/**
 * Draft P6/03 sandboxes (kn-dev specs/p6/03-sandboxes.md): create, refresh, archive, admission and
 * the quota, through the parent's API. Real Next HTTP against a stack. The invitation and the
 * sandbox admin's first sign-in are acceptance/auth/tests/sandbox-admin.spec.ts.
 *
 * Every case archives the sandboxes it made: an archived sandbox does not count toward
 * `quota.max-sandboxes` (default 3), but its name and slug stay taken, so names are unique per run.
 */
import { expect, test } from '@playwright/test';
import { wire } from '../../support/wire';
import { admin, anonymous, attributesOf, call, errorWithCode, isRecord, member, patClient, show, type ApiResult } from '../support/api';
import { createCollection, dropCollection, type Built } from '../support/fixtures';
import { platformAdmin, tenantSlug } from '../support/platform';
import {
  SANDBOXES,
  activeSandbox,
  archive,
  archiveRaw,
  confirming,
  createRaw,
  createSandbox,
  ownEmail,
  readSandbox,
  reboundOf,
  refreshPlan,
  refreshPlanRaw,
  refreshRaw,
  sandboxName,
  secondAdmin,
  until,
} from '../support/sandboxes';
import { exportTree, step } from '../support/tree';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'serial' });

/** API_BASE_URL's tenant id, as the platform admin's tenant list names it. */
async function parentId(request: Parameters<typeof call>[0], operator: NonNullable<typeof platformAdmin>): Promise<string> {
  const slug = tenantSlug();
  const tenants = await call(request, 'GET', `/api/admin/tenants?filter[slug][eq]=${encodeURIComponent(slug)}`, undefined, operator);
  expect(tenants.status, show(tenants)).toBe(200);
  const found = (Array.isArray(tenants.body.data) ? tenants.body.data.filter(isRecord) : []).find(
    (entry) => isRecord(entry.attributes) && entry.attributes.slug === slug,
  );
  if (found === undefined) throw new Error(`no tenant ${slug}: ${show(tenants)}`);
  return String(found.id);
}

test.describe('P6.03 sandboxes', forSlice('p6/03'), () => {
  const made: string[] = [];
  const collections: Built[] = [];

  test.afterEach(async ({ request }) => {
    for (const id of made.splice(0)) await archive(request, id);
  });
  test.afterAll(async ({ request }) => {
    for (const built of collections) await dropCollection(request, built);
  });

  test.describe('create', () => {
    test('create answers at once and the row becomes ACTIVE', async ({ request }) => {
      const created = await createSandbox(request, { description: 'acceptance' });
      made.push(created.id);
      expect(created.attributes).toMatchObject({ name: created.name, status: 'PROVISIONING', copyConfig: true });
      expect(typeof created.attributes.sandboxTenantId).toBe('string');
      const active = await until(request, created.id, ['ACTIVE']);
      expect(typeof active.attributes.adminUserId).toBe('string');
      expect(typeof active.attributes.lastApplyId).toBe('string');
      expect(active.attributes.failure ?? null).toBeNull();
    });

    test('the answer holds no password', async ({ request }) => {
      const created = await createRaw(request, { name: sandboxName() });
      expect(created.status, show(created)).toBe(201);
      if (isRecord(created.body.data) && typeof created.body.data.id === 'string') made.push(created.body.data.id);
      expect(created.text).not.toMatch(/password|initialPassword|signInUrl/i);
      expect(created.headers['cache-control'] ?? '').toContain('no-store');
    });

    test("the slug is the parent's slug and the name", async ({ request }) => {
      const created = await createSandbox(request);
      made.push(created.id);
      expect(created.attributes.slug).toBe(`${tenantSlug()}--${created.name}`);
    });

    test("the sandbox is a tenant whose parent is the caller's", async ({ request }) => {
      test.skip(platformAdmin === null, 'needs PLATFORM_TOKEN');
      const operator = platformAdmin ?? admin;
      const created = await activeSandbox(request);
      made.push(created.id);
      const tenant = await call(request, 'GET', `/api/admin/tenants/${wire('tnt', String(created.attributes.sandboxTenantId))}`, undefined, operator);
      expect(tenant.status, show(tenant)).toBe(200);
      const attributes = isRecord(tenant.body.data) && isRecord(tenant.body.data.attributes) ? tenant.body.data.attributes : {};
      expect(attributes).toMatchObject({ slug: created.attributes.slug, status: 'ACTIVE' });
      expect(attributes.parentTenantId).toBe(await parentId(request, operator));
    });

    test('the platform admin finds the sandbox by its parent', async ({ request }) => {
      test.skip(platformAdmin === null, 'needs PLATFORM_TOKEN');
      const operator = platformAdmin ?? admin;
      const created = await activeSandbox(request);
      made.push(created.id);
      const parent = await parentId(request, operator);
      const children = await call(request, 'GET', `/api/admin/tenants?filter[parentTenantId][eq]=${parent}&page[size]=200`, undefined, operator);
      expect(children.status, show(children)).toBe(200);
      const ids = (Array.isArray(children.body.data) ? children.body.data.filter(isRecord) : []).map((row) => row.id);
      expect(ids).toContain(wire('tnt', String(created.attributes.sandboxTenantId)));
    });

    test('a new sandbox plans empty against the parent', async ({ request }) => {
      const created = await activeSandbox(request);
      made.push(created.id);
      const planned = await refreshPlan(request, created.id);
      expect(planned.empty, JSON.stringify(planned.steps.map((s) => [s.action, s.type, s.key]))).toBe(true);
      expect(planned.attributes.excludedTypes).toEqual(['auth-methods']);
      // The configured list plus every `sandboxInherit` key (C4, C10): the platform writes those, so
      // a refresh neither compares nor binds them. Seeded on the two protected collection limits.
      expect(planned.attributes.excludedSettings).toEqual([
        'config.managed-by-git',
        'quota.max-collections',
        'quota.max-fields-per-collection',
      ]);
    });

    test("the sandbox row is not in the parent's export", async ({ request }) => {
      const created = await activeSandbox(request);
      made.push(created.id);
      const files = await exportTree(request);
      expect(files.some((file) => file.path.includes('sandboxes'))).toBe(false);
      expect(files.some((file) => file.content.includes(String(created.attributes.sandboxTenantId)))).toBe(false);
    });

    test('a used name is refused with the sandbox it conflicts with', async ({ request }) => {
      const first = await createSandbox(request);
      made.push(first.id);
      const again = await createRaw(request, { name: first.name });
      const error = errorWithCode(again, 409, 'unique');
      expect(error.source?.pointer).toBe('/data/attributes/name');
      expect(error.meta?.conflicting).toMatchObject({ id: first.id, name: first.name });
    });

    test('a name that does not fit the slug is refused', async ({ request }) => {
      const long = `a${'b'.repeat(70)}`;
      const result = await createRaw(request, { name: long });
      expect(result.status, show(result)).toBe(400);
      const errors = Array.isArray(result.body.errors) ? result.body.errors.filter(isRecord) : [];
      expect(errors.some((e) => isRecord(e.source) && e.source.pointer === '/data/attributes/name')).toBe(true);
    });

    test('the longest name that fits is accepted', async ({ request }) => {
      const room = 61 - tenantSlug().length;
      const name = `a${Date.now().toString(36)}`.padEnd(room, 'z');
      const created = await createRaw(request, { name, copyConfig: false });
      expect(created.status, show(created)).toBe(201);
      if (isRecord(created.body.data) && typeof created.body.data.id === 'string') made.push(created.body.data.id);
      expect(String(attributesOf(created).slug)).toHaveLength(63);
      const over = await createRaw(request, { name: `${name}z` });
      expect(over.status, show(over)).toBe(400);
      const errors = Array.isArray(over.body.errors) ? over.body.errors.filter(isRecord) : [];
      expect(errors.some((e) => isRecord(e.source) && e.source.pointer === '/data/attributes/name')).toBe(true);
    });

    test('a plain tenant cannot take a sandbox slug', async ({ request }) => {
      test.skip(platformAdmin === null, 'needs PLATFORM_TOKEN');
      const slug = `${tenantSlug()}--${sandboxName()}`;
      const result = await call(request, 'POST', '/api/admin/tenants', {
        data: { type: 'tenants', attributes: { slug, name: 'Sandbox slug', edition: 'PROFESSIONAL', adminEmail: `acc-p603-${Date.now()}@example.com` } },
      }, platformAdmin ?? admin);
      const error = errorWithCode(result, 400, 'reserved');
      expect(error.source?.pointer).toBe('/data/attributes/slug');
    });

    test('a name that is not already a slug suffix is refused', async ({ request }) => {
      for (const name of ['Dev Box', 'dev--box', '-dev', 'dev-', 'DEV']) {
        const result = await createRaw(request, { name });
        expect(result.status, `${name}: ${show(result)}`).toBe(400);
      }
    });

    test('an empty sandbox refreshes into a copy', async ({ request }) => {
      const created = await activeSandbox(request, { copyConfig: false });
      made.push(created.id);
      const planned = await refreshPlan(request, created.id);
      expect(planned.empty).toBe(false);
      expect(planned.steps.every((s) => s.action === 'create' || s.action === 'update' || s.destructive === true)).toBe(true);
      const applied = await refreshRaw(request, created.id, confirming(planned, true));
      expect(applied.status, show(applied)).toBe(200);
      expect((await refreshPlan(request, created.id)).empty).toBe(true);
    });
  });

  test.describe('refresh', () => {
    test('a parent change shows in the plan and applies', async ({ request }) => {
      const created = await activeSandbox(request);
      made.push(created.id);
      const built = await createCollection(request, ['title']);
      collections.push(built);
      const planned = await refreshPlan(request, created.id);
      expect(step(planned, 'create', 'collections', built.name), 'the new collection is a create').toBeDefined();
      const applied = await refreshRaw(request, created.id, confirming(planned));
      expect(applied.status, show(applied)).toBe(200);
      expect((await refreshPlan(request, created.id)).empty).toBe(true);
      const row = await readSandbox(request, created.id);
      expect(row.attributes.lastApplyId).not.toBe(created.attributes.lastApplyId);
    });

    test('a parent deletion is a destructive delete in the sandbox and needs consent', async ({ request }) => {
      const built = await createCollection(request, ['title']);
      const created = await activeSandbox(request);
      made.push(created.id);
      await dropCollection(request, built);
      const planned = await refreshPlan(request, created.id);
      const removal = step(planned, 'delete', 'collections', built.name);
      expect(removal?.destructive).toBe(true);
      errorWithCode(await refreshRaw(request, created.id, confirming(planned)), 409, 'DESTRUCTIVE_NOT_ALLOWED');
      const applied = await refreshRaw(request, created.id, confirming(planned, true));
      expect(applied.status, show(applied)).toBe(200);
    });

    test('a parent change after the plan makes it stale', async ({ request }) => {
      const created = await activeSandbox(request);
      made.push(created.id);
      const planned = await refreshPlan(request, created.id);
      collections.push(await createCollection(request, ['title']));
      const stale = errorWithCode(await refreshRaw(request, created.id, confirming(planned)), 409, 'PLAN_STALE');
      expect(typeof stale.meta?.currentPlanDigest).toBe('string');
    });

    test('a plan writes nothing', async ({ request }) => {
      const created = await activeSandbox(request);
      made.push(created.id);
      collections.push(await createCollection(request, ['title']));
      const first = await refreshPlan(request, created.id);
      const second = await refreshPlan(request, created.id);
      expect(second.digest).toBe(first.digest);
      expect((await readSandbox(request, created.id)).attributes.lastApplyId).toBe(created.attributes.lastApplyId);
    });

    test('a runAs naming a parent user is rebound to the owner', async ({ request }) => {
      test.skip(member === null, 'needs MEMBER_TOKEN');
      const memberEmail = await ownEmail(request, member ?? admin);
      const name = sandboxName('acc-flow');
      const flow = await call(request, 'POST', '/api/flows', {
        data: {
          type: 'flows',
          attributes: {
            name,
            displayName: 'Sandbox rebinding',
            active: false,
            trigger: { type: 'manual', config: {} },
            definition: { startAt: 'Done', states: { Done: { type: 'pass', result: { ok: true }, resultPath: '$.result', end: true } } },
            runAs: memberEmail,
          },
        },
      });
      expect(flow.status, show(flow)).toBe(201);
      const flowId = isRecord(flow.body.data) ? String(flow.body.data.id) : '';
      try {
        const created = await activeSandbox(request);
        made.push(created.id);
        const planned = await refreshPlan(request, created.id);
        expect(planned.empty).toBe(true);
        const fresh = await createSandbox(request, { copyConfig: false });
        made.push(fresh.id);
        await until(request, fresh.id, ['ACTIVE']);
        expect(reboundOf(await refreshPlan(request, fresh.id))).toContainEqual({ type: 'flows', key: name, path: '/runAs' });
      } finally {
        await call(request, 'DELETE', `/api/flows/${flowId}`);
      }
    });
  });

  test.describe('owner', () => {
    test('only the owner refreshes', async ({ request }) => {
      test.skip(secondAdmin === null, 'needs SECOND_ADMIN_TOKEN');
      const other = secondAdmin ?? admin;
      const created = await activeSandbox(request);
      made.push(created.id);
      errorWithCode(await refreshPlanRaw(request, created.id, other), 403, 'SANDBOX_OWNER_REQUIRED');
      const planned = await refreshPlan(request, created.id);
      errorWithCode(await refreshRaw(request, created.id, confirming(planned), other), 403, 'SANDBOX_OWNER_REQUIRED');
      const listed = await call(request, 'GET', `${SANDBOXES}/${created.id}`, undefined, other);
      expect(listed.status, 'any admin still reads the row').toBe(200);
    });
  });

  test.describe('admission', () => {
    test('a member without MANAGE_SANDBOXES is refused', async ({ request }) => {
      test.skip(member === null, 'needs MEMBER_TOKEN');
      const client = member ?? admin;
      for (const result of [
        await call(request, 'GET', SANDBOXES, undefined, client),
        await createRaw(request, { name: sandboxName() }, client),
      ]) {
        errorWithCode(result, 403, 'FORBIDDEN');
      }
    });

    test('anonymous is refused', async ({ request }) => {
      expect((await call(request, 'GET', SANDBOXES, undefined, anonymous)).status).toBe(401);
      expect((await createRaw(request, { name: sandboxName() }, anonymous)).status).toBe(401);
    });

    test('a PAT cannot create, plan, refresh or archive', async ({ request }) => {
      test.skip(patClient === null, 'needs PAT_TOKEN');
      const pat = patClient ?? admin;
      errorWithCode(await createRaw(request, { name: sandboxName() }, pat), 403, 'SANDBOX_NEEDS_SESSION');
      const created = await activeSandbox(request);
      made.push(created.id);
      errorWithCode(await refreshPlanRaw(request, created.id, pat), 403, 'SANDBOX_NEEDS_SESSION');
      const planned = await refreshPlan(request, created.id);
      errorWithCode(await refreshRaw(request, created.id, confirming(planned), pat), 403, 'SANDBOX_NEEDS_SESSION');
      errorWithCode(await archiveRaw(request, created.id, pat), 403, 'SANDBOX_NEEDS_SESSION');
    });

    test('a PAT can list', async ({ request }) => {
      test.skip(patClient === null, 'needs PAT_TOKEN');
      const listed = await call(request, 'GET', SANDBOXES, undefined, patClient ?? admin);
      expect(listed.status, show(listed)).toBe(200);
    });
  });

  test.describe('quota', () => {
    test('the quota counts sandboxes that are not archived', async ({ request }) => {
      const live: string[] = [];
      let refused: ApiResult | undefined;
      while (refused === undefined) {
        const result = await createRaw(request, { name: sandboxName(), copyConfig: false });
        if (result.status !== 201) {
          refused = result;
          break;
        }
        if (isRecord(result.body.data)) live.push(String(result.body.data.id));
        expect(live.length, 'the default limit is small').toBeLessThanOrEqual(20);
      }
      errorWithCode(refused as ApiResult, 409, 'QUOTA_EXCEEDED');
      const first = live[0];
      expect(first, 'the limit allows one sandbox').toBeDefined();
      await archive(request, first);
      const after = await createRaw(request, { name: sandboxName(), copyConfig: false });
      expect(after.status, show(after)).toBe(201);
      if (isRecord(after.body.data)) live.push(String(after.body.data.id));
      for (const id of live.slice(1)) await archive(request, id);
    });
  });

  test.describe('lifecycle', () => {
    test('refresh and archive wait while provisioning', async ({ request }) => {
      const created = await createSandbox(request);
      made.push(created.id);
      const row = await readSandbox(request, created.id);
      // Best effort: a fast stack finishes the run before the read. kn-core's
      // refresh_and_archive_are_busy_while_provisioning holds the rule.
      test.skip(row.attributes.status !== 'PROVISIONING', 'the provision run already finished');
      errorWithCode(await refreshPlanRaw(request, created.id), 409, 'SANDBOX_BUSY');
      errorWithCode(await archiveRaw(request, created.id), 409, 'SANDBOX_BUSY');
    });
  });

  test.describe('archive', () => {
    test('archive decommissions the sandbox', async ({ request }) => {
      const created = await activeSandbox(request);
      const archiving = await archiveRaw(request, created.id);
      expect(archiving.status, show(archiving)).toBe(202);
      const archived = await until(request, created.id, ['ARCHIVED']);
      expect(typeof archived.attributes.archivedAt).toBe('string');
      errorWithCode(await refreshPlanRaw(request, created.id), 409, 'SANDBOX_ARCHIVED');
      errorWithCode(await archiveRaw(request, created.id), 409, 'SANDBOX_ARCHIVED');
      if (platformAdmin !== null) {
        const tenant = await call(request, 'GET', `/api/admin/tenants/${wire('tnt', String(created.attributes.sandboxTenantId))}`, undefined, platformAdmin);
        expect(isRecord(tenant.body.data) && isRecord(tenant.body.data.attributes) ? tenant.body.data.attributes.status : null).toBe('DECOMMISSIONED');
      }
    });

    test('an archived name stays taken', async ({ request }) => {
      const created = await activeSandbox(request);
      await archive(request, created.id);
      const again = await createRaw(request, { name: created.name });
      const error = errorWithCode(again, 409, 'unique');
      expect(error.meta?.conflicting).toMatchObject({ id: created.id, status: 'ARCHIVED' });
      const listed = await call(request, 'GET', `${SANDBOXES}?filter[status][eq]=ARCHIVED&page[size]=200`);
      expect(listed.status, show(listed)).toBe(200);
      expect((Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : []).map((r) => r.id)).toContain(created.id);
    });

    test('delete is not allowed', async ({ request }) => {
      const created = await createSandbox(request, { copyConfig: false });
      made.push(created.id);
      expect((await call(request, 'DELETE', `${SANDBOXES}/${created.id}`)).status).toBe(405);
      const patched = await call(request, 'PATCH', `${SANDBOXES}/${created.id}`, {
        data: { type: 'sandboxes', id: created.id, attributes: { name: sandboxName() } },
      });
      errorWithCode(patched, 400, 'immutable');
      const described = await call(request, 'PATCH', `${SANDBOXES}/${created.id}`, {
        data: { type: 'sandboxes', id: created.id, attributes: { description: 'changed' } },
      });
      expect(described.status, show(described)).toBe(200);
    });
  });
});
