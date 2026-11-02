/**
 * P2.04 — the `permissions` catalog (spec: kn-dev/specs/p2/04-profiles-permissions.md → The
 * `permissions` catalog; R17, C1). Status: run on a local stack, all passed (spec §9). Every case skips
 * until slice p2/04 is built. Environment: see ../support/authz.ts.
 */
import { expect, test } from '@playwright/test';
import {
  CORE_GRANTABLE,
  admin,
  call,
  createProfile,
  deactivateUser,
  expectError,
  grantSystem,
  list,
  moveUser,
  patch,
  post,
  profileId,
  remove,
  show,
  userOn,
} from '../support/authz';
import { forSlice } from '../support/slices';


/** What core's package ships for the two data permissions and the platform one (spec table). */
const DATA_ACTIONS: Readonly<Record<string, readonly string[]>> = {
  VIEW_ALL_DATA: ['read'],
  MODIFY_ALL_DATA: ['create', 'edit', 'delete'],
};

const CATEGORIES = [
  'Application Setup',
  'User & Group Management',
  'Automation & Workflows',
  'Data & Reporting',
  'Integration & API',
  'Platform',
];

test.describe('the permissions catalog', forSlice('p2/04'), () => {
  test("the catalog lists core's permissions", async ({ request }) => {
    // R17, C1: core's 15 grantable permissions and MANAGE_TENANTS, each labelled, described and
    // in one of the editor's categories; only the two data permissions grant data actions
    const rows = await list(request, admin, 'permissions');
    const byName = new Map(rows.map((row) => [String(row.attributes.name), row.attributes]));
    for (const name of [...CORE_GRANTABLE, 'MANAGE_TENANTS']) {
      const entry = byName.get(name);
      expect(entry, `${name} is in the catalog`).toBeDefined();
      expect(typeof entry?.displayName === 'string' && entry.displayName !== '', `${name}: displayName`).toBe(true);
      expect(typeof entry?.description === 'string' && entry.description !== '', `${name}: description`).toBe(true);
      expect(CATEGORIES, `${name}: category`).toContain(entry?.category);
      expect(entry?.dataActions ?? [], `${name}: dataActions`).toEqual(DATA_ACTIONS[name] ?? []);
    }
    expect(byName.get('API_ACCESS')?.displayName).toBe('API Access');
    expect(byName.get('MODIFY_ALL_DATA')?.category).toBe('Data & Reporting');
  });

  test('MANAGE_TENANTS is platform-only', async ({ request }) => {
    // C1: the one platformOnly entry of core's package
    const rows = await list(request, admin, 'permissions');
    const platformOnly = rows.filter((row) => row.attributes.platformOnly === true).map((row) => row.attributes.name);
    expect(platformOnly).toEqual(['MANAGE_TENANTS']);
  });

  test('the catalog is read-only', async ({ request }) => {
    // C1: only packages write it; the API answers 403 READ_ONLY_COLLECTION to every write
    const [entry] = await list(request, admin, 'permissions', { name: 'API_ACCESS' });
    expectError(
      await post(request, admin, 'permissions', { name: 'ACC_P204_CUSTOM', displayName: 'Custom', category: 'Platform' }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(await patch(request, admin, 'permissions', entry.id, { displayName: 'Changed' }), 403, 'READ_ONLY_COLLECTION');
    expectError(await remove(request, admin, 'permissions', entry.id), 403, 'READ_ONLY_COLLECTION');
    const [after] = await list(request, admin, 'permissions', { name: 'API_ACCESS' });
    expect(after.attributes.displayName).toBe('API Access');
  });

  test('every caller reads the catalog', async ({ playwright, request }) => {
    // C1: no readPermission; a caller with API_ACCESS alone reads every entry
    const profile = await createProfile(request);
    await grantSystem(request, profile, 'API_ACCESS');
    const { client, userId } = await userOn(playwright, request, profile, 'an API_ACCESS-only user');
    const listed = await call(request, client, 'GET', '/api/permissions?page[size]=200');
    expect(listed.status, show(listed)).toBe(200);
    const names = (listed.body.data as { attributes: { name: string } }[]).map((row) => row.attributes.name);
    expect(names).toEqual(expect.arrayContaining([...CORE_GRANTABLE, 'MANAGE_TENANTS']));
    await moveUser(request, userId, await profileId(request, 'Minimum Access'));
    await deactivateUser(request, userId);
    await remove(request, admin, 'profiles', profile);
  });
});
