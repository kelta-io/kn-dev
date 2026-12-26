/**
 * P2.11 — the security audit log: the `event-types` catalog, the audit events kn-identity, kn-core
 * and kn-edge record, the `audit-events` log collection and the platform log (spec:
 * kn-dev/specs/p2/11-security-audit-log.md; §2 R1–R6, §3 C1, C2, C5, C6, C8, C11, C14–C16, Q4).
 *
 * Kelta Next only. Status (2026-11-06): all pass on the all-in-one gate stack, built locally. Every
 * case is tagged `@p2-11` and skips until slice p2/11 lands (`forSlice('p2/11')`, ../support/slices.ts).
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
  createTenant,
  createUser,
  deactivateUser,
  expectError,
  gateOnTenancySlices,
  slicesBuilt,
  TENANCY_SLICES,
  grantPlatformAdmin,
  isRecord,
  member,
  mintClaimLink,
  needIssuerBase,
  ownTenantId,
  platform,
  profileId,
  resourceOf,
  resourcesOf,
  revokePlatformAdmin,
  setTenantStatus,
  tenantB,
  token,
  uniqueEmail,
  type ApiResult,
  type Client,
  type Resource,
} from '../support/tenancy';
import { forSlice, sliceBuilt } from '../support/slices';
import { nextAuditPage } from '../support/audit-pagination';
import { registerRunSecret } from '../support/run-secrets';
import { adminRead } from '../support/audit-settings';
import { storedId } from '../../support/wire';

// Phase 1's slices this suite needs; slice p2/11 itself is each describe's forSlice('p2/11').
if (!sliceBuilt('p2/11')) gateOnTenancySlices();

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

/** Once11 is selected, fixture absence is failure, never a selected skip. */
function required<T>(value: T | null, reason: string): T {
  if (value === null) throw new Error(reason);
  return value;
}

const madeUsers: string[] = [];
// The disposable11 fixture sets both real settings to10 BEFORE candidate producer startup.
// This read verifies the fixture; first/closed event identities below prove actual source policy.
test.beforeAll(async ({ request }) => {
  if (!slicesBuilt(...TENANCY_SLICES)) throw new Error('selected p2/11 requires its Phase1 prerequisites');
  const operator = required(platform, WAITS.platform);
  required(member, WAITS.member);
  required(tenantB, WAITS.tenantB);
  for (const name of ['API_BASE_URL', 'API_TOKEN', 'OIDC_ISSUER_BASE']) {
    if (!process.env[name]?.trim()) throw new Error(`p2/11 requires ${name}`);
  }
  for (const key of ['identity.audit.coalesce-seconds', 'edge.audit.coalesce-seconds']) {
    expect((await adminRead(request, operator, key)).value, `pre-start audit fixture ${key}`).toBe(10);
  }
});

