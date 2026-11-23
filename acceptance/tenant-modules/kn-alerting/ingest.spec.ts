/**
 * kn-alerting, the ingest route and the slot's episodes (kn-dev specs/p6/02-alerting-dispatch.md §6,
 * `ingest.spec.ts`).
 *
 * The platform admin registers kn-alerting through the module fixture's proxy and tenant A's admin
 * installs it in `beforeAll`, as watches.spec.ts does; `afterAll` uninstalls it with `removeData`.
 * `beforeAll` also pauses the packaged schedule `kn-alerting-fan-out` (spec C9), so a case that
 * needs the job starts a run itself, and sets `slots.seen-write-seconds` to 0, so every observation
 * writes its `lastSeenAt` unless a case sets a window. The cases skip without `KN_ALERTING_URL`,
 * `PLATFORM_*` and `OIDC_ISSUER`, and until slice p6/02 is built. They run in order on one worker
 * and share the install.
 *
 * Callers (spec §6, C20): `poller`, a connected app of tenant A with `client_credentials`,
 * `scopes: [api]` and `permissions.system: [KN_ALERTING__INGEST]`, whose machine token the suite
 * gets at tenant A's issuer (spec p5/08); `MEMBER_A`, a portal member with a PAT on a profile with
 * 01's member grants; and tenant A's admin, who reads the slots (it holds `MODIFY_ALL_DATA`). The
 * refusal cases make their own callers: a fixture module's principal token, an app without the
 * permission, a member who holds the permission, and tenant B's app. `shortLived`, a second app with
 * the poller's permission and a 300 s token (the shortest connected-apps allows), is made in
 * `beforeAll` so that the expired-token case, the last, waits only for what is left of it (spec
 * p6/11 C8: every inbound route's five negative cases).
 *
 * Status (2026-11-20): written with the slice, not yet run against a stack.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, anonymous, call, expectError, need, platformAdmin, resourceOf, show, tenantB, type Client } from '../support/api';
import {
  INGEST_PATH,
  INGEST_PERMISSION,
  MEMBER_GRANTS,
  SLOTS,
  SOURCE,
  WATCHES,
  admitted,
  alertsOf,
  awaitIngestReady,
  createPoller,
  deactivate,
  deletePoller,
  dispatchUnavailable,
  expectErrorUnder,
  fixturePrincipal,
  ingest,
  install,
  issuerA,
  issuerB,
  listed,
  newSourceTarget,
  newWatch,
  observation,
  observe,
  postBatch,
  profileWith,
  proxyAlerting,
  putSettings,
  record,
  registerVersion,
  removeFixturePrincipal,
  resultsOf,
  runFanOut,
  setFanOutActive,
  slotKey,
  uninstallQuietly,
  userOn,
  type Caller,
  type FixturePrincipal,
  type Poller,
} from '../support/alerting';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** UUIDv7 (RFC 9562 §5.7). */
const UUID_V7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

/** The suite's install settings: every unchanged observation writes `lastSeenAt` (spec C5). */
const BASE_SETTINGS: Readonly<Record<string, unknown>> = { 'slots.seen-write-seconds': 0 };

/** An instant `seconds` from a whole second of now, as RFC 3339. */
function at(base: number, seconds: number): string {
  return new Date(base + seconds * 1000).toISOString();
}

/** Now, to the second. */
function wholeNow(): number {
  return Math.floor(Date.now() / 1000) * 1000;
}

function instant(value: unknown): number {
  return Date.parse(String(value));
}

