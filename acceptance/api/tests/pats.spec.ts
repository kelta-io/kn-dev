import { credentialText, credentialRequest } from '../../support/credential-results';
/**
 * P2.01 — personal access tokens: the self-service and admin token API, its rules, and how a
 * token follows its owner (spec: kn-dev/specs/p2/01-pats.md, §2 R1–R13, §3 C1–C4, C10, C12).
 *
 * Kelta Next only: the token API is not external contract (spec Q1, C1). The edge's PAT cases are
 * ../../edge/tests/pat.spec.ts.
 *
 * Status (2026-11-02): every case passed on a local p2/01 stack (../README.md → Personal access
 * tokens; spec p2/01 §9). Every case is tagged `@p2-01` and skips until the stack has slice p2/01
 * (`forSlice('p2/01')`, ../support/slices.ts).
 *
 * Each case makes its own users (the tenant A admin creates them; a user that signs in gets a
 * password through 09a's claim link and signs in by direct login, which the gate stacks allow)
 * and deactivates them at the end: users are never deleted (spec p1/06 C12). The cases that
 * change a tenant setting (`pat.*`) need ALLOW_MUTATION=1 and put the value back. The cap case
 * needs tenant A at the default `pat.max-live-per-user` (10). Tokens are never printed.
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, OIDC_ISSUER_BASE, PLATFORM_*,
 * TENANT_B_*, ALLOW_MUTATION, KN_PHASE, KN_SLICES, SETTLE_MS).
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { storedId, wire } from '../../support/wire';
import {
  ALLOW_MUTATION,
  SETTLE_MS,
  WAITS,
  admin,
  call,
  claimUser,
  createUser,
  deactivateUser,
  errorsOf,
  eventually,
  expectDetail,
  expectError,
  gateOnTenancySlices,
  grantPlatformAdmin,
  identityOf,
  need,
  needIssuerBase,
  ownTenantId,
  platform,
  profileId,
  resourceOf,
  resourcesOf,
  revokePlatformAdmin,
  tenantB,
  uniqueEmail,
  removeSettingValue,
  writeSettingValue,
  type ApiResult,
  type Client,
  type Resource,
} from '../support/tenancy';
import { forSlice } from '../support/slices';

// ---------------------------------------------------------------------------------------------
// What the stack has built
// ---------------------------------------------------------------------------------------------

// Phase 1's slices this suite needs; slice p2/01 itself is each describe's forSlice('p2/01').
gateOnTenancySlices();

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const TOKEN_SHAPE = /^klt_[A-Za-z0-9]{40}$/;
test.use({trace: 'off'});

const ATTRIBUTES = ['createdAt', 'expiresAt', 'lastUsedAt', 'name', 'tokenPrefix'];

/** The `createdBy` relationship's user id (spec p2/40 S1: a relationship, not an attribute). */
function createdBy(resource: Resource): unknown {
  const relationship = resource.relationships?.createdBy as { data?: { type?: string; id?: string } | null } | undefined;
  expect(relationship?.data?.type, 'createdBy is a users relationship').toBe('users');
  return relationship?.data?.id;
}

const madeUsers: string[] = [];

test.afterAll(async ({ request }) => {
  for (const id of madeUsers.splice(0)) {
    await deactivateUser(request, id);
  }
});

function inSeconds(seconds: number): string {
  return new Date(Date.now() + seconds * 1000).toISOString();
}

function inDays(days: number): string {
  return inSeconds(days * 86_400);
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

function tokenName(): string {
  return `acc-p201-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

function document(attributes: Record<string, unknown>): Record<string, unknown> {
  return { data: { type: 'personal-access-tokens', attributes } };
}

/** `POST /api/me/tokens` as `client`. */
async function mint(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/me/tokens', document(attributes));
}

/** `POST /api/admin/users/{userId}/tokens` as `client`. */
async function mintFor(
  request: APIRequestContext,
  client: Client,
  userId: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/admin/users/${userId}/tokens`, document(attributes));
}

/** Expects a `201` mint; returns the resource and its token (never printed). */
function minted(result: ApiResult): { resource: Resource; token: string } {
  expect(result.status, result.status === 201 ? '' : JSON.stringify(result.body)).toBe(201);
  const resource = resourceOf(result);
  return { resource, token: String(resource.attributes.token) };
}

async function listOwn(request: APIRequestContext, client: Client): Promise<Resource[]> {
  const result = await call(request, client, 'GET', '/api/me/tokens');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourcesOf(result);
}

