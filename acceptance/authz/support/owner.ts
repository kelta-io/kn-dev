/**
 * P2.25 and P2.30 draft helpers: owner-scoped collections, portal callers and the anonymous
 * caller. Not a test file. Design call 8: the portal caller is an admin-minted PAT of a `PORTAL`
 * user, since portal sign-in is Phase 5.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, deactivateUser, deleteCollection, doc, eventually,
  grantObject, grantSystem, patch, post, profileId, remove, resourceOf, show, token, uniqueName,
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

/** A data collection with STRING `title`, owner-scoped as asked. */
export async function ownedCollection(
  request: APIRequestContext,
  ownerScope: OwnerScope,
  ownerScopeReads = true,
): Promise<UserCollection> {
  const collection = await createCollection(request, ['title'], uniqueName('acc_p225'));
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

/** `guest.enabled` needs both daily budgets; a grant alone stays closed. */
async function setGuestBudgets(request: APIRequestContext): Promise<void> {
  for (const key of ['quota.guest-api-calls-per-day', 'quota.guest-records-per-day']) {
    const written = await post(request, admin, 'setting-values', { key, value: 100_000 });
    expect([201, 409], show(written)).toContain(written.status);
  }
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