test.describe('kn-alerting: ingest (spec p6/02)', forSlice('p6/02'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let installId: string | null = null;
  let poller: Poller | null = null;
  let shortLived: Poller | null = null;
  let memberA: Caller;
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = dispatchUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(240_000);
    context = await playwright.request.newContext();
    versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
    installId = await install(context, admin, versionId);
    await putSettings(context, installId, BASE_SETTINGS);
    await setFanOutActive(context, false);
    poller = await createPoller(context, admin, issuerA as string, [INGEST_PERMISSION]);
    await awaitIngestReady(context, poller.client);
    shortLived = await createPoller(context, admin, issuerA as string, [INGEST_PERMISSION], 'short-lived poller', 300);
    const memberProfile = await profileWith(context, MEMBER_GRANTS);
    memberA = await userOn(context, memberProfile, 'PORTAL', 'member A');
    users.push(memberA.userId);
    await admitted(context, memberA.client, `/api/${WATCHES}?page[size]=1`);
  });

  test.afterAll(async () => {
    if (context === null) return;
    await deletePoller(context, admin, poller);
    await deletePoller(context, admin, shortLived);
    for (const user of users) await deactivate(context, user);
    await uninstallQuietly(context, admin, installId, true);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });

  function machine(): Client {
    expect(poller, 'the poller app exists').not.toBeNull();
    return (poller as Poller).client;
  }

  function installed(): string {
    expect(installId, 'kn-alerting is installed').not.toBeNull();
    return installId as string;
  }

  /** The slots of tenant A with `key`, as the admin lists them. */
  function slotsWithKey(request: APIRequestContext, key: string) {
    return listed(request, admin, SLOTS, `filter[slotKey][eq]=${encodeURIComponent(key)}`);
  }

  // -------------------------------------------------------------------------------------------
  // C2, C4, C6: who may post a batch
  // -------------------------------------------------------------------------------------------

  test("a poller's machine token posts a batch and gets one result per observation", async ({ request }) => {
    const target = await newSourceTarget(request);
    const opened = slotKey('open');
    const closed = slotKey('closed');
    const answer = await postBatch(request, machine(), [
      observation(target, opened),
      observation(target, closed, { status: 'closed' }),
      { source: SOURCE, externalId: `unregistered-${opened}`, slotKey: opened, status: 'open', observedAt: new Date().toISOString() },
    ]);
    expect(answer.status, show(answer)).toBe(201);
    expect(answer.headers['content-type'] ?? '').toContain('application/vnd.api+json');
    expect(answer.headers.location, 'nothing is stored under the batch id').toBeUndefined();
    const batch = resourceOf(answer);
    expect(batch.type).toBe('observation-batches');
    expect(batch.id).toMatch(UUID_V7);
    const results = resultsOf(answer);
    expect(results.map((result) => result.outcome)).toEqual(['opened', 'closed', 'unknown-target']);
    expect(typeof results[0].slot).toBe('string');
    expect(typeof results[1].slot).toBe('string');
    expect(results[2].slot).toBeNull();
    expect((await record(request, SLOTS, results[0].slot as string)).attributes).toMatchObject({ slotKey: opened, status: 'open' });
    expect((await record(request, SLOTS, results[1].slot as string)).attributes).toMatchObject({ slotKey: closed, status: 'closed' });
  });

  test("a module's principal token on the ingest route is 403; a machine token without KN_ALERTING__INGEST is 403", async ({ request, moduleFixture }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('refused');
    let principal: FixturePrincipal | null = null;
    let bare: Poller | null = null;
    try {
      principal = await fixturePrincipal(request, admin, moduleFixture.space('p602-principal'));
      const asModule = await postBatch(request, principal.client, [observation(target, key)]);
      expect(asModule.status, `a module's principal: ${show(asModule)}`).toBe(403);
      bare = await createPoller(request, admin, issuerA as string, [], 'app without the permission');
      // The app's token is admitted to the API at once; only the route's permission refuses it.
      await admitted(request, bare.client, '/api/me');
      const withoutPermission = await postBatch(request, bare.client, [observation(target, key)]);
      expect(withoutPermission.status, `an app without ${INGEST_PERMISSION}: ${show(withoutPermission)}`).toBe(403);
      expect(await slotsWithKey(request, key), 'nothing was written').toEqual([]);
    } finally {
      await deletePoller(request, admin, bare);
      await removeFixturePrincipal(request, admin, principal);
    }
  });

  test("a member's token is 403 ALERTING_MACHINE_ONLY", async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('member');
    // The member holds the route's permission, so only the module's own check refuses them.
    const profile = await profileWith(request, MEMBER_GRANTS, [INGEST_PERMISSION]);
    const member = await userOn(request, profile, 'PORTAL', 'member with the ingest permission');
    users.push(member.userId);
    await admitted(request, member.client, `/api/${WATCHES}?page[size]=1`);
    const refused = await until403Code(request, member.client, [observation(target, key)], 'ALERTING_MACHINE_ONLY');
    expectError(refused, 403, 'ALERTING_MACHINE_ONLY');
    expect(await slotsWithKey(request, key)).toEqual([]);
  });

  test("another tenant's machine token on this tenant's route is 401", async ({ request }) => {
    const owner = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    test.skip(issuerB === null, 'needs TENANT_B_ISSUER: tenant B mints its own machine token');
    const target = await newSourceTarget(request);
    const key = slotKey('cross');
    let other: Poller | null = null;
    try {
      other = await createPoller(request, owner, issuerB as string, [], 'tenant B app');
      const onA: Client = { label: "tenant B's machine token on tenant A", base: admin.base, token: other.client.token };
      const refused = await postBatch(request, onA, [observation(target, key)]);
      expect(refused.status, show(refused)).toBe(401);
      expect(await slotsWithKey(request, key)).toEqual([]);
    } finally {
      await deletePoller(request, owner, other);
    }
  });

  test('no Authorization header is 401', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('anonymous');
    const refused = await postBatch(request, anonymous, [observation(target, key)]);
    expect(refused.status, show(refused)).toBe(401);
    expect(await slotsWithKey(request, key)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R1, C2, C15: the body
  // -------------------------------------------------------------------------------------------

  test('a missing slotKey, an unknown status, a reversed window or a future observedAt is 400 at its pointer, and nothing is applied', async ({ request }) => {
    const target = await newSourceTarget(request);
    const valid = slotKey('valid');
    const now = Date.now();
    const { slotKey: _omitted, ...withoutKey } = observation(target, slotKey('x'));
    const refused = await postBatch(request, machine(), [
      observation(target, valid),
      withoutKey,
      observation(target, slotKey('x'), { status: 'maybe' }),
      observation(target, slotKey('x'), { windowStart: '2027-03-12', windowEnd: '2027-03-10' }),
      observation(target, slotKey('x'), { observedAt: new Date(now + 10 * 60_000).toISOString() }),
    ]);
    expectError(refused, 400, 'required', '/data/attributes/observations/1/slotKey');
    expectError(refused, 400, 'enum', '/data/attributes/observations/2/status');
    expectErrorUnder(refused, 400, 'windowOrder', '/data/attributes/observations/3/');
    expectError(refused, 400, 'maximum', '/data/attributes/observations/4/observedAt');
    expect(await slotsWithKey(request, valid), 'the valid item was not applied either').toEqual([]);
  });

  test('a batch over ingest.max-observations is 400 maxItems', async ({ request }) => {
    const target = await newSourceTarget(request);
    const keys = [slotKey('a'), slotKey('b'), slotKey('c')];
    await putSettings(request, installed(), { ...BASE_SETTINGS, 'ingest.max-observations': 2 });
    try {
      const over = await postBatch(request, machine(), keys.map((key) => observation(target, key)));
      expectErrorUnder(over, 400, 'maxItems', '/data/attributes/observations');
      for (const key of keys) expect(await slotsWithKey(request, key)).toEqual([]);
      const within = await ingest(request, machine(), keys.slice(0, 2).map((key) => observation(target, key)));
      expect(within.map((result) => result.outcome)).toEqual(['opened', 'opened']);
    } finally {
      await putSettings(request, installed(), BASE_SETTINGS);
    }
  });

  // -------------------------------------------------------------------------------------------
  // R2, R16, C3: the target
  // -------------------------------------------------------------------------------------------

  test('an unregistered target answers unknown-target and writes nothing', async ({ request }) => {
    const key = slotKey('unknown');
    const result = await observe(request, machine(), {
      source: SOURCE,
      externalId: `unregistered-${key}`,
      slotKey: key,
      status: 'open',
      observedAt: new Date().toISOString(),
    });
    expect(result).toEqual({ outcome: 'unknown-target', slot: null });
    expect(await slotsWithKey(request, key)).toEqual([]);
  });

  test("an inactive target's slot is written, answers inactive-target and alerts no one", async ({ request }) => {
    const target = await newSourceTarget(request, { active: false });
    const watch = await newWatch(request, memberA.client, target.id);
    const key = slotKey('inactive');
    const result = await observe(request, machine(), observation(target, key));
    expect(result.outcome).toBe('inactive-target');
    expect(typeof result.slot).toBe('string');
    const slot = await record(request, SLOTS, result.slot as string);
    expect(slot.attributes).toMatchObject({ slotKey: key, status: 'open' });
    // The job resumes every unmatched opening (spec C9); an inactive target's slot is none.
    await runFanOut(request);
    expect(await alertsOf(request, watch.id)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R3, R7, C5: the slot's episodes
  // -------------------------------------------------------------------------------------------

  test('a first open sighting is opened with an episode; a repeat is unchanged with the same episode', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('first');
    const base = wholeNow() - 30_000;
    const first = await observe(request, machine(), observation(target, key, { observedAt: at(base, 0) }));
    expect(first.outcome).toBe('opened');
    const episode = (await record(request, SLOTS, first.slot as string)).attributes.episode;
    expect(typeof episode).toBe('string');
    const repeat = await observe(request, machine(), observation(target, key, { observedAt: at(base, 2) }));
    expect(repeat).toEqual({ outcome: 'unchanged', slot: first.slot });
    expect((await record(request, SLOTS, first.slot as string)).attributes.episode).toBe(episode);
  });

  test('open then closed then open is opened, closed, opened, with a new episode the second time', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('flip');
    const base = wholeNow() - 30_000;
    const opened = await observe(request, machine(), observation(target, key, { observedAt: at(base, 0) }));
    expect(opened.outcome).toBe('opened');
    const firstEpisode = (await record(request, SLOTS, opened.slot as string)).attributes.episode;
    const closed = await observe(request, machine(), observation(target, key, { status: 'closed', observedAt: at(base, 2) }));
    expect(closed).toEqual({ outcome: 'closed', slot: opened.slot });
    const afterClose = await record(request, SLOTS, opened.slot as string);
    expect(afterClose.attributes.status).toBe('closed');
    expect(afterClose.attributes.episode, 'a close keeps the episode for history').toBe(firstEpisode);
    const reopened = await observe(request, machine(), observation(target, key, { observedAt: at(base, 4) }));
    expect(reopened).toEqual({ outcome: 'opened', slot: opened.slot });
    const secondEpisode = (await record(request, SLOTS, opened.slot as string)).attributes.episode;
    expect(typeof secondEpisode).toBe('string');
    expect(secondEpisode).not.toBe(firstEpisode);
  });

  test('lastChangeAt moves only when the status changes', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('change');
    const base = wholeNow() - 30_000;
    const opened = await observe(request, machine(), observation(target, key, { observedAt: at(base, 0) }));
    const slotId = opened.slot as string;
    let slot = await record(request, SLOTS, slotId);
    expect(instant(slot.attributes.lastChangeAt)).toBe(base);
    expect(instant(slot.attributes.lastSeenAt)).toBe(base);

    expect((await observe(request, machine(), observation(target, key, { observedAt: at(base, 2) }))).outcome).toBe('unchanged');
    slot = await record(request, SLOTS, slotId);
    expect(instant(slot.attributes.lastChangeAt), 'unchanged keeps lastChangeAt').toBe(base);
    expect(instant(slot.attributes.lastSeenAt)).toBe(base + 2000);

    expect((await observe(request, machine(), observation(target, key, { status: 'closed', observedAt: at(base, 4) }))).outcome).toBe('closed');
    slot = await record(request, SLOTS, slotId);
    expect(instant(slot.attributes.lastChangeAt), 'a close moves lastChangeAt').toBe(base + 4000);
    expect(instant(slot.attributes.lastSeenAt)).toBe(base + 4000);
  });

  test("an observation older than the slot's lastSeenAt is stale and changes nothing", async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('stale');
    const base = wholeNow() - 30_000;
    const opened = await observe(request, machine(), observation(target, key, { observedAt: at(base, 0) }));
    const before = await record(request, SLOTS, opened.slot as string);
    const late = await observe(request, machine(), observation(target, key, { status: 'closed', observedAt: at(base, -60) }));
    expect(late).toEqual({ outcome: 'stale', slot: opened.slot });
    const after = await record(request, SLOTS, opened.slot as string);
    expect(after.attributes.status).toBe('open');
    expect(after.attributes.episode).toBe(before.attributes.episode);
    expect(instant(after.attributes.lastSeenAt)).toBe(base);
    expect(instant(after.attributes.lastChangeAt)).toBe(base);
  });

  test('two concurrent batches reporting one opening give exactly one opened result', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('race');
    const item = observation(target, key, { observedAt: at(wholeNow() - 30_000, 0) });
    const [one, two] = await Promise.all([postBatch(request, machine(), [item]), postBatch(request, machine(), [item])]);
    const outcomes = [...resultsOf(one), ...resultsOf(two)].map((result) => result.outcome).sort();
    expect(outcomes).toEqual(['opened', 'unchanged']);
    const slots = await slotsWithKey(request, key);
    expect(slots.length, 'one slot per target and slot key').toBe(1);
  });

  test("an unchanged slot's lastSeenAt is written only after slots.seen-write-seconds", async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('coalesce');
    await putSettings(request, installed(), { ...BASE_SETTINGS, 'slots.seen-write-seconds': 3 });
    try {
      const t0 = wholeNow();
      const opened = await observe(request, machine(), observation(target, key, { observedAt: new Date(t0).toISOString() }));
      expect(opened.outcome).toBe('opened');
      const slotId = opened.slot as string;
      // Within the window: answered unchanged, and nothing is written.
      const soon = Math.max(wholeNow(), t0 + 1000);
      expect((await observe(request, machine(), observation(target, key, { observedAt: new Date(soon).toISOString() }))).outcome).toBe('unchanged');
      expect(instant((await record(request, SLOTS, slotId)).attributes.lastSeenAt), 'coalesced').toBe(t0);
      // The setting's window is the wait: past it, the next unchanged observation writes.
      await new Promise((resolve) => setTimeout(resolve, Math.max(0, t0 + 4500 - Date.now())));
      const later = wholeNow();
      expect((await observe(request, machine(), observation(target, key, { observedAt: new Date(later).toISOString() }))).outcome).toBe('unchanged');
      expect(instant((await record(request, SLOTS, slotId)).attributes.lastSeenAt), 'written after the window').toBe(later);
    } finally {
      await putSettings(request, installed(), BASE_SETTINGS);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Spec p6/11 C8: the size cap and an expired token (the route's other negative cases)
  // -------------------------------------------------------------------------------------------

  test('a body over maxBodyBytes is 413 and applies nothing', async ({ request }) => {
    const target = await newSourceTarget(request);
    const key = slotKey('oversized');
    // A valid observation padded past the cap: the edge checks the size before the module reads it
    // (spec p6/02 C2), so the answer is 413, not the module's 400.
    const refused = await call(request, machine(), 'POST', INGEST_PATH, {
      data: { type: 'observation-batches', attributes: { observations: [observation(target, key)], padding: 'x'.repeat(270_000) } },
    });
    expect(refused.status, show(refused)).toBe(413);
    expect(await slotsWithKey(request, key)).toEqual([]);
  });

  test('an expired machine token is 401', async ({ request }) => {
    expect(shortLived, 'the short-lived app exists').not.toBeNull();
    const client = (shortLived as Poller).client;
    const target = await newSourceTarget(request);
    const before = slotKey('before-expiry');
    // Usable first, so the 401 below is the expiry's.
    expect((await observe(request, client, observation(target, before))).outcome).toBe('opened');
    const claims = JSON.parse(Buffer.from(String(client.token).split('.')[1] ?? '', 'base64url').toString('utf8')) as { exp?: unknown };
    expect(typeof claims.exp, 'the machine token has an exp').toBe('number');
    const expiresAt = (claims.exp as number) * 1000;
    test.setTimeout(Math.max(0, expiresAt - Date.now()) + 180_000);
    await new Promise((resolve) => setTimeout(resolve, Math.max(0, expiresAt - Date.now()) + 1000));
    const key = slotKey('expired');
    // Past `exp`, polled for up to two minutes: a verifier's clock leeway is the platform's.
    const deadline = Date.now() + 120_000;
    let refused = await postBatch(request, client, [observation(target, key)]);
    while (refused.status !== 401 && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 2000));
      refused = await postBatch(request, client, [observation(target, slotKey('expired'))]);
    }
    expect(refused.status, show(refused)).toBe(401);
  });
});

/**
 * Posts until the answer carries `code` (a new grant reaching the edge and core answers `401`/`403
 * FORBIDDEN` for a few seconds first), up to 30 s; returns the last answer.
 */
async function until403Code(request: APIRequestContext, client: Client, observations: readonly unknown[], code: string) {
  const deadline = Date.now() + 30_000;
  let last = await postBatch(request, client, observations);
  const hasCode = () => Array.isArray(last.body.errors) && JSON.stringify(last.body.errors).includes(`"code":"${code}"`);
  while (!hasCode() && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    last = await postBatch(request, client, observations);
  }
  return last;
}