async function listFor(request: APIRequestContext, userId: string): Promise<Resource[]> {
  const result = await call(request, admin, 'GET', `/api/admin/users/${userId}/tokens`);
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  return resourcesOf(result);
}

/** A client that sends `token` as its bearer token. */
function bearer(token: string, label = 'a PAT'): Client {
  return { label, base: admin.base, token };
}

/** The status a PAT gets on `/api/me`. */
async function statusWith(request: APIRequestContext, token: string): Promise<number> {
  return (await call(request, bearer(token), 'GET', '/api/me')).status;
}

/** A tenant A user made by the admin (Standard User unless `attributes` says otherwise). */
async function newUser(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<string> {
  const standard = await profileId(request, admin, 'Standard User');
  const id = await createUser(request, { email: uniqueEmail('acc-p201'), profileId: standard, ...attributes });
  madeUsers.push(id);
  return id;
}

/**
 * A tenant A Standard User that signed in: a password through its claim link, then an access
 * token by direct login on tenant A's issuer.
 */
async function signedInUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
): Promise<{ id: string; client: Client }> {
  const id = await newUser(request);
  const user = await call(request, admin, 'GET', `/api/users/${id}`);
  const email = String(resourceOf(user).attributes.email);
  const claimed = await claimUser(playwright, request, admin, id);
  expect(claimed.status, 'the claim post').toBe(200);
  const slug = new URL(admin.base).pathname.split('/').filter((segment) => segment !== '').at(-1) ?? '';
  const login = await credentialRequest(`${needIssuerBase()}/${slug}/auth/direct-login`, () => request.post(`${needIssuerBase()}/${slug}/auth/direct-login`, {
    data: { username: email, password: claimed.password },
    failOnStatusCode: false,
  }), "POST");
  expect(login.status(), 'direct login of the new user').toBe(200);
  const tokens = JSON.parse(await credentialText(login)) as Record<string, unknown>;
  return { id, client: { label: 'a new user', base: admin.base, token: String(tokens.access_token) } };
}

/** Stores tenant A's value of `key` through setting-values (spec p2/40 → Settings). */
async function setTenantValue(request: APIRequestContext, key: string, value: unknown): Promise<void> {
  const result = await writeSettingValue(request, admin, key, value, 'tenant');
  expect([200, 201], JSON.stringify(result.body)).toContain(result.status);
}

async function clearTenantValue(request: APIRequestContext, key: string): Promise<void> {
  await removeSettingValue(request, admin, key, 'tenant');
}

function patch(id: string, attributes: Record<string, unknown>): Record<string, unknown> {
  return { data: { type: 'users', id, attributes } };
}

// ---------------------------------------------------------------------------------------------
// Self-service
// ---------------------------------------------------------------------------------------------

