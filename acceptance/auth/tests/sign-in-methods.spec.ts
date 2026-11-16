/**
 * P5/02 sign-in methods: the config type `auth-methods` (specs/p5/02-sign-in-methods.md → The
 * config type, §3 C1–C5, C13, C14). Kelta Next only.
 */
import { expect, test } from '@playwright/test';
import {
  admin, api, attrs, exportedTree, expectRefused, planTree, withPasswordFile, isRecord, jsonapi, member, passwordMethod, patchRow, rowBy, rows, show,
  tenantB, Undo, unique, type Json,
} from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

const TYPE = 'auth-methods';

test.describe.configure({ mode: 'default' });

test.describe('P5.02 sign-in methods', forSlice('p5/02'), () => {
  const undo = new Undo();
  test.beforeEach(() => { test.skip(process.env.ALLOW_MUTATION !== '1', 'the cases change tenant A\'s sign-in methods, theme and copy: set ALLOW_MUTATION=1'); });
  test.afterEach(async () => { await undo.run(); });

  /** An unmodified packaged row is not in the tree (spec p2/31 inTree): label it first, with undo. */
  async function inTree(request: Parameters<typeof passwordMethod>[0]): Promise<void> {
    const row = await passwordMethod(request);
    const id = String(row.id);
    const changed = await patchRow(request, TYPE, id, { label: `Acceptance ${unique('tree')}` });
    expect(changed.status, show(changed)).toBe(200);
    undo.add(async () => { expect((await patchRow(request, TYPE, id, { label: attrs(row).label ?? null })).status).toBe(200); });
  }

  test('a tenant starts with the seeded password method', async ({ request }) => {
    const row = attrs(await passwordMethod(request));
    expect(row).toMatchObject({
      name: 'password', kind: 'password', position: 100, enabled: true, userTypes: ['INTERNAL', 'PORTAL'], mfa: { required: 'never' },
    });
    expect(row.label ?? null).toBeNull();
    expect(row.provider ?? null).toBeNull();
  });

  test('the config type is served with its schema', async ({ request }) => {
    const reply = await api(request, 'GET', `/api/admin/config/types/${TYPE}`);
    expect(reply.status, show(reply)).toBe(200);
    const text = JSON.stringify(reply.body);
    for (const field of ['name', 'kind', 'label', 'position', 'enabled', 'userTypes', 'provider', 'mfa']) {
      expect(text, `the schema names ${field}`).toContain(`"${field}"`);
    }
    expect(text).toContain('"password"');
  });

  test('a kind no code serves is refused', async ({ request }) => {
    for (const kind of ['smoke-signal', 'saml']) {
      const reply = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, { name: unique('acc-kind'), kind, position: 10 }));
      expectRefused(reply, 400, undefined, '/data/attributes/kind');
    }
  });

  test('an MFA rule no code serves is refused', async ({ request }) => {
    test.skip(sliceBuilt('p5/05'), 'slice p5/05 serves every MFA rule; its cases replace this one');
    const row = await passwordMethod(request);
    for (const mfa of [{ required: 'always' }, { required: 'profiles', profiles: ['System Administrator'] }]) {
      const reply = await patchRow(request, TYPE, String(row.id), { mfa });
      expectRefused(reply, 400, 'AUTH_METHOD_NOT_SERVED', '/data/attributes/mfa/required');
    }
    expect(attrs(await passwordMethod(request)).mfa).toEqual({ required: 'never' });
  });

  test('malformed rows are refused', async ({ request }) => {
    const row = await passwordMethod(request);
    const id = String(row.id);
    const cases: Array<[Json, string]> = [
      [{ position: -1 }, '/data/attributes/position'],
      [{ position: 1000 }, '/data/attributes/position'],
      [{ userTypes: [] }, '/data/attributes/userTypes'],
      [{ userTypes: ['INTERNAL', 'INTERNAL'] }, '/data/attributes/userTypes'],
      [{ userTypes: ['ROBOT'] }, '/data/attributes/userTypes/0'],
      [{ provider: 'acc-provider' }, '/data/attributes/provider'],
      [{ mfa: { required: 'never', extra: true } }, '/data/attributes/mfa'],
      [{ mfa: {} }, '/data/attributes/mfa'],
      [{ label: 'x'.repeat(101) }, '/data/attributes/label'],
      [{ kind: 'password', name: 'renamed' }, '/data/attributes/name'],
    ];
    for (const [attributes, pointer] of cases) {
      const reply = await patchRow(request, TYPE, id, attributes);
      expect(reply.status, `${JSON.stringify(attributes)}: ${show(reply)}`).toBeGreaterThanOrEqual(400);
      expect(reply.status).toBeLessThan(500);
      expect(reply.body.data).toBeUndefined();
      expect(JSON.stringify(reply.body.errors), `a pointer at ${pointer}`).toContain(pointer);
    }
    const name = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, { name: 'Not A Name', kind: 'password', position: 10 }));
    expectRefused(name, 400, undefined, '/data/attributes/name');
    expect(attrs(await passwordMethod(request))).toMatchObject({ position: 100, userTypes: ['INTERNAL', 'PORTAL'], mfa: { required: 'never' } });
  });

  test('the last internal method cannot be disabled or deleted', async ({ request }) => {
    const row = await passwordMethod(request);
    const id = String(row.id);
    const disabled = await patchRow(request, TYPE, id, { enabled: false });
    expectRefused(disabled, 409, 'AUTH_METHODS_LOCKOUT');
    const deleted = await api(request, 'DELETE', `/api/${TYPE}/${id}`);
    expectRefused(deleted, 409, 'AUTH_METHODS_LOCKOUT');
    expect(attrs(await passwordMethod(request)).enabled).toBe(true);
  });

  test('a second password row is a duplicate', async ({ request }) => {
    const before = rows(await api(request, 'GET', `/api/${TYPE}?page[size]=100`)).length;
    const reply = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, { name: unique('acc-password'), kind: 'password', position: 10 }));
    expectRefused(reply, 409, 'AUTH_METHOD_DUPLICATE');
    const errors = Array.isArray(reply.body.errors) ? reply.body.errors.filter(isRecord) : [];
    expect(errors.map((e) => (isRecord(e.meta) ? e.meta.existing : undefined))).toContain('password');
    expect(rows(await api(request, 'GET', `/api/${TYPE}?page[size]=100`)).length, 'the refusal wrote no row').toBe(before);
  });

  test('every change is in the config history', async ({ request }) => {
    const row = await passwordMethod(request);
    const id = String(row.id);
    const label = `Acceptance ${unique('label')}`;
    const changed = await patchRow(request, TYPE, id, { label });
    expect(changed.status, show(changed)).toBe(200);
    undo.add(async () => { expect((await patchRow(request, TYPE, id, { label: attrs(row).label ?? null })).status).toBe(200); });
    const audit = rows(await api(request, 'GET', `/api/admin/config/audit?filter[configType][eq]=${TYPE}&filter[recordUUID][eq]=${id}`));
    expect(audit.length).toBeGreaterThanOrEqual(1);
    expect(attrs(audit[0] as Json).configType).toBe(TYPE);
    expect(attrs(audit[0] as Json).changedFields).toContain('label');
  });

  test('the type round-trips through the config tree', async ({ request }) => {
    await inTree(request);
    const files = await exportedTree(request);
    const item = files.find((file) => file.path.startsWith(`${TYPE}/`) && file.path.includes('password'));
    expect(item, 'the tree holds the password method').toBeDefined();
    expect(JSON.parse(item?.content ?? '{}')).toMatchObject({ kind: 'password', userTypes: ['INTERNAL', 'PORTAL'] });
    const planned = await planTree(request, files);
    expect(planned.status, show(planned)).toBe(200);
    expect(attrs(planned.body.data as Json).empty).toBe(true);
  });

  test('a plan that disables the last method is blocked', async ({ request }) => {
    await inTree(request);
    const planned = await planTree(request, withPasswordFile(await exportedTree(request), (item) => ({ ...item, enabled: false })));
    expect(planned.status, show(planned)).toBe(200);
    const steps = (Array.isArray(attrs(planned.body.data as Json).steps) ? attrs(planned.body.data as Json).steps as unknown[] : []).filter(isRecord);
    const step = steps.find((entry) => entry.type === TYPE);
    expect(step, 'the plan has a step for the method').toBeDefined();
    expect(step?.blocked, 'the lockout shows at plan time').toBe(true);
    expect(JSON.stringify(planned.body)).toContain('AUTH_METHODS_LOCKOUT');
    expect(attrs(await passwordMethod(request)).enabled).toBe(true);
  });

  test('changing an access attribute is an access step', async ({ request }) => {
    await inTree(request);
    const files = await exportedTree(request);
    const accessOf = (planned: Awaited<ReturnType<typeof planTree>>) => {
      const value = attrs(planned.body.data as Json).access;
      return Array.isArray(value) ? value : [];
    };
    const position = await planTree(request, withPasswordFile(files, (item) => ({ ...item, position: 101 })));
    expect(position.status, show(position)).toBe(200);
    expect(accessOf(position), 'position is not an access attribute').toEqual([]);
    // `enabled` is an access attribute (C3). The plan is blocked by the lockout guard as well,
    // and still lists the step as an access change.
    const disabling = await planTree(request, withPasswordFile(files, (item) => ({ ...item, enabled: false })));
    expect(disabling.status, show(disabling)).toBe(200);
    expect(JSON.stringify(accessOf(disabling)), 'enabled is an access attribute').toContain(TYPE);
  });

  test('a member cannot read or write sign-in methods', async ({ request }) => {
    const client = member();
    const row = await passwordMethod(request);
    for (const reply of [
      await api(request, 'GET', `/api/${TYPE}/${String(row.id)}`, undefined, client),
      await patchRow(request, TYPE, String(row.id), { position: 5 }, client),
      await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, { name: unique('acc-member'), kind: 'password', position: 1 }), client),
    ]) {
      expect([403, 404], show(reply)).toContain(reply.status);
      expect(reply.body.data).toBeUndefined();
    }
    expect(attrs(await passwordMethod(request)).position).toBe(100);
  });

  test("another tenant's method is not found", async ({ request }) => {
    const other = tenantB();
    const row = await passwordMethod(request);
    expectRefused(await api(request, 'GET', `/api/${TYPE}/${String(row.id)}`, undefined, other), 404, 'NOT_FOUND');
    const own = await rowBy(request, TYPE, 'name', 'password', other);
    expect(own?.id, 'tenant B has its own seeded row').not.toBe(row.id);
  });

  test("an admin's manifest lists the setup page and a member's does not", async ({ request }) => {
    const routeNames = async (client = admin()) => {
      const reply = await api(request, 'GET', '/api/ui/manifest', undefined, client);
      expect(reply.status, show(reply)).toBe(200);
      return (Array.isArray(reply.body.included) ? reply.body.included : []).filter(isRecord)
        .filter((row) => row.type === 'ui-routes').map((row) => attrs(row).name);
    };
    expect(await routeNames()).toEqual(expect.arrayContaining(['core.auth-methods', 'core.auth-methods.new', 'core.auth-methods.edit']));
    expect(await routeNames(member())).not.toContain('core.auth-methods');
  });
});
