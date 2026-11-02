/**
 * P2.11 — the security audit log: the `event-types` catalog, the audit events kn-identity, kn-core
 * and kn-edge record, the `audit-events` log collection and the platform log (spec:
 * kn-dev/specs/p2/11-security-audit-log.md; §2 R1–R6, §3 C1, C2, C5, C6, C8, Q4).
 *
 * Kelta Next only. Status (2026-11-02): written with the spec; not yet run. Every case is tagged
 * `@p2-11` and skips until slice p2/11 lands (`forSlice('p2/11')`, ../support/slices.ts); then they
 * are expected to fail until the slice is built.
 *
 * The writer stores events asynchronously (outbox, stream, work consumer), so every read of the
 * log polls for up to AUDIT_WAIT_MS (default 15 s, or SETTLE_MS when larger). Each case makes its
 * own users (the tenant A admin creates them; a user that signs in gets a password through
 * 09a's claim link and signs in by direct login, which the gate stacks allow) and deactivates
 * them at the end: users are never deleted (spec p1/06 C12). Passwords and tokens are never
 * printed.
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, OIDC_ISSUER_BASE, MEMBER_TOKEN,
 * NO_API_ACCESS_TOKEN, PLATFORM_*, TENANT_B_*, KN_PHASE, KN_SLICES, SETTLE_MS), plus
 * AUDIT_WAIT_MS.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  SETTLE_MS,
  UUID_PATTERN,
  WAITS,
  admin,
  call,
  claimUser,
  createUser,
  deactivateUser,
  expectError,
  gateOnTenancySlices,
  grantPlatformAdmin,
  isRecord,
  member,
  need,
  needIssuerBase,
  ownTenantId,
  platform,
  profileId,
  resourceOf,
  resourcesOf,
  revokePlatformAdmin,
  tenantB,
  token,
  uniqueEmail,
  type ApiResult,
  type Client,
  type Resource,
} from '../support/tenancy';
import { forSlice } from '../support/slices';

// Phase 1's slices this suite needs; slice p2/11 itself is each describe's forSlice('p2/11').
gateOnTenancySlices();

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const AUDIT_WAIT_MS = Math.max(Number(process.env.AUDIT_WAIT_MS ?? '15000'), SETTLE_MS);

/** The audit entries of spec p2/11 → The audit entries, with their category and severity. */
const AUDIT_ENTRIES: Readonly<Record<string, readonly [string, 'info' | 'warning', 'tenant' | 'platform']>> = {
  'sign-in.succeeded': ['sign-in', 'info', 'tenant'],
  'sign-in.failed': ['sign-in', 'warning', 'tenant'],
  'account.locked': ['sign-in', 'warning', 'tenant'],
  'session.ended': ['session', 'info', 'tenant'],
  'token.reuse-detected': ['session', 'warning', 'tenant'],
  'password.changed': ['credential', 'info', 'tenant'],
  'password.change-failed': ['credential', 'warning', 'tenant'],
  'claim-link.created': ['credential', 'info', 'tenant'],
  'claim-link.redeemed': ['credential', 'info', 'tenant'],
  'claim-link.revoked': ['credential', 'info', 'tenant'],
  'claim-link.redeem-failed': ['credential', 'warning', 'tenant'],
  'credential.reset': ['credential', 'warning', 'tenant'],
  'pat.created': ['api-token', 'info', 'tenant'],
  'pat.revoked': ['api-token', 'info', 'tenant'],
  'user.profile-changed': ['user', 'info', 'tenant'],
  'user.status-changed': ['user', 'info', 'tenant'],
  'access.denied': ['access', 'warning', 'tenant'],
  'tenant.created': ['platform', 'info', 'platform'],
  'tenant.status-changed': ['platform', 'warning', 'platform'],
  'platform-admin.granted': ['platform', 'warning', 'platform'],
  'platform-admin.revoked': ['platform', 'warning', 'platform'],
};

