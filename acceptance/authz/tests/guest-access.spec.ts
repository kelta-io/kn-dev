/** P2.25 draft executable contract. Not implemented or runtime evidence. See specs/p2/25-owner-scope-caller-guest.md. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  READ, admin, call, createCollection, eventually, expectError, grantField, grantObject, list, post, remove, resourceOf, resourcesOf, show,
  uniqueName, type ApiResult, type UserCollection,
} from '../support/authz';
import {
  GUEST_CALLS, anonymous, cleanUp, grantGuest, guestProfile, ownedCollection, setGuestBudget, setGuestBudgets, setOwnerScope,
} from '../support/owner';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

const MISSING_CREDENTIAL = 'Missing Authorization header';

/** The one refusal an anonymous caller gets: the edge's own body, whatever was asked. */
function expectSignIn(result: ApiResult): void {
  expect(result.status, show(result)).toBe(401);
  const [error] = result.body.errors as { code: string; detail: string }[];
  expect(error).toMatchObject({ code: 'UNAUTHORIZED', detail: MISSING_CREDENTIAL });
}

/**
 * An anonymous GET once the edge that answers is open. Each `kn` replica runs its own edge, and a
 * grant or budget edit closes the tenant on each for a moment (`503`), so one replica can answer
 * while the other is still closed (gate 42823995127, all-in-one: a 401, then a 503). No case of
 * this file expects an anonymous `503`.
 */
function anonymousGet(request: APIRequestContext, path: string): Promise<ApiResult> {
  return eventually(`${path} answers an anonymous caller`, async () => {
    const result = await call(request, anonymous, 'GET', path);
    return result.status === 503 ? null : result;
  });
}

async function withGrant(
  request: APIRequestContext,
  collection: UserCollection,
  crud: Parameters<typeof grantGuest>[2],
  work: () => Promise<void>,
): Promise<void> {
  const grant = await grantGuest(request, collection, crud);
  try { await work(); } finally {
    await remove(request, admin, 'profile-object-permissions', grant);
  }
}

// Guest admission is per tenant, and the cases below turn it on and off.
test.describe.configure({ mode: 'serial' });

