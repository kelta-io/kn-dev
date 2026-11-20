/**
 * Helpers of slice p5/07, JIT provisioning (specs/p5/07-jit-provisioning.md). Not a test file.
 * Draft: the provider member and the routes these helpers read are built by the slice; no case is
 * evidence of anything until it lands (`forSlice('p5/07')`).
 *
 * Builds on p5/06's helpers (`support/federation.ts`): Keycloak's admin API, providers, the
 * federated sign-in driver. Adds Keycloak groups and the ID token claims the rules read, the
 * `provisioning` value, and reads of the users a sign-in created.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import type { IdpUser, Keycloak, Realm } from './federation';
import { userByEmail } from './federation';
import { api, attrs, isRecord, optional, rowBy, rows, show, Undo, type Client, type Json } from './sign-in';

// ---------------------------------------------------------------------------------------------
// Keycloak: groups and the claims the rules read
// ---------------------------------------------------------------------------------------------

/** The internal id of the realm's `kelta` client. */
async function clientUuid(kc: Keycloak, realm: Realm): Promise<string> {
  const found = await kc.call('GET', `/realms/${realm.name}/clients?clientId=${encodeURIComponent(realm.clientId)}`);
  expect(found.status).toBe(200);
  const list = Array.isArray(found.json) ? found.json.filter(isRecord) : [];
  expect(list.length, 'one client').toBe(1);
  return String(list[0].id);
}

async function mapper(kc: Keycloak, realm: Realm, body: Json): Promise<void> {
  const made = await kc.call('POST', `/realms/${realm.name}/clients/${await clientUuid(kc, realm)}/protocol-mappers/models`, body);
  expect(made.status, `protocol mapper ${String(body.name)}`).toBe(201);
}

/** Adds the top-level ID token claim `groups` (group names, not paths) to the realm's client. */
export async function groupsClaim(kc: Keycloak, realm: Realm): Promise<void> {
  await mapper(kc, realm, {
    name: 'groups', protocol: 'openid-connect', protocolMapper: 'oidc-group-membership-mapper',
    config: { 'claim.name': 'groups', 'full.path': 'false', 'id.token.claim': 'true', 'access.token.claim': 'false', 'userinfo.token.claim': 'false' },
  });
}

/** Adds a fixed nested ID token claim: `org.unit` becomes `{"org": {"unit": value}}` (pointer `/org/unit`). */
export async function nestedClaim(kc: Keycloak, realm: Realm, value: string): Promise<void> {
  await mapper(kc, realm, {
    name: 'org-unit', protocol: 'openid-connect', protocolMapper: 'oidc-hardcoded-claim-mapper',
    config: { 'claim.name': 'org.unit', 'claim.value': value, 'jsonType.label': 'String', 'id.token.claim': 'true', 'access.token.claim': 'false', 'userinfo.token.claim': 'false' },
  });
}

/** A new group of the realm; its id. */
export async function group(kc: Keycloak, realm: Realm, name: string): Promise<string> {
  const made = await kc.call('POST', `/realms/${realm.name}/groups`, { name });
  expect(made.status, `group ${name}`).toBe(201);
  return String(made.location?.split('/').pop());
}

export async function join(kc: Keycloak, realm: Realm, user: IdpUser, groupId: string): Promise<void> {
  expect((await kc.call('PUT', `/realms/${realm.name}/users/${user.id}/groups/${groupId}`)).status).toBe(204);
}

export async function leave(kc: Keycloak, realm: Realm, user: IdpUser, groupId: string): Promise<void> {
  expect((await kc.call('DELETE', `/realms/${realm.name}/users/${user.id}/groups/${groupId}`)).status).toBe(204);
}

// ---------------------------------------------------------------------------------------------
// The `provisioning` value (spec §1 → The provisioning member)
// ---------------------------------------------------------------------------------------------