const madeUsers: string[] = [];

test.afterAll(async ({ request }) => {
  for (const id of madeUsers.splice(0)) {
    await deactivateUser(request, id);
  }
});

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Polls `read` until it returns a value or AUDIT_WAIT_MS passes. */
async function waitFor<T>(what: string, read: () => Promise<T | null>): Promise<T> {
  const deadline = Date.now() + AUDIT_WAIT_MS;
  for (;;) {
    const value = await read();
    if (value !== null) {
      return value;
    }
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${AUDIT_WAIT_MS} ms`);
    }
    await sleep(250);
  }
}

/** `GET /api/audit-events` with the given filters (`field` → `eq` value), newest first. */
async function listEvents(
  request: APIRequestContext,
  filters: Record<string, string>,
  client: Client = admin,
  extra = '',
): Promise<ApiResult> {
  const query = Object.entries(filters)
    .map(([field, value]) => `filter[${field}][eq]=${encodeURIComponent(value)}`)
    .concat(['sort=-occurredAt', 'page[size]=100'])
    .join('&');
  return call(request, client, 'GET', `/api/audit-events?${query}${extra}`);
}

/** The id a to-one relationship points at, or null. */
function related(resource: Resource, name: string): string | null {
  const relationship = resource.relationships[name];
  if (!isRecord(relationship) || !isRecord(relationship.data)) {
    return null;
  }
  return String(relationship.data.id);
}

/** Waits for the events of `eventType` about `userId` (the account) until `accept` holds for one. */
async function eventFor(
  request: APIRequestContext,
  eventType: string,
  userId: string | null,
  accept: (event: Resource) => boolean = () => true,
  filters: Record<string, string> = {},
): Promise<Resource> {
  return waitFor(`${eventType} for ${userId ?? 'no account'}`, async () => {
    const result = await listEvents(request, {
      eventType,
      ...(userId === null ? {} : { user: userId }),
      ...filters,
    });
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    return resourcesOf(result).find(accept) ?? null;
  });
}

function detailsOf(event: Resource): Record<string, unknown> {
  return isRecord(event.attributes.details) ? event.attributes.details : {};
}

/** A tenant A user made by the admin (Standard User unless `attributes` says otherwise). */
async function newUser(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<{ id: string; email: string }> {
  const standard = await profileId(request, admin, 'Standard User');
  const email = uniqueEmail('acc-p211');
  const id = await createUser(request, { email, profileId: standard, ...attributes });
  madeUsers.push(id);
  return { id, email };
}

function slug(): string {
  return new URL(admin.base).pathname.split('/').filter((segment) => segment !== '').at(-1) ?? '';
}

/** One direct login on tenant A's issuer with a recognisable user agent. */
async function directLogin(
  request: APIRequestContext,
  username: string,
  password: string,
  userAgent: string,
): Promise<{ status: number; body: Record<string, unknown> }> {
  const response = await request.post(`${needIssuerBase()}/${slug()}/auth/direct-login`, {
    data: { username, password },
    headers: { 'User-Agent': userAgent },
    failOnStatusCode: false,
  });
  const text = await response.text();
  let body: unknown = {};
  try {
    body = JSON.parse(text);
  } catch {
    body = {};
  }
  return { status: response.status(), body: isRecord(body) ? body : {} };
}

function userAgent(): string {
  return `kn-acceptance-p211/${token()}`;
}

/** A tenant A user with a password (through its claim link), not signed in yet. */
async function claimedUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
): Promise<{ id: string; email: string; password: string }> {
  const user = await newUser(request);
  const claimed = await claimUser(playwright, request, admin, user.id);
  expect(claimed.status, 'the claim post').toBe(200);
  return { ...user, password: claimed.password };
}

/** A tenant A user that signed in by direct login; its client acts as that user. */
async function signedInUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
): Promise<{ id: string; client: Client }> {
  const user = await claimedUser(playwright, request);
  const login = await directLogin(request, user.email, user.password, userAgent());
  expect(login.status, 'direct login of the new user').toBe(200);
  return { id: user.id, client: { label: 'a new user', base: admin.base, token: String(login.body.access_token) } };
}

function inDays(days: number): string {
  return new Date(Date.now() + days * 86_400_000).toISOString();
}

// ---------------------------------------------------------------------------------------------
// The catalog
// ---------------------------------------------------------------------------------------------

test.describe('P2.11 the event-types catalog', forSlice('p2/11'), () => {
  test('the event-types catalog lists the audit entries with their category, severity and details schema', async ({
    request,
  }) => {
    // spec C1, The `event-types` catalog, The audit entries
    const caller = member ?? admin;
    const result = await call(request, caller, 'GET', '/api/event-types?page[size]=200');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const byName = new Map(resourcesOf(result).map((entry) => [String(entry.attributes.name), entry]));

    for (const phase1 of ['record.created', 'record.updated', 'record.deleted', 'kn.config.changed', 'kn.cache.invalidated']) {
      const entry = byName.get(phase1);
      expect(entry, `${phase1} is an entry`).toBeDefined();
      expect(entry?.attributes.audit, `${phase1} is not an audit entry`).toBe(false);
    }
    for (const [name, [category, severity, scope]] of Object.entries(AUDIT_ENTRIES)) {
      const entry = byName.get(name);
      expect(entry, `${name} is an entry`).toBeDefined();
      const attributes = entry?.attributes ?? {};
      expect(attributes.audit, name).toBe(true);
      expect(attributes.category, name).toBe(category);
      expect(attributes.severity, name).toBe(severity);
      expect(attributes.scope, name).toBe(scope);
      expect(attributes.stream, name).toBe('KN_AUDIT');
      expect(attributes.payloadSchema, name).toBe('audit-event.v1.schema.json');
      expect(Array.isArray(attributes.producers) && attributes.producers.length > 0, `${name} names its producers`).toBe(true);
      expect(isRecord(attributes.detailsSchema), `${name} has a details schema`).toBe(true);
      expect(String(attributes.displayName ?? '').length, `${name} has a label`).toBeGreaterThan(0);
    }
    expect(byName.get('access.denied')?.attributes.producers).toEqual(['kn-edge']);
  });

  test('the event-types catalog is read-only', async ({ request }) => {
    // spec The `event-types` catalog (readOnly; only packages write it)
    const result = await call(request, admin, 'GET', '/api/event-types?filter[name][eq]=sign-in.failed');
    const entry = resourcesOf(result)[0];
    expectError(
      await call(request, admin, 'POST', '/api/event-types', {
        data: { type: 'event-types', attributes: { name: 'acc.custom-topic', displayName: 'x', category: 'access' } },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(
      await call(request, admin, 'PATCH', `/api/event-types/${entry.id}`, {
        data: { type: 'event-types', id: entry.id, attributes: { severity: 'info' } },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(await call(request, admin, 'DELETE', `/api/event-types/${entry.id}`), 403, 'READ_ONLY_COLLECTION');
  });
});

// ---------------------------------------------------------------------------------------------
// Sign-in history (kn-identity)
// ---------------------------------------------------------------------------------------------

test.describe('P2.11 sign-in events', forSlice('p2/11'), () => {
  test('a sign-in records sign-in.succeeded for the account with its client address and user agent', async ({
    playwright,
    request,
  }) => {
    // spec R2, R3, C2; The audit entries (sign-in.succeeded)
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    expect((await directLogin(request, user.email, user.password, agent)).status).toBe(200);

    const event = await eventFor(request, 'sign-in.succeeded', user.id, (e) => e.attributes.userAgent === agent);
    expect(event.type).toBe('audit-events');
    expect(event.id).toMatch(UUID_PATTERN);
    expect(event.attributes.category).toBe('sign-in');
    expect(event.attributes.severity).toBe('info');
    expect(event.attributes.actorType).toBe('user');
    expect(related(event, 'actor')).toBe(user.id);
    expect(related(event, 'user')).toBe(user.id);
    expect(event.attributes.targetType).toBe('oauth-client');
    expect(String(event.attributes.clientIp ?? '').length, 'the client address is recorded').toBeGreaterThan(0);
    expect(detailsOf(event).method).toBe('direct-login');
    expect(Date.parse(String(event.attributes.occurredAt))).toBeLessThanOrEqual(Date.now() + 5_000);
    expect(JSON.stringify(event).includes(user.password), 'no password in the event').toBe(false);

    // Sign-in history is the same list filtered by category.
    const history = await listEvents(request, { category: 'sign-in', user: user.id });
    expect(resourcesOf(history).map((e) => e.id)).toContain(event.id);
  });

  test('a wrong password records sign-in.failed for the account', async ({ playwright, request }) => {
    // spec C2; sign-in.failed reason wrong-password (never coalesced)
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    expect((await directLogin(request, user.email, `${user.password}-wrong`, agent)).status).toBe(401);
    expect((await directLogin(request, user.email, `${user.password}-wrong2`, agent)).status).toBe(401);

    const event = await eventFor(request, 'sign-in.failed', user.id, (e) => e.attributes.userAgent === agent);
    expect(event.attributes.severity).toBe('warning');
    expect(event.attributes.actorType).toBe('anonymous');
    expect(related(event, 'actor')).toBeNull();
    expect(event.attributes.actorLogin).toBe(user.email);
    expect(detailsOf(event).reason).toBe('wrong-password');
    expect(JSON.stringify(event).includes(user.password), 'no password in the event').toBe(false);

    // Both attempts are stored: a known account's wrong passwords are bounded by lockout.
    await waitFor('both wrong-password failures', async () => {
      const rows = resourcesOf(await listEvents(request, { eventType: 'sign-in.failed', user: user.id }));
      return rows.filter((e) => e.attributes.userAgent === agent).length === 2 ? true : null;
    });
  });

  test('an unknown login records sign-in.failed with the typed login and no account', async ({ request }) => {
    // spec C2, Q4, Coalescing (first occurrence at once)
    const login = uniqueEmail('acc-p211-unknown');
    const agent = userAgent();
    expect((await directLogin(request, login, `Kq7${token()}x`, agent)).status).toBe(401);
    expect((await directLogin(request, login, `Kq7${token()}x`, agent)).status).toBe(401);

    const event = await eventFor(request, 'sign-in.failed', null, (e) => e.attributes.actorLogin === login, {
      actorLogin: login,
    });
    expect(related(event, 'user')).toBeNull();
    expect(detailsOf(event).reason).toBe('unknown-login');

    // The second attempt falls in the first one's window: no second row yet (spec C7).
    await sleep(2_000);
    const rows = resourcesOf(await listEvents(request, { eventType: 'sign-in.failed', actorLogin: login }));
    expect(rows.length, 'one stored event for the window; the repeat comes at its end').toBe(1);
  });

  test('reaching the lockout threshold records account.locked', async ({ playwright, request }) => {
    // spec C2; account.locked at identity.password.lockout-threshold (bounds 3–10, spec p1/09a)
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    let locked: Resource | null = null;
    for (let attempt = 0; attempt < 10 && locked === null; attempt += 1) {
      expect((await directLogin(request, user.email, `${user.password}-wrong-${attempt}`, agent)).status).toBe(401);
      const rows = resourcesOf(await listEvents(request, { eventType: 'account.locked', user: user.id }));
      locked = rows[0] ?? null;
    }
    const event = locked ?? (await eventFor(request, 'account.locked', user.id));
    expect(event.attributes.severity).toBe('warning');
    expect(Number(detailsOf(event).failedAttempts)).toBeGreaterThanOrEqual(3);
    expect(Date.parse(String(detailsOf(event).lockedUntil))).toBeGreaterThan(Date.now());

    // While locked, the right password fails as locked.
    expect((await directLogin(request, user.email, user.password, agent)).status).toBe(401);
    const lockedFailure = await eventFor(request, 'sign-in.failed', user.id, (e) => detailsOf(e).reason === 'locked');
    expect(lockedFailure.attributes.actorType).toBe('anonymous');
  });

  test("a claim link's mint and redeem are recorded", async ({ playwright, request }) => {
    // spec R6; claim-link.created, claim-link.redeemed
    const user = await claimedUser(playwright, request);
    const created = await eventFor(request, 'claim-link.created', user.id);
    expect(created.attributes.actorType).toBe('user');
    expect(created.attributes.targetType).toBe('claim-link');
    expect(Date.parse(String(detailsOf(created).expiresAt))).toBeGreaterThan(Date.now());
    const redeemed = await eventFor(request, 'claim-link.redeemed', user.id);
    expect(redeemed.attributes.targetId).toBe(created.attributes.targetId);
    expect(related(redeemed, 'actor')).toBe(user.id);
    expect(JSON.stringify([created, redeemed]).includes('#'), 'no link in the events').toBe(false);
  });
});

// ---------------------------------------------------------------------------------------------
// Core's events
// ---------------------------------------------------------------------------------------------

test.describe('P2.11 core events', forSlice('p2/11'), () => {
  test('a token mint and revoke are recorded with the actor and the owner', async ({ playwright, request }) => {
    // spec R6; pat.created, pat.revoked (spec p2/01's security lines as audit events)
    const me = await signedInUser(playwright, request);
    const name = `acc-p211-${token()}`;
    const minted = await call(request, me.client, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: { name, expiresAt: inDays(1) } },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const tokenId = resourceOf(minted).id;

    const created = await eventFor(request, 'pat.created', me.id, (e) => e.attributes.targetId === tokenId);
    expect(created.attributes.category).toBe('api-token');
    expect(created.attributes.targetType).toBe('pat');
    expect(created.attributes.targetName).toBe(name);
    expect(related(created, 'actor')).toBe(me.id);
    expect(JSON.stringify(created).includes('klt_'), 'no token in the event').toBe(false);

    // An admin's mint for the user: the owner is the user, the actor the admin.
    const byAdmin = await call(request, admin, 'POST', `/api/admin/users/${me.id}/tokens`, {
      data: { type: 'personal-access-tokens', attributes: { name: `${name}-admin`, expiresAt: inDays(1) } },
    });
    expect(byAdmin.status, JSON.stringify(byAdmin.body)).toBe(201);
    const adminTokenId = resourceOf(byAdmin).id;
    const adminCreated = await eventFor(request, 'pat.created', me.id, (e) => e.attributes.targetId === adminTokenId);
    expect(adminCreated.attributes.actorType).toBe('user');
    expect(related(adminCreated, 'actor')).not.toBe(me.id);

    expect((await call(request, me.client, 'DELETE', `/api/me/tokens/${tokenId}`)).status).toBe(204);
    const revoked = await eventFor(request, 'pat.revoked', me.id, (e) => e.attributes.targetId === tokenId);
    expect(detailsOf(revoked).reason).toBe('self');
  });

  test('a deactivation records the status change and each token it revokes', async ({ playwright, request }) => {
    // spec R6; user.status-changed, pat.revoked (user-inactive) in the users write's transaction
    const me = await signedInUser(playwright, request);
    const minted = await call(request, me.client, 'POST', '/api/me/tokens', {
      data: { type: 'personal-access-tokens', attributes: { name: `acc-p211-${token()}`, expiresAt: inDays(1) } },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const tokenId = resourceOf(minted).id;

    await deactivateUser(request, me.id);
    const changed = await eventFor(request, 'user.status-changed', me.id);
    expect(detailsOf(changed)).toMatchObject({ from: 'ACTIVE', to: 'INACTIVE' });
    expect(changed.attributes.actorType).toBe('user');
    const revoked = await eventFor(request, 'pat.revoked', me.id, (e) => e.attributes.targetId === tokenId);
    expect(detailsOf(revoked).reason).toBe('user-inactive');
    expect(revoked.attributes.correlationId).toBe(changed.attributes.correlationId);
  });

  test('a profile change is recorded with both profile names', async ({ request }) => {
    // spec R6; user.profile-changed
    const user = await newUser(request);
    const minimum = await profileId(request, admin, 'Minimum Access');
    const patched = await call(request, admin, 'PATCH', `/api/users/${user.id}`, {
      data: { type: 'users', id: user.id, attributes: {}, relationships: { profileId: { data: { type: 'profiles', id: minimum } } } },
    });
    expect(patched.status, JSON.stringify(patched.body)).toBe(200);
    const event = await eventFor(request, 'user.profile-changed', user.id);
    expect(detailsOf(event)).toMatchObject({ from: 'Standard User', to: 'Minimum Access' });
    expect(event.attributes.category).toBe('user');
  });
});

// ---------------------------------------------------------------------------------------------
// The edge's denials
// ---------------------------------------------------------------------------------------------

test.describe('P2.11 edge denials', forSlice('p2/11'), () => {
  test('a signed-in caller refused at the edge is recorded once per window', async ({ playwright, request }) => {
    // spec C6, Edge reports, Coalescing. A fresh user on Minimum Access (no API_ACCESS) is denied
    // every /api route at the edge; a fresh user is a fresh coalescing key.
    const minimum = await profileId(request, admin, 'Minimum Access');
    const user = await newUser(request, { profileId: minimum });
    const claimed = await claimUser(playwright, request, admin, user.id);
    expect(claimed.status, 'the claim post').toBe(200);
    const login = await directLogin(request, user.email, claimed.password, userAgent());
    expect(login.status, 'direct login of the new user').toBe(200);
    const caller: Client = { label: 'a user without API_ACCESS', base: admin.base, token: String(login.body.access_token) };

    expect((await call(request, caller, 'GET', '/api/users')).status).toBe(403);
    expect((await call(request, caller, 'GET', '/api/users')).status).toBe(403);

    const event = await eventFor(request, 'access.denied', user.id);
    expect(event.attributes.severity).toBe('warning');
    expect(event.attributes.actorType).toBe('user');
    expect(related(event, 'actor')).toBe(user.id);
    expect(event.attributes.targetType).toBe('route');
    expect(String(event.attributes.targetId ?? '').length).toBeGreaterThan(0);
    expect(detailsOf(event)).toMatchObject({ method: 'GET', authMethod: 'jwt' });
    expect(detailsOf(event).repeats).toBeUndefined();

    // The second denial is in the first one's window: one row now, a repeat count at its end.
    await sleep(3_000);
    const rows = resourcesOf(await listEvents(request, { eventType: 'access.denied', user: user.id }));
    expect(rows.length).toBe(1);
  });
});

// ---------------------------------------------------------------------------------------------
// Reading the log
// ---------------------------------------------------------------------------------------------

test.describe('P2.11 reading the log', forSlice('p2/11'), () => {
  test('the log is a read-only JSON:API list, newest first, paged', async ({ playwright, request }) => {
    // spec R1, R5, Read API (generic record API, spec p2/40 rules 3, 4, 10)
    await signedInUser(playwright, request);
    const result = await call(request, admin, 'GET', '/api/audit-events?sort=-occurredAt&page[size]=5');
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    expect(result.headers['content-type'] ?? '').toContain('application/vnd.api+json');
    expect(result.body.jsonapi).toEqual({ version: '1.1' });
    const rows = resourcesOf(result);
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThanOrEqual(5);
    const times = rows.map((row) => Date.parse(String(row.attributes.occurredAt)));
    expect([...times].sort((a, b) => b - a)).toEqual(times);
    const links = isRecord(result.body.links) ? result.body.links : {};
    for (const name of ['self', 'first', 'last', 'prev', 'next']) {
      expect(links, `links.${name}`).toHaveProperty(name);
    }

    const one = rows[0];
    const got = await call(request, admin, 'GET', `/api/audit-events/${one.id}`);
    expect(got.status).toBe(200);
    expect(resourceOf(got).attributes.eventType).toBe(one.attributes.eventType);

    expectError(
      await call(request, admin, 'POST', '/api/audit-events', {
        data: { type: 'audit-events', attributes: { eventType: 'sign-in.succeeded' } },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(
      await call(request, admin, 'PATCH', `/api/audit-events/${one.id}`, {
        data: { type: 'audit-events', id: one.id, attributes: { severity: 'info' } },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(await call(request, admin, 'DELETE', `/api/audit-events/${one.id}`), 403, 'READ_ONLY_COLLECTION');
  });

  test('a caller without MANAGE_USERS cannot read the log', async ({ request }) => {
    // spec C5, Q1: readPermission [MANAGE_USERS]
    const standard = need(member, WAITS.member);
    expectError(await call(request, standard, 'GET', '/api/audit-events'), 403, 'FORBIDDEN');
    expectError(await call(request, standard, 'GET', `/api/audit-events?filter[category][eq]=sign-in`), 403, 'FORBIDDEN');
  });

  test("another tenant cannot read the tenant's events", async ({ playwright, request }) => {
    // spec R4: tenant isolation (RLS on audit_event)
    const other = need(tenantB, WAITS.tenantB);
    const user = await claimedUser(playwright, request);
    const event = await eventFor(request, 'claim-link.created', user.id);
    expectError(await call(request, other, 'GET', `/api/audit-events/${event.id}`), 404);
    const listed = await call(request, other, 'GET', `/api/audit-events?filter[user][eq]=${user.id}`);
    expect(listed.status, JSON.stringify(listed.body)).toBe(200);
    expect(resourcesOf(listed)).toEqual([]);
  });

  test('a platform-admin grant is in the platform log, and only platform admins read it', async ({ request }) => {
    // spec C8, Read API → The platform log
    const platformAdmin = need(platform, WAITS.platform);
    const user = await newUser(request);
    const tenantId = await ownTenantId(request, admin);
    const granted = await grantPlatformAdmin(request, platformAdmin, tenantId, user.id);
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
    const grantId = resourceOf(granted).id;
    try {
      const event = await waitFor('platform-admin.granted in the platform log', async () => {
        const result = await call(
          request,
          platformAdmin,
          'GET',
          `/api/admin/audit-events?filter[eventType][eq]=platform-admin.granted&filter[targetId][eq]=${user.id}`,
        );
        expect(result.status, JSON.stringify(result.body)).toBe(200);
        return resourcesOf(result)[0] ?? null;
      });
      expect(event.type).toBe('platform-audit-events');
      expect(event.attributes.category).toBe('platform');
      expect(event.attributes.actorType).toBe('platform-admin');
      expect(event.attributes.actorUserId).toMatch(UUID_PATTERN);
      expect(detailsOf(event).granteeTenantId).toBe(tenantId);

      // Not in the tenant's own log, and not readable by a caller without the grant.
      const tenantRows = resourcesOf(await listEvents(request, { eventType: 'platform-admin.granted' }));
      expect(tenantRows).toEqual([]);
      if (member !== null) {
        expectError(await call(request, member, 'GET', '/api/admin/audit-events'), 403, 'FORBIDDEN');
      }
      expectError(await call(request, platformAdmin, 'GET', '/api/admin/audit-events?filter[actorType][eq]=user'), 400, 'INVALID_QUERY');
    } finally {
      await revokePlatformAdmin(request, platformAdmin, grantId);
    }
  });
});
