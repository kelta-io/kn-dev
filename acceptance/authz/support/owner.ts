/**
 * P2.25 and P2.30 draft helpers: owner-scoped collections, portal callers and the anonymous
 * caller. Not a test file. Design call 8: the portal caller is an admin-minted PAT of a `PORTAL`
 * user, since portal sign-in is Phase 5.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, deactivateUser, deleteCollection, doc, eventually,
  grantObject, grantSystem, patch, post, profileId, remove, resourceOf, resourcesOf, show, token, uniqueName,
  type Client, type Crud, type UserCollection,
} from './authz';

export type OwnerScope = 'NONE' | 'PORTAL' | 'ALL';

/** The caller with no `Authorization` header. */
export const anonymous: Client = { label: 'anonymous', base: admin.base, token: null };

/** Sets a collection's owner attributes as the admin and expects the write to succeed. */
export async function setOwnerScope(
  request: APIRequestContext,
  collection: UserCollection,
  ownerScope: OwnerScope,
  ownerField = 'createdBy',
  ownerScopeReads = true,
): Promise<void> {
  const written = await patch(request, admin, 'collections', collection.id, { ownerField, ownerScope, ownerScopeReads });
  expect(written.status, show(written)).toBe(200);
}

/** A data collection with STRING `title` (or `fields`), owner-scoped as asked. */
export async function ownedCollection(
  request: APIRequestContext,
  ownerScope: OwnerScope,
  ownerScopeReads = true,
  fields: readonly string[] = ['title'],
): Promise<UserCollection> {
  const collection = await createCollection(request, fields, uniqueName('acc_p225'));
  await setOwnerScope(request, collection, ownerScope, 'createdBy', ownerScopeReads);
  return collection;
}

/** A profile with `API_ACCESS` and `crud` on `collection`. */
export async function profileWith(request: APIRequestContext, collection: UserCollection, crud: Partial<Crud>): Promise<string> {
  const profile = await createProfile(request);
  await grantSystem(request, profile, 'API_ACCESS');
  await grantObject(request, profile, collection.id, crud);
  return profile;
}

/** A `PORTAL` user on `profile`, called through an admin-minted PAT. */
export async function portalOn(
  request: APIRequestContext,
  profile: string,
  label = 'portal member',
): Promise<{ client: Client; userId: string }> {
  const email = `acc-p225-${token()}@example.com`;
  const created = await post(request, admin, 'users', { email, userType: 'PORTAL', status: 'ACTIVE', profileId: profile });
  expect(created.status, show(created)).toBe(201);
  const userId = resourceOf(created).id;
  const expiresAt = new Date(Date.now() + 86_400_000).toISOString();
  const minted = await call(request, admin, 'POST', `/api/admin/users/${userId}/tokens`, doc('personal-access-tokens', { name: uniqueName('acc'), expiresAt }));
  expect(minted.status, 'mint a portal PAT').toBe(201);
  return { client: { label, base: admin.base, token: String(resourceOf(minted).attributes.token) }, userId };
}

/** The tenant's built-in `Guest` profile. */
export function guestProfile(request: APIRequestContext): Promise<string> {
  return profileId(request, 'Guest');
}

export const GUEST_CALLS = 'quota.guest-api-calls-per-day';
export const GUEST_RECORDS = 'quota.guest-records-per-day';

/** The budgets are protected: only the platform admin writes them (spec p2/18 → Guest budget). */
function platform(): Client {
  const base = process.env.PLATFORM_BASE_URL?.replace(/\/+$/, '') ?? '';
  const platformToken = process.env.PLATFORM_TOKEN ?? '';
  expect(base !== '' && platformToken !== '', 'PLATFORM_BASE_URL and PLATFORM_TOKEN write the guest budgets').toBe(true);
  return { label: 'platform admin', base, token: platformToken };
}

async function tenantValues(request: APIRequestContext, key: string): Promise<{ path: string; id: string | null }> {
  const tenants = await call(request, admin, 'GET', '/api/tenants');
  expect(tenants.status, show(tenants)).toBe(200);
  const path = `/api/admin/tenants/${resourcesOf(tenants)[0].id}/setting-values`;
  const found = await call(request, platform(), 'GET', `${path}?filter[key]=${encodeURIComponent(key)}`);
  expect(found.status, show(found)).toBe(200);
  const rows = resourcesOf(found).filter((row) => row.attributes.key === key);
  return { path, id: rows.length === 1 ? rows[0].id : null };
}

/** Sets one guest budget as the platform admin; `null` closes guests. */
export async function setGuestBudget(request: APIRequestContext, key: string, value: number | null): Promise<void> {
  const { path, id } = await tenantValues(request, key);
  const written = id === null
    ? await call(request, platform(), 'POST', path, { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } })
    : await call(request, platform(), 'PATCH', `${path}/${id}`, { data: { type: 'setting-values', id, attributes: { value } } });
  expect(written.status, show(written)).toBe(id === null ? 201 : 200);
}

/** `guest.enabled` needs both daily budgets; a grant alone stays closed. */
export async function setGuestBudgets(request: APIRequestContext, value: number | null = 100_000): Promise<void> {
  await setGuestBudget(request, GUEST_CALLS, value);
  await setGuestBudget(request, GUEST_RECORDS, value);
}

/** Grants `crud` to Guest on `collection` and waits until the anonymous caller is admitted. */
export async function grantGuest(request: APIRequestContext, collection: UserCollection, crud: Partial<Crud>): Promise<string> {
  await setGuestBudgets(request);
  const grant = await grantObject(request, await guestProfile(request), collection.id, crud);
  await eventually('the guest grant reaches the edge', async () => {
    if (crud.canRead === true) return (await call(request, anonymous, 'GET', `/api/${collection.name}?page[size]=1`)).status === 200;
    // A create-only grant gives no readable signal: an unknown attribute is 400 once it is admitted, 401 before.
    return (await post(request, anonymous, collection.name, { noSuchAttribute: 1 })).status === 400;
  });
  return grant;
}

/** Removes what a case made; any status is accepted. */
export async function cleanUp(
  request: APIRequestContext,
  made: { users?: readonly string[]; profiles?: readonly string[]; collections?: readonly UserCollection[] },
): Promise<void> {
  for (const user of made.users ?? []) await deactivateUser(request, user);
  for (const collection of made.collections ?? []) await deleteCollection(request, collection.id);
  for (const profile of made.profiles ?? []) await remove(request, admin, 'profiles', profile);
}