/** A `provisioning` value: creation on, `example.com` (the suite's `uniqueEmail` domain), the given rules. */
export function provisioning(overrides: Json = {}): Json {
  return {
    create: true,
    status: 'ACTIVE',
    emailDomains: ['example.com'],
    require: [],
    profile: { rules: [], default: 'Minimum Access' },
    attributes: { firstName: '/given_name', lastName: '/family_name' },
    reapply: false,
    ...overrides,
  };
}

// ---------------------------------------------------------------------------------------------
// Kelta's side: the users a sign-in made
// ---------------------------------------------------------------------------------------------

/** The id of the profile named `name`. */
export async function profileId(request: APIRequestContext, name: string, client?: Client): Promise<string> {
  const row = await rowBy(request, 'profiles', 'name', name, client);
  expect(row, `a profile named ${name}`).toBeDefined();
  return String(row?.id);
}

/** The profile id of a `users` resource, or null. */
export function profileOf(user: Json): string | null {
  const relationships = isRecord(user.relationships) ? user.relationships : {};
  const rel = isRecord(relationships.profileId) ? relationships.profileId : {};
  return isRecord(rel.data) ? String(rel.data.id) : null;
}

/**
 * The user a sign-in created for `email` (fails the case when there is none), retired after the
 * case: users are never deleted.
 */
export async function created(request: APIRequestContext, undo: Undo, email: string): Promise<Json> {
  const user = await userByEmail(request, email);
  expect(user, `a user was created for ${email}`).toBeDefined();
  const id = String(user?.id);
  undo.add(async () => {
    await api(request, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status: 'INACTIVE' } } });
  });
  return user as Json;
}

/** Every user of tenant A whose email equals `email`. */
export async function usersWith(request: APIRequestContext, email: string): Promise<Json[]> {
  return rows(await api(request, 'GET', `/api/users?filter[email][eq]=${encodeURIComponent(email)}&page[size]=10`))
    .filter((row) => attrs(row).email === email);
}

/** The tenant's own id, from `GET /api/me`. */
async function tenantIdOf(request: APIRequestContext): Promise<string> {
  const me = await api(request, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const data = isRecord(me.body.data) ? me.body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const tenant = isRecord(relationships.tenant) && isRecord(relationships.tenant.data) ? relationships.tenant.data : {};
  return String(tenant.id);
}

/**
 * Sets tenant A's `quota.max-users` (a protected setting: the platform admin writes it through
 * `…/admin/tenants/{id}/setting-values`, as `acceptance/api`'s quota cases do) and returns the step
 * that removes it. Null when PLATFORM_TOKEN is not set.
 */
export async function seatLimit(request: APIRequestContext, value: number): Promise<(() => Promise<void>) | null> {
  const token = optional('PLATFORM_TOKEN');
  if (token === null) return null;
  const tenantId = await tenantIdOf(request);
  const operator: Client = { base: (optional('PLATFORM_BASE_URL') ?? optional('API_BASE_URL') ?? '').replace(/\/+$/, ''), token };
  const path = `/api/admin/tenants/${encodeURIComponent(tenantId)}/setting-values`;
  const listed = rows(await api(request, 'GET', `${path}?filter[key]=quota.max-users`, undefined, operator));
  const before = listed.find((row) => attrs(row).key === 'quota.max-users' && attrs(row).scope === 'tenant');
  if (before === undefined) {
    const made = await api(request, 'POST', path, { data: { type: 'setting-values', attributes: { key: 'quota.max-users', scope: 'tenant', value } } }, operator);
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    return async () => { expect([204, 404]).toContain((await api(request, 'DELETE', `${path}/${id}`, undefined, operator)).status); };
  }
  const id = String(before.id);
  const write = (next: unknown) => api(request, 'PATCH', `${path}/${id}`, { data: { type: 'setting-values', id, attributes: { value: next } } }, operator);
  expect((await write(value)).status).toBe(200);
  return async () => { expect((await write(attrs(before).value)).status).toBe(200); };
}