test.describe('personal access tokens: self-service', forSlice('p2/01'), () => {
  test('a mint answers the token once, as a personal-access-tokens resource', async ({ playwright, request }) => {
    // spec R1, R2, R3, C1, C10; Token → Never exposed (no-store)
    const me = await signedInUser(playwright, request);
    const answer = await mint(request, me.client, { name: 'nightly export', expiresAt: inDays(30) });
    expect(answer.headers['cache-control'] ?? '').toContain('no-store');
    const { resource, token } = minted(answer);
    expect(resource.type).toBe('personal-access-tokens');
    expect(resource.id).toMatch(/^pat_[0-9A-Za-z]{22}$/);
    expect(answer.headers.location).toMatch(new RegExp(`/api/me/tokens/${resource.id}$`));
    const read = await call(request, me.client, 'GET', `/api/me/tokens/${resource.id}`);
    expect(read.status, JSON.stringify(read.body)).toBe(200);
    expect(resourceOf(read).id).toBe(resource.id);
    expect(resourceOf(read).attributes).not.toHaveProperty('token');
    expect(TOKEN_SHAPE.test(token), 'the token is klt_ plus 40 letters and digits').toBe(true);
    expect(Object.keys(resource.attributes).sort()).toEqual([...ATTRIBUTES, 'token'].sort());
    expect(resource.attributes.tokenPrefix).toBe(token.slice(0, 8));
    expect(resource.attributes.name).toBe('nightly export');
    expect(createdBy(resource)).toBe(me.id);
    expect(resource.attributes.lastUsedAt).toBeNull();

    // The token acts as its owner (R13).
    expect((await identityOf(request, bearer(token))).userId).toBe(me.id);

    // The list has the token's row and never the token (R2).
    const rows = await listOwn(request, me.client);
    const row = rows.find((r) => r.id === resource.id);
    expect(row, 'the minted token is listed').toBeDefined();
    expect(Object.keys(row?.attributes ?? {}).sort()).toEqual(ATTRIBUTES);
    expect(JSON.stringify(rows).includes(token), 'the list never holds the token').toBe(false);
  });

  test("the list shows the caller's tokens newest first, expired ones too, and never a token", async ({
    playwright,
    request,
  }) => {
    // spec R7
    const me = await signedInUser(playwright, request);
    const soon = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inSeconds(3) }));
    const later = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(30) }));
    const gone = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(30) }));
    expect((await call(request, me.client, 'DELETE', `/api/me/tokens/${gone.resource.id}`)).status).toBe(204);
    await sleep(Math.max(0, Date.parse(String(soon.resource.attributes.expiresAt)) - Date.now()) + 1000);

    const rows = await listOwn(request, me.client);
    expect(rows.map((r) => r.id)).toEqual([later.resource.id, soon.resource.id]);
    expect(Date.parse(String(rows[1].attributes.expiresAt))).toBeLessThan(Date.now());
    for (const row of rows) {
      expect(row.attributes).not.toHaveProperty('token');
    }
  });

  test('a revoke answers 204 and the token leaves the list', async ({ playwright, request }) => {
    // spec R8, R9, C1
    const me = await signedInUser(playwright, request);
    const { resource, token } = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
    expect(await statusWith(request, token)).toBe(200);
    const revoked = await call(request, me.client, 'DELETE', `/api/me/tokens/${resource.id}`);
    expect(revoked.status, JSON.stringify(revoked.body)).toBe(204);
    expect((await listOwn(request, me.client)).map((r) => r.id)).not.toContain(resource.id);
    await eventually('the revoked token is refused', async () => (await statusWith(request, token)) === 401);
  });

  test("a revoke of an unknown, revoked or other user's token is 404", async ({ playwright, request }) => {
    // spec R8
    const owner = await signedInUser(playwright, request);
    const other = await signedInUser(playwright, request);
    const { resource } = minted(await mint(request, owner.client, { name: tokenName(), expiresAt: inDays(1) }));

    expectError(await call(request, other.client, 'DELETE', `/api/me/tokens/${resource.id}`), 404, 'NOT_FOUND');
    const absent = wire('pat', crypto.randomUUID());
    expectError(await call(request, owner.client, 'DELETE', `/api/me/tokens/${absent}`), 404, 'NOT_FOUND');
    const raw = storedId('pat', resource.id);
    for (const [invalid, reason] of [[raw, 'bareUuid'], [wire('usr', raw), 'wrongIdPrefix'], ['not-a-uuid', 'malformed']]) {
      for (const method of ['GET', 'DELETE'] as const) {
        const refused = await call(request, owner.client, method, `/api/me/tokens/${invalid}`);
        expectError(refused, 404, 'NOT_FOUND');
        expect(errorsOf(refused)[0]?.meta).toMatchObject({ reason, expectedPrefix: 'pat' });
      }
    }
    expect((await listOwn(request, owner.client)).map((row) => row.id)).toContain(resource.id);
    expect((await call(request, owner.client, 'DELETE', `/api/me/tokens/${resource.id}`)).status).toBe(204);
    expectError(await call(request, owner.client, 'DELETE', `/api/me/tokens/${resource.id}`), 404, 'NOT_FOUND');
  });

  test('name and expiresAt are validated', async ({ playwright, request }) => {
    // spec R4, R6; Self-service API → Mint steps 1 and 3
    const me = await signedInUser(playwright, request);
    const expiresAt = inDays(1);
    expectError(await mint(request, me.client, { expiresAt }), 400, 'nullable', 'name');
    expectError(await mint(request, me.client, { name: '   ', expiresAt }), 400, 'nullable', 'name');
    expectError(await mint(request, me.client, { name: 'x'.repeat(201), expiresAt }), 400, 'maxLength', 'name');
    expectError(await mint(request, me.client, { name: 'bell\u0007', expiresAt }), 400, 'pattern', 'name');
    expectError(await mint(request, me.client, { name: tokenName() }), 400, 'nullable', 'expiresAt');
    expectError(await mint(request, me.client, { name: tokenName(), expiresAt: 'tomorrow' }), 400, 'type', 'expiresAt');
    expectError(await mint(request, me.client, { name: tokenName(), expiresAt: inSeconds(-60) }), 400, 'minValue', 'expiresAt');
    // the default pat.max-lifetime-days is 365
    expectError(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(366) }), 400, 'maxValue', 'expiresAt');

    // Every field error in one answer, each with the record API's title.
    const both = await mint(request, me.client, {});
    expect(both.status).toBe(400);
    const pointers = errorsOf(both).map((error) => error.source?.pointer);
    expect(pointers).toEqual(expect.arrayContaining(['/data/attributes/name', '/data/attributes/expiresAt']));
    for (const error of errorsOf(both)) {
      expect(error.title).toBe('Validation Error');
    }

    // Today's body shape is not a personal-access-tokens document.
    expectError(await call(request, me.client, 'POST', '/api/me/tokens', { name: tokenName(), expiresInDays: 1 }), 400, 'INVALID_PAYLOAD');

    // A name is trimmed; 200 characters are allowed.
    const trimmed = minted(await mint(request, me.client, { name: '  spaced  ', expiresAt }));
    expect(trimmed.resource.attributes.name).toBe('spaced');
    minted(await mint(request, me.client, { name: 'y'.repeat(200), expiresAt }));
  });

  test("a name is unique among the user's tokens that are not revoked", async ({ playwright, request }) => {
    // spec C3
    const me = await signedInUser(playwright, request);
    const other = await signedInUser(playwright, request);
    const name = tokenName();
    const first = minted(await mint(request, me.client, { name, expiresAt: inDays(1) }));
    expectError(await mint(request, me.client, { name, expiresAt: inDays(1) }), 400, 'unique', 'name');
    minted(await mint(request, other.client, { name, expiresAt: inDays(1) }));
    expect((await call(request, me.client, 'DELETE', `/api/me/tokens/${first.resource.id}`)).status).toBe(204);
    minted(await mint(request, me.client, { name, expiresAt: inDays(1) }));
  });

  test('at most ten live tokens; an expired one does not count', async ({ playwright, request }) => {
    // spec R5 (default pat.max-live-per-user 10)
    const me = await signedInUser(playwright, request);
    const soon = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inSeconds(4) }));
    const kept: string[] = [];
    for (let i = 0; i < 9; i += 1) {
      kept.push(minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) })).resource.id);
    }
    const over = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) });
    expectError(over, 409, 'TOO_MANY_TOKENS');
    expectDetail(over, 'A user can hold at most 10 active personal access tokens');

    await sleep(Math.max(0, Date.parse(String(soon.resource.attributes.expiresAt)) - Date.now()) + 1000);
    minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
    expectError(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }), 409, 'TOO_MANY_TOKENS');

    // A revoke frees a place.
    expect((await call(request, me.client, 'DELETE', `/api/me/tokens/${kept[0]}`)).status).toBe(204);
    minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
  });

  test('the limits are settings', async ({ playwright, request }) => {
    // spec C4, Settings: pat.max-live-per-user and pat.max-lifetime-days at tenant scope
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const me = await signedInUser(playwright, request);
    minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
    try {
      await setTenantValue(request, 'pat.max-live-per-user', 1);
      await setTenantValue(request, 'pat.max-lifetime-days', 7);
      await eventually('the cap of 1 applies', async () => {
        const result = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) });
        return result.status === 409;
      });
      const over = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) });
      expectError(over, 409, 'TOO_MANY_TOKENS');
      expectDetail(over, 'A user can hold at most 1 active personal access tokens');
      // The field rules run before the count: the lifetime error shows even at the cap.
      await eventually('the 7-day lifetime applies', async () => {
        const result = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(8) });
        return errorsOf(result).some((error) => error.code === 'maxValue');
      });
      const tooLong = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(8) });
      expectError(tooLong, 400, 'maxValue', 'expiresAt');
      expectDetail(tooLong, 'Value must be at most 7 days from now');
    } finally {
      await clearTenantValue(request, 'pat.max-live-per-user');
      await clearTenantValue(request, 'pat.max-lifetime-days');
    }
  });

  test('self-service off stops a mint, not a list or a revoke', async ({ playwright, request }) => {
    // spec C4, D5: pat.self-service-enabled
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const me = await signedInUser(playwright, request);
    const before = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
    try {
      await setTenantValue(request, 'pat.self-service-enabled', false);
      await eventually('self-service is off', async () => {
        const result = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) });
        return result.status === 403;
      });
      const refused = await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) });
      expectError(refused, 403, 'FORBIDDEN');
      expectDetail(refused, 'Personal access tokens are turned off');
      expect((await listOwn(request, me.client)).map((r) => r.id)).toContain(before.resource.id);
      expect((await call(request, me.client, 'DELETE', `/api/me/tokens/${before.resource.id}`)).status).toBe(204);
      // An admin still mints for the user.
      minted(await mintFor(request, admin, me.id, { name: tokenName(), expiresAt: inDays(1) }));
    } finally {
      await clearTenantValue(request, 'pat.self-service-enabled');
    }
  });

  test('a mint with a PAT is refused; a list and a revoke with one work', async ({ playwright, request }) => {
    // spec C2: the route policy pat-no-credential-issuance
    const me = await signedInUser(playwright, request);
    const own = minted(await mint(request, me.client, { name: tokenName(), expiresAt: inDays(1) }));
    const asPat = bearer(own.token);

    const refused = await mint(request, asPat, { name: tokenName(), expiresAt: inDays(1) });
    expectError(refused, 403, 'FORBIDDEN');
    expectDetail(refused, 'Access denied');

    const adminPat = minted(await mint(request, admin, { name: tokenName(), expiresAt: inDays(1) }));
    try {
      const adminRefused = await mintFor(request, bearer(adminPat.token, "the admin's PAT"), me.id, {
        name: tokenName(),
        expiresAt: inDays(1),
      });
      expectError(adminRefused, 403, 'FORBIDDEN');
      expectDetail(adminRefused, 'Access denied');
    } finally {
      await call(request, admin, 'DELETE', `/api/me/tokens/${adminPat.resource.id}`);
    }

    expect((await listOwn(request, asPat)).map((r) => r.id)).toContain(own.resource.id);
    // A PAT revokes itself (a CLI's "sign out and revoke").
    expect((await call(request, asPat, 'DELETE', `/api/me/tokens/${own.resource.id}`)).status).toBe(204);
    await eventually('the self-revoked token is refused', async () => (await statusWith(request, own.token)) === 401);
  });
});