test.describe('guest budgets', forSlice('p2/18'), () => {
  test('a grant alone stays 401 until both budgets are set', async ({ request }) => {
    const open = await ownedCollection(request, 'NONE');
    await setGuestBudgets(request, null);
    const grant = await grantObject(request, await guestProfile(request), open.id, READ);
    try {
      // A grant edit closes the tenant's snapshot for a moment, and a closed tenant answers `503`.
      await eventually('the grant is seen', async () =>
        (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 401);
      expectSignIn(await anonymousGet(request, `/api/${open.name}`));
      await setGuestBudget(request, GUEST_CALLS, 100_000);
      // A budget write reloads the tenant's view: an anonymous request on the miss answers `503
      // RATE_LIMIT_UNAVAILABLE` and never waits (spec p2/18 → Guests, step 2).
      await eventually('the budget is seen', async () =>
        (await call(request, anonymous, 'GET', `/api/${open.name}`)).status !== 503);
      expectSignIn(await anonymousGet(request, `/api/${open.name}`));
      await setGuestBudgets(request);
      await eventually('both budgets open guests', async () =>
        (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 200);
    } finally {
      await remove(request, admin, 'profile-object-permissions', grant);
      await cleanUp(request, { collections: [open] });
    }
  });

  test('a spent guest budget is 429 and a member still works', async ({ request }) => {
    const open = await ownedCollection(request, 'NONE');
    try {
      await withGrant(request, open, READ, async () => {
        await setGuestBudget(request, GUEST_CALLS, 1);
        await eventually('the budget runs out', async () =>
          (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 429);
        const spent = await call(request, anonymous, 'GET', `/api/${open.name}`);
        expect(spent.status, show(spent)).toBe(429);
        const member = await call(request, admin, 'GET', `/api/${open.name}`);
        expect(member.status, show(member)).toBe(200);
      });
    } finally {
      await setGuestBudgets(request);
      await cleanUp(request, { collections: [open] });
    }
  });

  test('clearing a guest budget closes guests', async ({ request }) => {
    const open = await ownedCollection(request, 'NONE');
    try {
      await withGrant(request, open, READ, async () => {
        await setGuestBudget(request, GUEST_CALLS, null);
        await eventually('guests close', async () =>
          (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 401);
      });
    } finally {
      await setGuestBudgets(request);
      await cleanUp(request, { collections: [open] });
    }
  });
});

test.describe('guest access draft', forSlice('p2/25'), () => {
  test('a tenant with no guest grant answers 401 to an anonymous caller', async ({ request }) => {
    expectSignIn(await anonymousGet(request, '/api/collections'));
  });

  test('a guest gets exactly the Guest grants', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    const closed = await createCollection(request, ['title'], uniqueName('acc_p225c'));
    try {
      const row = await post(request, admin, open.name, { title: 'public row' });
      await post(request, admin, closed.name, { title: 'private row' });
      await withGrant(request, open, READ, async () => {
        const rows = await call(request, anonymous, 'GET', `/api/${open.name}`);
        expect(resourcesOf(rows).map((r) => r.id)).toEqual([resourceOf(row).id]);
        expectSignIn(await anonymousGet(request, `/api/${closed.name}`));
        expectSignIn(await post(request, anonymous, open.name, { title: 'anonymous' }));
      });
    } finally { await cleanUp(request, { collections: [open, closed] }); }
  });

  test('a bad credential never falls back to guest', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      await withGrant(request, open, READ, async () => {
        const bad = await call(request, { ...anonymous, token: 'not-a-token' }, 'GET', `/api/${open.name}`);
        expect(bad.status, show(bad)).toBe(401);
        const url = `${anonymous.base}/api/${open.name}`;
        const scheme = await request.fetch(url, { headers: { Authorization: 'Basic abc' }, failOnStatusCode: false });
        expect(scheme.status()).toBe(401);
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('a tenant header selects nothing', async ({ request }) => {
    const origin = new URL(anonymous.base).origin;
    const reply = await request.fetch(`${origin}/api/collections`, {
      headers: { 'X-Tenant-Slug': new URL(anonymous.base).pathname.split('/')[1] ?? '', Accept: 'application/vnd.api+json' },
      failOnStatusCode: false,
    });
    expect([401, 404]).toContain(reply.status());
  });

  test('a guest reads a granted collection', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      const row = await post(request, admin, open.name, { title: 'public row' });
      await withGrant(request, open, READ, async () => {
        const id = resourceOf(row).id;
        expect((await call(request, anonymous, 'GET', `/api/${open.name}/${id}`)).status).toBe(200);
        const sparse = await call(request, anonymous, 'GET', `/api/${open.name}?fields[${open.name}]=title`);
        expect(resourcesOf(sparse)[0]?.attributes.title).toBe('public row');
        expect((await call(request, anonymous, 'GET', `/api/${open.name}/_aggregate?groupBy=title`)).status).toBe(200);
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('a guest reads nothing on an owner-scoped collection unless reads are open', async ({ request }) => {
    const scoped = await ownedCollection(request, 'ALL');
    const open = await ownedCollection(request, 'ALL', false);
    const control = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      await post(request, admin, scoped.name, { title: 'row' });
      await post(request, admin, open.name, { title: 'row' });
      const grants = [
        await grantGuest(request, control, READ),
        await guestGrantNoWait(request, scoped),
        await guestGrantNoWait(request, open),
      ];
      try {
        await eventually('reads-open grant reaches the edge', async () => (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 200);
        expectSignIn(await anonymousGet(request, `/api/${scoped.name}`));
      } finally {
        for (const grant of grants) await remove(request, admin, 'profile-object-permissions', grant);
      }
    } finally { await cleanUp(request, { collections: [scoped, open, control] }); }
  });

  test('every refusal is the same 401', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    const closed = await createCollection(request, ['title'], uniqueName('acc_p225c'));
    try {
      await withGrant(request, open, READ, async () => {
        for (const url of [`/api/${closed.name}`, `/api/${uniqueName('acc_none')}`, '/api/users', '/api/profiles', '/api/me', '/api/admin/settings']) {
          expectSignIn(await anonymousGet(request, url));
        }
      });
    } finally { await cleanUp(request, { collections: [open, closed] }); }
  });

  test('Guest cannot be granted a system collection', async ({ request }) => {
    const profiles = await list(request, admin, 'collections', { name: 'profiles' });
    const refused = await post(request, admin, 'profile-object-permissions', {
      profileId: await guestProfile(request), collectionId: profiles[0]?.id, canCreate: false, canRead: true, canEdit: false, canDelete: false,
    });
    expectError(refused, 400, 'VALIDATION_FAILED');
  });

  test('a guest creates through a create-only grant and sees only type and id', async ({ request }) => {
    const form = await createCollection(request, ['title'], uniqueName('acc_p225f'));
    try {
      await withGrant(request, form, { canCreate: true }, async () => {
        let created: ApiResult | undefined;
        await eventually('the create grant reaches the edge', async () => {
          created = await post(request, anonymous, form.name, { title: 'from a form' });
          return created.status === 201;
        });
        expect(resourceOf(created!).attributes ?? {}).toEqual({});
        const stored = await call(request, admin, 'GET', `/api/${form.name}/${resourceOf(created!).id}`);
        expect(resourceOf(stored).attributes).toMatchObject({ title: 'from a form' });
        expect(resourceOf(stored).attributes.createdBy ?? null).toBeNull();
        expectSignIn(await anonymousGet(request, `/api/${form.name}`));
      });
    } finally { await cleanUp(request, { collections: [form] }); }
  });

  test('a public form with a computed field commits', async ({ request }) => {
    const form = await createCollection(request, ['title'], uniqueName('acc_p225f'));
    try {
      const computed = await post(request, admin, 'fields', {
        collectionId: form.id, name: 'shout', displayName: 'shout', fieldType: 'FORMULA', formula: { expression: 'UPPER(title)', returnType: 'TEXT' },
      });
      expect(computed.status, show(computed)).toBe(201);
      await withGrant(request, form, { canCreate: true }, async () => {
        const created = await post(request, anonymous, form.name, { title: 'hello' });
        expect(created.status, show(created)).toBe(201);
        const id = resourceOf(created).id;
        expect((await call(request, admin, 'GET', `/api/${form.name}/${id}`)).status).toBe(200);
      });
    } finally { await cleanUp(request, { collections: [form] }); }
  });

  test('a guest cannot name an owner', async ({ request }) => {
    const form = await createCollection(request, ['title'], uniqueName('acc_p225f'));
    try {
      const field = await post(request, admin, 'fields', { collectionId: form.id, name: 'owner', displayName: 'owner', fieldType: 'LOOKUP', referenceTarget: 'users' });
      expect(field.status, show(field)).toBe(201);
      await setOwnerScope(request, form, 'ALL', 'owner', false);
      const me = await call(request, admin, 'GET', '/api/me');
      await withGrant(request, form, { canCreate: true }, async () => {
        const planted = await call(request, anonymous, 'POST', `/api/${form.name}`, {
          data: { type: form.name, attributes: { title: 'x' }, relationships: { owner: { data: { type: 'users', id: resourceOf(me).id } } } },
        });
        expect(planted.status, show(planted)).toBe(400);
        expect(JSON.stringify(planted.body)).not.toContain('OWNER_MISMATCH');
      });
    } finally { await cleanUp(request, { collections: [form] }); }
  });

  test('a guest cannot reference a collection it cannot read', async ({ request }) => {
    const hidden = await createCollection(request, ['title'], uniqueName('acc_p225h'));
    const form = await createCollection(request, ['title'], uniqueName('acc_p225f'));
    try {
      const field = await post(request, admin, 'fields', { collectionId: form.id, name: 'ref', displayName: 'ref', fieldType: 'LOOKUP', referenceTarget: hidden.name });
      expect(field.status, show(field)).toBe(201);
      const real = resourceOf(await post(request, admin, hidden.name, { title: 'exists' })).id;
      const absent = wire('rec', '00000000-0000-7000-8000-000000000001');
      await withGrant(request, form, { canCreate: true }, async () => {
        const send = (id: string) => call(request, anonymous, 'POST', `/api/${form.name}`, {
          data: { type: form.name, attributes: { title: 'x' }, relationships: { ref: { data: { type: hidden.name, id } } } },
        });
        const [known, unknown] = [await send(real), await send(absent)];
        expect(known.status, show(known)).toBe(400);
        expect(unknown.status, show(unknown)).toBe(400);
        // Every answer has its own requestId; the rest must match, or the error tells them apart.
        const shape = (body: unknown, id: string) => JSON.stringify(body).replaceAll(id, 'ID').replace(/"requestId":"[^"]*"/g, '');
        expect(shape(known.body, real)).toBe(shape(unknown.body, absent));
      });
    } finally { await cleanUp(request, { collections: [form, hidden] }); }
  });

  test('a read-only collection answers the same 401', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      await withGrant(request, open, READ, async () => {
        for (const system of ['profiles', 'permissions']) {
          expectSignIn(await post(request, anonymous, system, { name: 'x' }));
        }
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('a hidden field looks like an unknown one', async ({ request }) => {
    const open = await createCollection(request, ['title', 'secretNote'], uniqueName('acc_p225o'));
    try {
      await grantField(request, await guestProfile(request), open.fieldIds.secretNote!, 'HIDDEN');
      await withGrant(request, open, READ, async () => {
        const hidden = await call(request, anonymous, 'GET', `/api/${open.name}?filter[secretNote][eq]=x`);
        const unknown = await call(request, anonymous, 'GET', `/api/${open.name}?filter[noSuchField][eq]=x`);
        expect(hidden.status, show(hidden)).toBe(unknown.status);
        const shape = (body: unknown, name: string) => JSON.stringify(body).replaceAll(name, 'F').replace(/"requestId":"[^"]*"/g, '');
        expect(shape(hidden.body, 'secretNote')).toBe(shape(unknown.body, 'noSuchField'));
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('an unwritable name in a guest write looks unknown', async ({ request }) => {
    const form = await createCollection(request, ['title', 'secretNote'], uniqueName('acc_p225f'));
    try {
      await grantField(request, await guestProfile(request), form.fieldIds.secretNote!, 'HIDDEN');
      await withGrant(request, form, { canCreate: true }, async () => {
        const hidden = await post(request, anonymous, form.name, { secretNote: 'x' });
        const unknown = await post(request, anonymous, form.name, { noSuchField: 'x' });
        const shape = (r: ApiResult, name: string) => JSON.stringify(r.body).replaceAll(name, 'F').replace(/"requestId":"[^"]*"/g, '');
        expect(hidden.status, show(hidden)).toBe(unknown.status);
        expect(shape(hidden, 'secretNote')).toBe(shape(unknown, 'noSuchField'));
        const hiddenPair = await post(request, anonymous, form.name, { secretNote: 'x', zzz: 'x' });
        const unknownPair = await post(request, anonymous, form.name, { noSuchField: 'x', zzz: 'x' });
        expect(shape(hiddenPair, 'secretNote')).toBe(shape(unknownPair, 'noSuchField'));
      });
    } finally { await cleanUp(request, { collections: [form] }); }
  });

  test('a guest sees no audit user id', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      await post(request, admin, open.name, { title: 'public' });
      await withGrant(request, open, READ, async () => {
        const rows = await call(request, anonymous, 'GET', `/api/${open.name}`);
        const [row] = resourcesOf(rows);
        expect(row?.attributes).not.toHaveProperty('createdBy');
        expect(row?.attributes).not.toHaveProperty('updatedBy');
        expect((await call(request, anonymous, 'GET', `/api/${open.name}?filter[createdBy][eq]=x`)).status).toBe(400);
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('a guest cannot group by or filter a user reference', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      const field = await post(request, admin, 'fields', { collectionId: open.id, name: 'assignee', displayName: 'assignee', fieldType: 'LOOKUP', referenceTarget: 'users' });
      expect(field.status, show(field)).toBe(201);
      await withGrant(request, open, READ, async () => {
        const unknown = await call(request, anonymous, 'GET', `/api/${open.name}?filter[noSuchField][eq]=x`);
        for (const url of [`/api/${open.name}?filter[assignee][eq]=x`, `/api/${open.name}/_aggregate?groupBy=assignee`]) {
          expect((await call(request, anonymous, 'GET', url)).status, url).toBe(unknown.status);
        }
      });
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('a guest include stops at what Guest may read', async ({ request }) => {
    const hidden = await createCollection(request, ['title'], uniqueName('acc_p225h'));
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      const field = await post(request, admin, 'fields', { collectionId: open.id, name: 'ref', displayName: 'ref', fieldType: 'LOOKUP', referenceTarget: hidden.name });
      expect(field.status, show(field)).toBe(201);
      const target = resourceOf(await post(request, admin, hidden.name, { title: 'private row' })).id;
      await call(request, admin, 'POST', `/api/${open.name}`, {
        data: { type: open.name, attributes: { title: 'public row' }, relationships: { ref: { data: { type: hidden.name, id: target } } } },
      });
      await withGrant(request, open, READ, async () => {
        const reply = await call(request, anonymous, 'GET', `/api/${open.name}?include=ref`);
        expect(JSON.stringify(reply.body)).not.toContain('private row');
      });
    } finally { await cleanUp(request, { collections: [open, hidden] }); }
  });

  test('Guest cannot be granted edit or delete', async ({ request }) => {
    const form = await createCollection(request, ['title'], uniqueName('acc_p225f'));
    try {
      for (const flag of ['canEdit', 'canDelete']) {
        const refused = await post(request, admin, 'profile-object-permissions', {
          profileId: await guestProfile(request), collectionId: form.id, canCreate: false, canRead: true, canEdit: false, canDelete: false, [flag]: true,
        });
        expectError(refused, 400, 'VALIDATION_FAILED');
      }
    } finally { await cleanUp(request, { collections: [form] }); }
  });

  test('revoking the last guest grant closes the tenant to anonymous callers', async ({ request }) => {
    const open = await createCollection(request, ['title'], uniqueName('acc_p225o'));
    try {
      const grant = await grantGuest(request, open, READ);
      await remove(request, admin, 'profile-object-permissions', grant);
      await eventually('the revoke reaches the edge', async () => (await call(request, anonymous, 'GET', `/api/${open.name}`)).status === 401);
    } finally { await cleanUp(request, { collections: [open] }); }
  });

  test('Guest is not a profile a user can hold', async ({ request }) => {
    const refused = await post(request, admin, 'users', {
      email: `acc-p225-${uniqueName('g')}@example.com`, userType: 'INTERNAL', status: 'ACTIVE', profileId: await guestProfile(request),
    });
    expectError(refused, 400, 'VALIDATION_FAILED');
  });

  test("the Guest profile's system grants cannot change", async ({ request }) => {
    const refused = await post(request, admin, 'profile-system-permissions', {
      profileId: await guestProfile(request), permissionName: 'VIEW_ALL_DATA',
    });
    expectError(refused, 403, 'FORBIDDEN');
  });
});

async function guestGrantNoWait(request: APIRequestContext, collection: UserCollection): Promise<string> {
  const created = await post(request, admin, 'profile-object-permissions', {
    profileId: await guestProfile(request), collectionId: collection.id, canCreate: false, canRead: true, canEdit: false, canDelete: false,
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}