test.afterAll(async ({ request }) => {
  const failures: unknown[] = [];
  for (const id of madeUsers.splice(0)) {
    try { await deactivateUser(request, id); } catch (error) { failures.push(error); }
  }
  if (failures.length) throw new AggregateError(failures, 'audit fixture cleanup failed');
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

/** Exhaust the actual next links, preserving the exact tenant resource and query. */
async function listEvents(
  request: APIRequestContext,
  filters: Record<string, string>,
  client: Client = admin,
): Promise<ApiResult> {
  const query = Object.entries(filters)
    .map(([field, value]) => `filter[${field}][eq]=${encodeURIComponent(value)}`)
    .concat(['sort=-occurredAt', 'page[size]=100', 'page[number]=1']).join('&');
  const base = new URL(`${client.base}/`);
  const exactPath = `${base.pathname}api/audit-events`;
  const original = new URL(`${base.origin}${exactPath}?${query}`);
  let url = original;
  let number = 1;
  const all: Resource[] = [];
  const seenRows = new Set<string>();
  const visited = new Set<string>();
  let first: ApiResult | undefined;
  for (;;) {
    const canonical = JSON.stringify([...url.searchParams.entries()].sort());
    if (visited.has(canonical)) throw new Error('audit pagination loop');
    visited.add(canonical);
    const path = url.pathname.slice(base.pathname.length - 1) + url.search;
    const page = await call(request, client, 'GET', path);
    if (!first) first = page;
    expect(page.status).toBe(200);
    const rows = resourcesOf(page);
    const meta = isRecord(page.body.meta) ? page.body.meta : {};
    const paging = isRecord(meta.page) ? meta.page : {};
    expect(paging.number).toBe(number);
    expect(paging.size).toBe(100);
    for (const field of ['total', 'totalPages']) {
      expect(Number.isSafeInteger(paging[field]) && Number(paging[field]) >= 0).toBe(true);
    }
    for (const row of rows) {
      if (seenRows.has(row.id)) throw new Error('audit pagination repeated a resource');
      seenRows.add(row.id); all.push(row);
    }
    const links = isRecord(page.body.links) ? page.body.links : {};
    expect(links).toHaveProperty('next');
    if (links.next === null) {
      expect(number).toBe(Math.max(1, Number(paging.totalPages)));
      expect(all.length).toBe(paging.total);
      return { ...first, body: { ...first.body, data: all } };
    }
    if (typeof links.next !== 'string' || !links.next) throw new Error('invalid audit next link');
    expect(rows.length).toBe(100);
    expect(number).toBeLessThan(Number(paging.totalPages));
    const next = nextAuditPage(links.next, original, url, number);
    url = next; number += 1;
  }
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

/** Committed closed phases account for BOTH real attempts across any source replicas. */
async function closedWindows(request: APIRequestContext, eventType: string, filters: Record<string, string>): Promise<Resource[]> {
  return waitFor('all attempted observations in committed closed windows', async () => {
    const rows = resourcesOf(await listEvents(request, { eventType, ...filters }));
    const firsts = rows.filter(row => {
      const window = detailsOf(row).coalescing;
      return isRecord(window) && window.phase === 'first';
    });
    if (!firsts.length) return null;
    let observations = 0;
    const expected = new Set<string>();
    for (const first of firsts) {
      const opened = detailsOf(first).coalescing;
      if (!isRecord(opened)) throw new Error('first lacks coalescing identity');
      expect(Date.parse(String(opened.windowEndsAt)) - Date.parse(String(first.attributes.occurredAt))).toBeLessThanOrEqual(10_000);
      const summaries = rows.filter(row => {
        const closed = detailsOf(row).coalescing;
        return isRecord(closed) && closed.windowId === opened.windowId && closed.phase === 'closed';
      });
      expect(summaries.length).toBeLessThanOrEqual(1);
      if (!summaries.length) return null;
      const summary = summaries[0];
      const closed = detailsOf(summary).coalescing;
      if (!isRecord(closed)) throw new Error('summary lacks coalescing identity');
      // The catalogued producer detail uses the stored UUID; the tenant row has the public aev_ id.
      expect(closed.firstEventId).toBe(storedId('aev', first.id));
      expect(closed.lostRepeats).not.toBe(true);
      const repeats = detailsOf(summary).repeats;
      expect(typeof repeats === 'number' && Number.isInteger(repeats) && repeats >= 0).toBe(true);
      observations += 1 + Number(repeats);
      expected.add(first.id); expected.add(summary.id);
    }
    expect(observations).toBeLessThanOrEqual(2);
    if (observations !== 2) return null;
    expect(rows.map(row => row.id).sort()).toEqual([...expected].sort());
    return rows;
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

function slug(client: Client = admin): string {
  return new URL(client.base).pathname.split('/').filter((segment) => segment !== '').at(-1) ?? '';
}

/** One direct login with a recognisable user agent, on tenant A's issuer unless `at` names a slug. */
async function directLogin(
  request: APIRequestContext,
  username: string,
  password: string,
  userAgent: string,
  { at = slug(), headers = {} }: { at?: string; headers?: Record<string, string> } = {},
): Promise<{ status: number; body: Record<string, unknown> }> {
  registerRunSecret(password);
  const response = await request.post(`${needIssuerBase()}/${at}/auth/direct-login`, {
    data: { username, password },
    headers: { ...headers, 'User-Agent': userAgent },
    failOnStatusCode: false,
  });
  const text = await response.text();
  let body: unknown = {};
  try {
    body = JSON.parse(text);
  } catch {
    body = {};
  }
  if (isRecord(body)) for (const key of ['access_token', 'id_token', 'refresh_token']) {
    if (typeof body[key] === 'string' && body[key]) registerRunSecret(body[key]);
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

function registerCredentialFields(value: unknown): void {
  if (!isRecord(value)) return;
  for (const [key, child] of Object.entries(value)) {
    if (['token', 'access_token', 'refresh_token', 'id_token', 'password'].includes(key) && typeof child === 'string' && child) {
      registerRunSecret(child);
    } else if (isRecord(child)) registerCredentialFields(child);
  }
}

function inDays(days: number): string {
  return new Date(Date.now() + days * 86_400_000).toISOString();
}

/** A password change through the issuer's JSON:API route (spec p1/09b); answers its status. */
async function changePassword(
  request: APIRequestContext,
  accessToken: string,
  attributes: { currentPassword: string; newPassword: string },
  agent: string,
): Promise<number> {
  registerRunSecret(attributes.newPassword);
  const response = await request.post(`${needIssuerBase()}/${slug()}/auth/password/change`, {
    data: JSON.stringify({ data: { type: 'password-changes', attributes } }),
    headers: {
      Accept: 'application/vnd.api+json',
      Authorization: `Bearer ${accessToken}`,
      'Content-Type': 'application/vnd.api+json',
      'User-Agent': agent,
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return response.status();
}

/** A user of `client`'s tenant, on Standard User, with the password its claim link set. */
/** A user of `client`'s tenant with no credential yet: a claim link can only be minted for one. */
async function unclaimedUserOf(request: APIRequestContext, client: Client): Promise<{ id: string; email: string }> {
  const email = uniqueEmail('acc-p211');
  const made = await call(request, client, 'POST', '/api/users', {
    data: {
      type: 'users',
      attributes: { email },
      relationships: { profileId: { data: { type: 'profiles', id: await profileId(request, client, 'Standard User') } } },
    },
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return { id: resourceOf(made).id, email };
}

async function claimedUserOf(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  client: Client,
): Promise<{ id: string; email: string; password: string }> {
  const { id, email } = await unclaimedUserOf(request, client);
  const claimed = await claimUser(playwright, request, client, id);
  expect(claimed.status, 'the claim post').toBe(200);
  return { id, email, password: claimed.password };
}

/**
 * Deactivates a user of `client`'s tenant: users are never deleted (spec p1/06 C12). Right after
 * a sign-in flood the replicas may still shed a request (`503`, spec C14), so that is retried.
 */
async function deactivateUserOf(request: APIRequestContext, client: Client, id: string): Promise<void> {
  const result = await waitFor(`user ${id} deactivated`, async () => {
    const answer = await call(request, client, 'PATCH', `/api/users/${id}`, {
      data: { type: 'users', id, attributes: { status: 'INACTIVE' } },
    });
    return answer.status === 503 ? null : answer;
  });
  expect(result.status, JSON.stringify(result.body)).toBe(200);
}

/** Waits for a row of the platform log with this event type and documented stored target id. */
async function platformEvent(
  request: APIRequestContext,
  client: Client,
  eventType: string,
  targetId: string,
): Promise<Resource> {
  return waitFor(`${eventType} in the platform log`, async () => {
    const result = await call(
      request,
      client,
      'GET',
      `/api/admin/audit-events?filter[eventType][eq]=${eventType}&filter[targetId][eq]=${targetId}`,
    );
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const found = resourcesOf(result)[0];
    if (!found) return null;
    expect(found.attributes.targetId).toBe(targetId);
    return found;
  });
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
    expect(event.id).toMatch(/^aev_[0-9A-Za-z]{22}$/);
    expect(storedId('aev', event.id)).toMatch(UUID_PATTERN);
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

  test('a client-sent X-Forwarded-For is never the recorded client address', async ({ playwright, request }) => {
    // spec R3, C16: the address comes from the signed `cip` claim. The runner must not be in
    // `edge.trusted-proxies`, or the edge would rightly accept the header.
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    const spoofed = '198.51.100.77';
    const login = await directLogin(request, user.email, user.password, agent, { headers: { 'X-Forwarded-For': spoofed } });
    expect(login.status).toBe(200);

    const event = await eventFor(request, 'sign-in.succeeded', user.id, (e) => e.attributes.userAgent === agent);
    expect(String(event.attributes.clientIp ?? '').length, 'the client address is recorded').toBeGreaterThan(0);
    expect(event.attributes.clientIp).not.toBe(spoofed);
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

    const event = await eventFor(request, 'sign-in.failed', null, (e) => {
      const window = detailsOf(e).coalescing;
      return e.attributes.actorLogin === login && isRecord(window) && window.phase === 'first';
    }, {
      actorLogin: login,
    });
    expect(related(event, 'user')).toBeNull();
    expect(detailsOf(event).reason).toBe('unknown-login');

    // Observe the actual committed closed-window phase before counting final logical rows.
    await closedWindows(request, 'sign-in.failed', { actorLogin: login });
  });

  test('reaching the lockout threshold records account.locked', async ({ playwright, request }) => {
    // spec C2; account.locked at identity.password.lockout-threshold (bounds 3–10, spec p1/09a)
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    const threshold = Number((await adminRead(request, admin, 'identity.password.lockout-threshold')).value);
    expect(Number.isInteger(threshold) && threshold >= 3 && threshold <= 10).toBe(true);
    for (let attempt = 0; attempt < threshold; attempt += 1) {
      expect((await directLogin(request, user.email, `${user.password}-wrong-${attempt}`, agent)).status).toBe(401);
    }
    const event = await eventFor(request, 'account.locked', user.id);
    expect(event.attributes.severity).toBe('warning');
    expect(Number(detailsOf(event).failedAttempts)).toBe(threshold);
    expect(Date.parse(String(detailsOf(event).lockedUntil))).toBeGreaterThan(Date.now());

    // While locked, the right password fails as locked.
    expect((await directLogin(request, user.email, user.password, agent)).status).toBe(401);
    const lockedFailure = await eventFor(request, 'sign-in.failed', user.id, (e) => detailsOf(e).reason === 'locked');
    expect(lockedFailure.attributes.actorType).toBe('anonymous');
  });

  test('a password change and a refused change are recorded', async ({ playwright, request }) => {
    // spec R6; password.change-failed (reason current-password-invalid), password.changed
    const user = await claimedUser(playwright, request);
    const agent = userAgent();
    const login = await directLogin(request, user.email, user.password, agent);
    expect(login.status).toBe(200);
    const accessToken = String(login.body.access_token);
    const next = `Kq7${token()}${token()}x`;

    const refused = await changePassword(request, accessToken, { currentPassword: `${user.password}-wrong`, newPassword: next }, agent);
    expect(refused).toBeGreaterThanOrEqual(400);
    expect(refused).toBeLessThan(500);
    const failed = await eventFor(request, 'password.change-failed', user.id);
    expect(failed.attributes.severity).toBe('warning');
    expect(related(failed, 'actor')).toBe(user.id);
    expect(detailsOf(failed).reason).toBe('current-password-invalid');

    expect(await changePassword(request, accessToken, { currentPassword: user.password, newPassword: next }, agent)).toBe(201);
    const changed = await eventFor(request, 'password.changed', user.id);
    expect(changed.attributes.category).toBe('credential');
    expect(related(changed, 'actor')).toBe(user.id);
    expect(detailsOf(changed)).toMatchObject({ forced: false, initial: false });
    for (const secret of [user.password, next]) {
      expect(JSON.stringify([failed, changed]).includes(secret), 'no password in the events').toBe(false);
    }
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
    registerCredentialFields(minted.body);
    expect(minted.status).toBe(201);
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
    registerCredentialFields(byAdmin.body);
    expect(byAdmin.status).toBe(201);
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
    registerCredentialFields(minted.body);
    expect(minted.status).toBe(201);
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

    const event = await eventFor(request, 'access.denied', user.id, row => {
      const window = detailsOf(row).coalescing;
      return isRecord(window) && window.phase === 'first';
    });
    expect(event.attributes.severity).toBe('warning');
    expect(event.attributes.actorType).toBe('user');
    expect(related(event, 'actor')).toBe(user.id);
    expect(event.attributes.targetType).toBe('route');
    expect(String(event.attributes.targetId ?? '').length).toBeGreaterThan(0);
    expect(detailsOf(event)).toMatchObject({ method: 'GET', authMethod: 'jwt' });
    expect(detailsOf(event).repeats).toBeUndefined();

    // The matching closed summary is the source completion barrier, not a negative sleep.
    await closedWindows(request, 'access.denied', { user: user.id });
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
    const standard = required(member, WAITS.member);
    expectError(await call(request, standard, 'GET', '/api/audit-events'), 403, 'FORBIDDEN');
    expectError(await call(request, standard, 'GET', `/api/audit-events?filter[category][eq]=sign-in`), 403, 'FORBIDDEN');
  });

  test("another tenant cannot read the tenant's events", async ({ playwright, request }) => {
    // spec R4: tenant isolation (RLS on audit_event)
    const other = required(tenantB, WAITS.tenantB);
    const user = await claimedUser(playwright, request);
    const event = await eventFor(request, 'claim-link.created', user.id);
    expectError(await call(request, other, 'GET', `/api/audit-events/${event.id}`), 404);
    const listed = await call(request, other, 'GET', `/api/audit-events?filter[user][eq]=${user.id}`);
    expect(listed.status, JSON.stringify(listed.body)).toBe(200);
    expect(resourcesOf(listed)).toEqual([]);
  });

  test('a platform-admin grant is in the platform log, and only platform admins read it', async ({ request }) => {
    // spec C8, Read API → The platform log
    const platformAdmin = required(platform, WAITS.platform);
    const user = await newUser(request);
    const tenantId = await ownTenantId(request, admin);
    const granted = await grantPlatformAdmin(request, platformAdmin, tenantId, user.id);
    expect(granted.status, JSON.stringify(granted.body)).toBe(201);
    const grantId = resourceOf(granted).id;
    try {
      const event = await platformEvent(request, platformAdmin, 'platform-admin.granted', storedId('usr', user.id));
      expect(event.type).toBe('platform-audit-events');
      expect(event.attributes.category).toBe('platform');
      expect(event.attributes.actorType).toBe('platform-admin');
      expect(event.attributes.actorUserId).toMatch(UUID_PATTERN);
      expect(detailsOf(event).granteeTenantId).toBe(storedId('tnt', tenantId));

      // Not in the tenant's own log, and not readable by a caller without the grant.
      const tenantRows = resourcesOf(await listEvents(request, { eventType: 'platform-admin.granted' }));
      expect(tenantRows).toEqual([]);
      expectError(await call(request, required(member, WAITS.member), 'GET', '/api/admin/audit-events'), 403, 'FORBIDDEN');
      expectError(await call(request, platformAdmin, 'GET', '/api/admin/audit-events?filter[actorType][eq]=user'), 400, 'INVALID_QUERY');
    } finally {
      await revokePlatformAdmin(request, platformAdmin, grantId);
    }
    const revoked = await platformEvent(request, platformAdmin, 'platform-admin.revoked', storedId('usr', user.id));
    expect(revoked.attributes.severity).toBe('warning');
    expect(revoked.attributes.actorType).toBe('platform-admin');
    expect(detailsOf(revoked).granteeTenantId).toBe(storedId('tnt', tenantId));
  });

  test('a tenant create and status change are in the platform log', async ({ request }) => {
    // spec C8; tenant.created, tenant.status-changed
    const platformAdmin = required(platform, WAITS.platform);
    const tenant = await createTenant(request, platformAdmin);
    const created = await platformEvent(request, platformAdmin, 'tenant.created', storedId('tnt', tenant.id));
    expect(created.attributes.category).toBe('platform');
    expect(created.attributes.actorType).toBe('platform-admin');
    expect(created.attributes.actorUserId).toMatch(UUID_PATTERN);

    expect((await setTenantStatus(request, platformAdmin, tenant.id, 'SUSPENDED')).status).toBe(200);
    const changed = await platformEvent(request, platformAdmin, 'tenant.status-changed', storedId('tnt', tenant.id));
    expect(changed.attributes.severity).toBe('warning');
    expect(detailsOf(changed)).toMatchObject({ from: 'ACTIVE', to: 'SUSPENDED' });
  });

  test('a platform admin acting in another tenant is named only in the platform log', async ({ request }) => {
    // spec C11, Writer → Paired platform row: the tenant's row has no id, the platform row does
    const platformAdmin = required(platform, WAITS.platform);
    const other = required(tenantB, WAITS.tenantB);
    const otherTenantId = await ownTenantId(request, other);
    const homeTenantId = await ownTenantId(request, platformAdmin);
    expect(homeTenantId, 'the platform admin is not a tenant B user').not.toBe(otherTenantId);
    const user = await unclaimedUserOf(request, other);
    try {
      const minted = await mintClaimLink(request, platformAdmin, user.id, otherTenantId);
      expect(minted.status, 'mint a claim link').toBe(201);
      const attributes = isRecord(minted.body.data) && isRecord(minted.body.data.attributes) ? minted.body.data.attributes : {};
      registerRunSecret(new URL(String(attributes.url)).hash.replace(/^#/, ''));

      const event = await waitFor('claim-link.created by the platform admin', async () => {
        const rows = resourcesOf(await listEvents(request, { eventType: 'claim-link.created', user: user.id }, other));
        return rows.find((row) => row.attributes.actorType === 'platform-admin') ?? null;
      });
      expect(related(event, 'actor')).toBeNull();
      expect(JSON.stringify(event).includes(homeTenantId), "no wire id of the admin's tenant in the tenant's row").toBe(false);
      expect(JSON.stringify(event).includes(storedId('tnt', homeTenantId)), "no stored id of the admin's tenant in the tenant's row").toBe(false);

      const paired = await platformEvent(request, platformAdmin, 'claim-link.created', String(event.attributes.targetId));
      expect(paired.type).toBe('platform-audit-events');
      expect(paired.attributes.actorType).toBe('platform-admin');
      expect(paired.attributes.actorUserId).toMatch(UUID_PATTERN);
      expect(paired.attributes.actorTenantId).toBe(storedId('tnt', homeTenantId));
      expect(paired.attributes.targetTenantId).toBe(storedId('tnt', otherTenantId));
    } finally {
      await deactivateUserOf(request, other, user.id);
    }
  });
});

// ---------------------------------------------------------------------------------------------
// Capacity
// ---------------------------------------------------------------------------------------------

/** Far more than two replicas' per-address in-flight count at the seeded defaults (spec Settings). */
const FLOOD_ATTEMPTS = 100;
/** Parallel probes per round: within one process's `identity.audit.admission.address-in-flight` (4). */
const PROBES = 4;
/** Clean probe rounds in a row before the flood. */
const CLEAN_ROUNDS = 3;

/** The first error object's `code`, or `-`. */
function errorCode(body: Record<string, unknown>): string {
  const [first] = Array.isArray(body.errors) ? body.errors : [];
  return isRecord(first) && typeof first.code === 'string' ? first.code : '-';
}

test.describe('P2.11 audit capacity', forSlice('p2/11'), () => {
  test('a sign-in flood on one tenant leaves another tenant able to sign in', async ({ playwright, request }) => {
    // spec C14, C15: admission and lanes are per tenant. The flooded tenant is new, so no other
    // case shares its windows. One runner has one address, so this reaches the address count only;
    // the tenant count and the shared hashing queue are integration tests (many `cip` values).
    const operator = required(platform, WAITS.platform);
    const other = required(tenantB, WAITS.tenantB);
    const flooded = await createTenant(request, operator);
    const user = await claimedUserOf(playwright, request, other);
    const password = () => `Kq7${token()}x`;
    try {
      // Every replica answers for the new tenant before the flood. One probe reuses one connection,
      // so it proves one replica only: gate 42999834205's flood had 7 of 100 answers 404 there.
      // Rounds of parallel probes open connections to each replica; four stay within one
      // process's address in-flight count, and three clean rounds in a row miss a replica rarely.
      let clean = 0;
      await waitFor('the new tenant answers sign-in on every replica', async () => {
        const probes = await Promise.all(
          Array.from({ length: PROBES }, () =>
            directLogin(request, uniqueEmail('acc-p211-flood'), password(), userAgent(), { at: flooded.slug }),
          ),
        );
        clean = probes.every((probe) => probe.status === 401) ? clean + 1 : 0;
        return clean >= CLEAN_ROUNDS ? true : null;
      });

      const flood = Promise.all(
        Array.from({ length: FLOOD_ATTEMPTS }, async () => {
          const attempt = await directLogin(request, uniqueEmail('acc-p211-flood'), password(), userAgent(), { at: flooded.slug });
          return attempt.status === 401 || attempt.status === 503 ? attempt.status : `${attempt.status} ${errorCode(attempt.body)}`;
        }),
      );
      const signIn = await directLogin(request, user.email, user.password, userAgent(), { at: slug(other) });
      const statuses = await flood;

      expect(signIn.status, 'the other tenant signs in during the flood').toBe(200);
      expect(statuses.filter((status) => status !== 401 && status !== 503), 'a flood answers 401 or 503 only').toEqual([]);
      expect(statuses, 'the flood reached the admission limit').toContain(503);
    } finally {
      await deactivateUserOf(request, other, user.id);
    }
  });
});

test.describe('P10.19 audit-events: kinds, filters, redaction', forSlice('p10/19'), () => {
  test('actorKind is stored, filterable, and the new attributes are served', async ({ request }) => {
    const all = await call(request, admin, 'GET', '/api/audit-events?page[size]=5&sort=-occurredAt');
    expect(all.status).toBe(200);
    const rows = all.body.data as Array<{ attributes: Record<string, unknown> }>;
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) {
      expect(typeof row.attributes.actorKind).toBe('string');
      expect(row.attributes).toHaveProperty('retentionClass');
      expect(row.attributes).toHaveProperty('blockNo');
      expect(row.attributes).toHaveProperty('redacted');
    }
    const kind = rows[0].attributes.actorKind as string;
    const filtered = await call(request, admin, 'GET', `/api/audit-events?filter[actorKind]=${kind}&page[size]=20`);
    expect(filtered.status).toBe(200);
    for (const row of filtered.body.data as Array<{ attributes: Record<string, unknown> }>) {
      expect(row.attributes.actorKind).toBe(kind);
    }
  });

  test('a record’s trail is the collection filtered by target', async ({ request }) => {
    const trail = await call(request, admin, 'GET', '/api/audit-events?filter[targetType]=record&page[size]=5');
    expect(trail.status).toBe(200);
    for (const row of trail.body.data as Array<{ attributes: Record<string, unknown> }>) {
      expect(row.attributes.targetType).toBe('record');
    }
  });
});