// ---------------------------------------------------------------------------------------------
// Admin
// ---------------------------------------------------------------------------------------------

test.describe('personal access tokens: admin', forSlice('p2/01'), () => {
  test("an admin mints, lists and revokes a user's tokens", async ({ request }) => {
    // spec R11, C1
    const target = await newUser(request);
    const self = await identityOf(request, admin);
    const answer = await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) });
    const { resource, token } = minted(answer);
    expect(resource.id).toMatch(/^pat_[0-9A-Za-z]{22}$/);
    expect(answer.headers.location).toMatch(new RegExp(`/api/admin/users/${target}/tokens/${resource.id}$`));
    expect(createdBy(resource)).toBe(self.userId);
    expect((await identityOf(request, bearer(token))).userId).toBe(target);
    expect((await listFor(request, target)).map((r) => r.id)).toEqual([resource.id]);
    const rawOwner = storedId('usr', target);
    for (const [invalid, reason] of [[rawOwner, 'bareUuid'], [wire('pat', rawOwner), 'wrongIdPrefix'], ['not-a-user', 'malformed']]) {
      const refused = await call(request, admin, 'GET', `/api/admin/users/${invalid}/tokens`);
      expectError(refused, 404, 'NOT_FOUND');
      expect(errorsOf(refused)[0]?.meta).toMatchObject({ reason, expectedPrefix: 'usr' });
    }

    const revoked = await call(request, admin, 'DELETE', `/api/admin/users/${target}/tokens/${resource.id}`);
    expect(revoked.status, JSON.stringify(revoked.body)).toBe(204);
    expect(await listFor(request, target)).toEqual([]);
    await eventually('the revoked token is refused', async () => (await statusWith(request, token)) === 401);
    expectError(await call(request, admin, 'DELETE', `/api/admin/users/${target}/tokens/${resource.id}`), 404, 'NOT_FOUND');
  });

  test('the admin routes need MANAGE_USERS', async ({ playwright, request }) => {
    // spec R11: a Standard User has no MANAGE_USERS
    const caller = await signedInUser(playwright, request);
    const target = await newUser(request);
    const held = minted(await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) }));
    for (const result of [
      await call(request, caller.client, 'GET', `/api/admin/users/${target}/tokens`),
      await mintFor(request, caller.client, target, { name: tokenName(), expiresAt: inDays(1) }),
      await call(request, caller.client, 'DELETE', `/api/admin/users/${target}/tokens/${held.resource.id}`),
    ]) {
      expectError(result, 403, 'FORBIDDEN');
      expectDetail(result, 'Insufficient permissions: MANAGE_USERS required');
    }
  });

  test("another tenant's user and an unknown user are 404", async ({ request }) => {
    // spec R11: an admin manages tokens of its own tenant only
    for (const userId of [crypto.randomUUID(), 'not-a-uuid']) {
      expectError(await call(request, admin, 'GET', `/api/admin/users/${userId}/tokens`), 404, 'NOT_FOUND');
      expectError(await mintFor(request, admin, userId, { name: tokenName(), expiresAt: inDays(1) }), 404, 'NOT_FOUND');
    }
    const otherTenant = need(tenantB, WAITS.tenantB);
    const stranger = (await identityOf(request, otherTenant)).userId;
    expectError(await call(request, admin, 'GET', `/api/admin/users/${stranger}/tokens`), 404, 'NOT_FOUND');
    expectError(await mintFor(request, admin, stranger, { name: tokenName(), expiresAt: inDays(1) }), 404, 'NOT_FOUND');
  });

  test('an inactive user gets no token', async ({ request }) => {
    // spec C12
    const target = await newUser(request);
    await deactivateUser(request, target);
    const refused = await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) });
    expectError(refused, 409, 'CONFLICT');
    expectDetail(refused, 'The user is not active');
  });

  test("a platform admin's tokens are minted only by a platform admin", async ({ request }) => {
    // spec C12; spec p1/06 C23. API_TOKEN's user must not hold the grant (../support/tenancy.ts).
    const platformAdmin = need(platform, WAITS.platform);
    const target = await newUser(request);
    const tenantId = await ownTenantId(request, admin);
    const granted = await grantPlatformAdmin(request, platformAdmin, tenantId, target);
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
    const grantId = resourceOf(granted).id;
    try {
      await eventually('the grant holder is protected', async () => {
        const result = await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) });
        return result.status === 403;
      });
      const refused = await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) });
      expectError(refused, 403, 'FORBIDDEN');
      expectDetail(refused, 'Platform admins are managed by platform admins');
      expect(Array.isArray((await call(request, admin, 'GET', `/api/admin/users/${target}/tokens`)).body.data)).toBe(true);
    } finally {
      await revokePlatformAdmin(request, platformAdmin, grantId);
    }
  });

  test('deactivation revokes every token and reactivation restores none', async ({ request }) => {
    // spec R12, C7
    const target = await newUser(request);
    const first = minted(await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) }));
    const second = minted(await mintFor(request, admin, target, { name: tokenName(), expiresAt: inDays(1) }));
    expect(await statusWith(request, first.token)).toBe(200);
    expect(await statusWith(request, second.token)).toBe(200);

    const off = await call(request, admin, 'PATCH', `/api/users/${target}`, patch(target, { status: 'INACTIVE' }));
    expect(off.status, JSON.stringify(off.body)).toBe(200);
    await eventually('both tokens are refused', async () => {
      return (await statusWith(request, first.token)) === 401 && (await statusWith(request, second.token)) === 401;
    });
    expect(await listFor(request, target)).toEqual([]);

    const on = await call(request, admin, 'PATCH', `/api/users/${target}`, patch(target, { status: 'ACTIVE' }));
    expect(on.status, JSON.stringify(on.body)).toBe(200);
    await sleep(SETTLE_MS);
    expect(await statusWith(request, first.token)).toBe(401);
    expect(await statusWith(request, second.token)).toBe(401);
    expect(await listFor(request, target)).toEqual([]);
  });

  test("a portal user's token acts as a portal caller", async ({ request }) => {
    // spec R13; README design call 8: the Phase 2 gate's portal caller is an admin-minted PAT
    const portal = await newUser(request, { userType: 'PORTAL' });
    const { token } = minted(await mintFor(request, admin, portal, { name: tokenName(), expiresAt: inDays(1) }));
    expect((await identityOf(request, bearer(token, "a portal user's PAT"))).userId).toBe(portal);
    // The edge's portal-not-admin policy refuses admin routes (spec p1/10 Route check).
    const refused = await call(request, bearer(token, "a portal user's PAT"), 'GET', '/api/admin/settings');
    expectError(refused, 403, 'FORBIDDEN');
    expectDetail(refused, 'Access denied');
  });
});
