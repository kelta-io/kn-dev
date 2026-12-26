/**
 * kn-alerting, matching, dispatch and the opening's summary (kn-dev specs/p6/02-alerting-dispatch.md
 * §6, `dispatch.spec.ts`).
 *
 * The platform admin registers kn-alerting through the module fixture's proxy and tenant A's admin
 * installs it in `beforeAll`, as watches.spec.ts does; `afterAll` uninstalls it with `removeData`.
 * `beforeAll` also pauses the packaged schedule `kn-alerting-fan-out` (spec C9), so only the inline
 * run and the runs a case starts with `POST /api/job-runs` work, and sets `slots.seen-write-seconds`
 * and `match.reopen-quiet-minutes` to 0; a case that needs another value sets it and puts the base
 * back. The cases skip without `KN_ALERTING_URL`, `PLATFORM_*` and `OIDC_ISSUER`, and until slice
 * p6/02 is built. They run in order on one worker and share the install.
 *
 * Callers (spec §6, C20): `poller`, a connected app of tenant A with `client_credentials`,
 * `scopes: [api]` and `permissions.system: [KN_ALERTING__INGEST]`, whose machine token the suite
 * gets at tenant A's issuer (spec p5/08); `MEMBER_A`, `MEMBER_B` (portal members with PATs on a
 * profile with 01's member grants); and tenant A's admin, who reads slots, alerts and deliveries.
 * A case that reads mail makes its own member, so its fresh `@example.com` mailbox holds only that
 * case's mail. Mail is read from the stack's Mailpit (`MAILPIT_URL`).
 *
 * A case waits for a match to end on the slot itself: `matchedEpisode` equal to `episode` (spec
 * C8) means every page is done and the summary published, so "no alert" is read after it.
 *
 * The entitlement case installs kn-billing from `compose/modules.yaml` (`KN_BILLING_URL`, spec C20)
 * and gives every member a plan through a default plan of its records (spec p4/13 R2); it skips
 * without kn-billing. The cases that need kn-billing absent run before it. The upgrade case needs
 * slice p6/01's kn-alerting beside the stack (`KN_ALERTING_PREVIOUS_URL`) and tenant B; it skips
 * without them.
 *
 * Status (2026-11-20): written with the slice, not yet run against a stack.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, expectError, need, platformAdmin, resourceOf, show, tenantB, until, type Client, type Resource } from '../support/api';
import {
  ALERTS,
  ALERT_TEMPLATE,
  DELIVERIES,
  INGEST_PERMISSION,
  MAILPIT_URL_SET,
  MEMBER_GRANTS,
  MESSAGES,
  REGISTRY,
  SLOTS,
  SLOT_OPENED,
  SUPPRESSIONS,
  TEMPLATES,
  WATCHES,
  admitted,
  applyOf,
  alertTemplate,
  alertsOf,
  awaitActive,
  awaitAlerts,
  awaitFinalDeliveries,
  awaitIngestReady,
  awaitMatched,
  billingUrl,
  blockersOf,
  channelsKey,
  createEventFlow,
  createPoller,
  deactivate,
  defaultPlan,
  deletePoller,
  deliveriesOf,
  dispatchUnavailable,
  flowRunsFor,
  install,
  issuerA,
  issuerB,
  listed,
  mailIdsTo,
  newSourceTarget,
  newWatch,
  observation,
  observe,
  outputCount,
  patchRecord,
  planAndApply,
  planAttributes,
  planOf,
  postTarget,
  postWatch,
  previousAlertingUrl,
  profileWith,
  proxyAlerting,
  proxyBilling,
  proxyPreviousAlerting,
  putSettings,
  record,
  registerVersion,
  relatedId,
  runFanOut,
  setFanOutActive,
  slotKey,
  suppress,
  uninstallQuietly,
  userOn,
  waitForMail,
  type Caller,
  type IngestResult,
  type Observation,
  type Poller,
} from '../support/alerting';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** The suite's install settings (spec C15): every observation writes, and a reopening may alert at once. */
const BASE_SETTINGS: Readonly<Record<string, unknown>> = {
  'slots.seen-write-seconds': 0,
  'match.reopen-quiet-minutes': 0,
};

/** How long a case lets a published event or a stray run settle before it reads that none came. */
const SETTLE_MS = 5000;

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

test.describe('kn-alerting: dispatch (spec p6/02)', forSlice('p6/02'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let moduleVersion = '';
  let installId: string | null = null;
  let poller: Poller | null = null;
  let memberProfile = '';
  let memberA: Caller;
  let memberB: Caller;
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = dispatchUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(240_000);
    context = await playwright.request.newContext();
    versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
    const registered = await call(context, platformAdmin as Client, 'GET', `${REGISTRY}/${versionId}`);
    expect(registered.status, show(registered)).toBe(200);
    moduleVersion = String(resourceOf(registered).attributes.version);
    expect(['0.2.3', '0.3.0'], 'review a new alerting pin').toContain(moduleVersion);
    installId = await install(context, admin, versionId);
    await putSettings(context, installId, BASE_SETTINGS);
    await setFanOutActive(context, false);
    poller = await createPoller(context, admin, issuerA as string, [INGEST_PERMISSION]);
    await awaitIngestReady(context, poller.client);
    memberProfile = await profileWith(context, MEMBER_GRANTS);
    memberA = await userOn(context, memberProfile, 'PORTAL', 'member A');
    memberB = await userOn(context, memberProfile, 'PORTAL', 'member B');
    users.push(memberA.userId, memberB.userId);
    for (const caller of [memberA, memberB]) await admitted(context, caller.client, `/api/${WATCHES}?page[size]=1`);
  });

  test.afterAll(async () => {
    if (context === null) return;
    await deletePoller(context, admin, poller);
    for (const user of users) await deactivate(context, user);
    await uninstallQuietly(context, admin, installId, true);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `${REGISTRY}/${versionId}`);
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

  /** Puts the base settings with `overrides` on the install. */
  function settings(request: APIRequestContext, overrides: Record<string, unknown> = {}): Promise<void> {
    return putSettings(request, installed(), { ...BASE_SETTINGS, ...overrides });
  }

  /** A fresh portal member on the member profile: their mailbox holds only this case's mail. */
  async function freshMember(request: APIRequestContext): Promise<Caller> {
    const made = await userOn(request, memberProfile, 'PORTAL', 'member C');
    users.push(made.userId);
    await admitted(request, made.client, `/api/${WATCHES}?page[size]=1`);
    return made;
  }

  /** Reports `item` as the poller, expects `outcome`, and waits until its opening is matched. */
  async function openAndMatch(request: APIRequestContext, item: Observation, outcome = 'opened'): Promise<{ result: IngestResult; slot: Resource }> {
    const result = await observe(request, machine(), item);
    expect(result.outcome, JSON.stringify(result)).toBe(outcome);
    const slot = await awaitMatched(request, result.slot as string);
    return { result, slot };
  }

  /** The alerts of every watch of the slot key `key`. */
  function alertsWithKey(request: APIRequestContext, key: string, client: Client = admin): Promise<Resource[]> {
    return listed(request, client, ALERTS, `filter[slotKey][eq]=${encodeURIComponent(key)}`);
  }

  /** The one delivery of `watch`'s one alert, once it is final. */
  async function finalDeliveryOf(request: APIRequestContext, watch: string): Promise<Resource> {
    const [alert] = await awaitAlerts(request, watch);
    const deliveries = await awaitFinalDeliveries(request, alert.id);
    expect(deliveries.length, JSON.stringify(deliveries.map((row) => row.attributes))).toBe(1);
    return deliveries[0];
  }

  function needMailpit(): void {
    test.skip(!MAILPIT_URL_SET, "needs MAILPIT_URL: the stack's Mailpit API");
  }

  // -------------------------------------------------------------------------------------------
  // R4, R7, R13, C8: one alert per watch, slot and episode
  // -------------------------------------------------------------------------------------------

  test('an opening alerts every matching member once, with a pending then sent email delivery each', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watchA = await newWatch(request, memberA.client, target.id);
    const watchB = await newWatch(request, memberB.client, target.id);
    const key = slotKey('both');
    const { slot } = await openAndMatch(request, observation(target, key));
    for (const [watch, member] of [
      [watchA, memberA],
      [watchB, memberB],
    ] as const) {
      const alerts = await alertsOf(request, watch.id);
      expect(alerts.length, `one alert of ${member.client.label}'s watch`).toBe(1);
      expect(alerts[0].attributes).toMatchObject({ slotKey: key, episode: slot.attributes.episode });
      expect(relatedId(alerts[0], 'member')).toBe(member.userId);
      // Each delivery is written pending before its send (C8) and recorded once sent (C10).
      const first = await deliveriesOf(request, alerts[0].id);
      expect(first.length).toBe(1);
      expect(['pending', 'sent'], JSON.stringify(first[0].attributes)).toContain(first[0].attributes.status);
      const [delivery] = await awaitFinalDeliveries(request, alerts[0].id);
      expect(delivery.id).toBe(first[0].id);
      expect(delivery.attributes).toMatchObject({ channel: 'email', status: 'sent' });
      expect(Number(delivery.attributes.attempts)).toBeGreaterThanOrEqual(1);
      expect(typeof delivery.attributes.message).toBe('string');
      expect(Date.parse(String(delivery.attributes.sentAt))).toBeGreaterThanOrEqual(Date.parse(String(alerts[0].attributes.createdAt)));
    }
  });

  test('one alert per watch, slot and episode: a repeated batch and a job run add none', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    const key = slotKey('once');
    const item = observation(target, key);
    await openAndMatch(request, item);
    const [alert] = await awaitAlerts(request, watch.id);
    await awaitFinalDeliveries(request, alert.id);
    expect((await observe(request, machine(), item)).outcome).toBe('unchanged');
    await runFanOut(request);
    expect((await alertsOf(request, watch.id)).map((row) => row.id)).toEqual([alert.id]);
    expect((await deliveriesOf(request, alert.id)).length).toBe(1);
  });

  test('a reopening after a close alerts again', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    const key = slotKey('reopen');
    const first = await openAndMatch(request, observation(target, key));
    expect((await observe(request, machine(), observation(target, key, { status: 'closed' }))).outcome).toBe('closed');
    const second = await openAndMatch(request, observation(target, key));
    expect(second.slot.attributes.episode).not.toBe(first.slot.attributes.episode);
    const alerts = await awaitAlerts(request, watch.id, 2);
    expect(alerts.length).toBe(2);
    expect(new Set(alerts.map((row) => row.attributes.episode))).toEqual(new Set([first.slot.attributes.episode, second.slot.attributes.episode]));
  });

  test('a reopening within match.reopen-quiet-minutes alerts no one; with 0 it alerts', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    const key = slotKey('flap');
    await settings(request, { 'match.reopen-quiet-minutes': 30 });
    try {
      await openAndMatch(request, observation(target, key));
      await awaitAlerts(request, watch.id, 1);
      await observe(request, machine(), observation(target, key, { status: 'closed' }));
      await openAndMatch(request, observation(target, key));
      expect((await alertsOf(request, watch.id)).length, 'the flap guard holds the second episode').toBe(1);
      await settings(request, { 'match.reopen-quiet-minutes': 0 });
      await observe(request, machine(), observation(target, key, { status: 'closed' }));
      await openAndMatch(request, observation(target, key));
      expect((await alertsOf(request, watch.id)).length, 'with the guard off it alerts').toBe(2);
    } finally {
      await settings(request);
    }
  });

  // -------------------------------------------------------------------------------------------
  // R5, R6, C7, C7a: the criteria
  // -------------------------------------------------------------------------------------------

  test('a paused watch and an expired watch are not alerted', async ({ request }) => {
    const target = await newSourceTarget(request);
    const live = await newWatch(request, memberA.client, target.id);
    const paused = await newWatch(request, memberA.client, target.id);
    expect((await patchRecord(request, memberA.client, WATCHES, paused.id, { status: 'paused' })).status).toBe(200);
    // `expiresAt` a moment ahead, then passed: the matcher compares it with its own clock (R5).
    const expiresAt = new Date(Date.now() + 2000).toISOString();
    const expired = await newWatch(request, memberA.client, target.id, { expiresAt });
    await sleep(Math.max(0, Date.parse(expiresAt) + 1000 - Date.now()));
    await openAndMatch(request, observation(target, slotKey('criteria')));
    expect((await alertsOf(request, live.id)).length).toBe(1);
    expect(await alertsOf(request, paused.id)).toEqual([]);
    expect(await alertsOf(request, expired.id)).toEqual([]);
  });

  test("a watch's date window matches an overlapping slot inclusive at both ends, and not a disjoint one", async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id, { dateStart: '2027-03-10', dateEnd: '2027-03-12' });
    const atEnd = slotKey('end');
    const atStart = slotKey('start');
    const after = slotKey('after');
    const before = slotKey('before');
    for (const [key, windowStart, windowEnd] of [
      [atEnd, '2027-03-12', '2027-03-14'],
      [atStart, '2027-03-08', '2027-03-10'],
      [after, '2027-03-13', '2027-03-15'],
      [before, '2027-03-01', '2027-03-09'],
    ] as const) {
      await openAndMatch(request, observation(target, key, { windowStart, windowEnd }));
    }
    const keys = (await alertsOf(request, watch.id)).map((row) => row.attributes.slotKey);
    expect(new Set(keys)).toEqual(new Set([atEnd, atStart]));
  });

  test('a slot without dates matches a watch with a window; a smaller quantity does not match', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id, { dateStart: '2027-05-01', dateEnd: '2027-05-31', quantity: 3 });
    const undated = slotKey('undated');
    const small = slotKey('small');
    const enough = slotKey('enough');
    await openAndMatch(request, observation(target, undated));
    await openAndMatch(request, observation(target, small, { windowStart: '2027-05-10', windowEnd: '2027-05-11', quantity: 2 }));
    await openAndMatch(request, observation(target, enough, { windowStart: '2027-05-10', windowEnd: '2027-05-11', quantity: 3 }));
    const keys = (await alertsOf(request, watch.id)).map((row) => row.attributes.slotKey);
    expect(new Set(keys)).toEqual(new Set([undated, enough]));
  });

  test("a slot shorter than the watch's minDuration does not match", async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id, { minDuration: 3 });
    const short = slotKey('short');
    const long = slotKey('long');
    const single = slotKey('single');
    await openAndMatch(request, observation(target, short, { windowStart: '2027-06-10', windowEnd: '2027-06-11' }));
    await openAndMatch(request, observation(target, long, { windowStart: '2027-06-10', windowEnd: '2027-06-12' }));
    // A slot with one date is that one day (R6): shorter than three.
    await openAndMatch(request, observation(target, single, { windowStart: '2027-06-10' }));
    const keys = (await alertsOf(request, watch.id)).map((row) => row.attributes.slotKey);
    expect(keys).toEqual([long]);
  });

  // -------------------------------------------------------------------------------------------
  // R11, R14, C10, C12: the email
  // -------------------------------------------------------------------------------------------

  test("the email reaches Mailpit with the target's name and window, from the kn_alerting.alert template", async ({ request }) => {
    needMailpit();
    const member = await freshMember(request);
    const target = await newSourceTarget(request, { name: `Harbour room ${Date.now().toString(36)}` });
    const watch = await newWatch(request, member.client, target.id);
    await openAndMatch(request, observation(target, slotKey('mail'), { windowStart: '2027-04-01', windowEnd: '2027-04-03' }));
    const delivery = await finalDeliveryOf(request, watch.id);
    expect(delivery.attributes.status, JSON.stringify(delivery.attributes)).toBe('sent');
    const mail = await waitForMail(request, member.email);
    const name = String(target.attributes.name);
    expect(mail.subject).toBe(`Now available: ${name}`);
    for (const body of [mail.text, mail.html]) {
      expect(body).toContain(name);
      expect(body).toContain('2027-04-01');
      expect(body).toContain('2027-04-03');
    }
    const message = await call(request, admin, 'GET', `${MESSAGES}/${String(delivery.attributes.message)}`);
    expect(message.status, show(message)).toBe(200);
    expect(resourceOf(message).attributes.templateKey).toBe(ALERT_TEMPLATE);
  });

  test('an edited template is used, and the email carries one-click List-Unsubscribe', async ({ request }) => {
    needMailpit();
    const template = await alertTemplate(request);
    const original = template.attributes.subject;
    const edited = await call(request, admin, 'PATCH', `${TEMPLATES}/${template.id}`, {
      data: { type: 'message-templates', id: template.id, attributes: { subject: 'Edited alert: {{ targetName }}' } },
    });
    expect(edited.status, show(edited)).toBe(200);
    try {
      const member = await freshMember(request);
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, member.client, target.id);
      await openAndMatch(request, observation(target, slotKey('edited')));
      expect((await finalDeliveryOf(request, watch.id)).attributes.status).toBe('sent');
      const mail = await waitForMail(request, member.email);
      expect(mail.subject).toBe(`Edited alert: ${String(target.attributes.name)}`);
      const values = mail.headers['list-unsubscribe'] ?? [];
      expect(values.length, 'one List-Unsubscribe header').toBe(1);
      const uris = [...values[0].matchAll(/<([^>]*)>/g)].map((match) => match[1]);
      expect(uris.length, 'one URI, not mailto:').toBe(1);
      const url = new URL(uris[0]);
      registerSecret(url.searchParams.get('t') ?? '');
      expect(url.protocol).not.toBe('mailto:');
      expect(mail.headers['list-unsubscribe-post']).toEqual(['List-Unsubscribe=One-Click']);
    } finally {
      await call(request, admin, 'PATCH', `${TEMPLATES}/${template.id}`, {
        data: { type: 'message-templates', id: template.id, attributes: { subject: original } },
      });
    }
  });

  test('a delivery sent twice (a claim that expired) is one message in the email log', async ({ request }) => {
    needMailpit();
    const member = await freshMember(request);
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, member.client, target.id);
    const item = observation(target, slotKey('twice'));
    await openAndMatch(request, item);
    const delivery = await finalDeliveryOf(request, watch.id);
    expect(delivery.attributes.status).toBe('sent');
    await waitForMail(request, member.email);
    // Every later run and repeated report goes over the same delivery: its send's idempotency key
    // is the delivery's id (C12), so kn-notify answers the first message again.
    await runFanOut(request);
    expect((await observe(request, machine(), item)).outcome).toBe('unchanged');
    await runFanOut(request);
    await sleep(SETTLE_MS);
    const after = await record(request, DELIVERIES, delivery.id);
    expect(after.attributes.message, 'the same message is recorded').toBe(delivery.attributes.message);
    expect(await mailIdsTo(request, member.email), 'one mail').toHaveLength(1);
    const logged = await call(request, admin, 'GET', `${MESSAGES}?filter[to]=${encodeURIComponent(member.email)}&page[size]=10`);
    expect(logged.status, show(logged)).toBe(200);
    expect(Array.isArray(logged.body.data) ? logged.body.data.length : -1, 'one message in the email log').toBe(1);
  });

  test("an unsubscribed member's delivery is skipped as suppressed", async ({ request }) => {
    needMailpit();
    const member = await freshMember(request);
    const suppression = await suppress(request, member.email);
    try {
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, member.client, target.id);
      await openAndMatch(request, observation(target, slotKey('suppressed')));
      const delivery = await finalDeliveryOf(request, watch.id);
      expect(delivery.attributes).toMatchObject({ status: 'skipped', reason: 'suppressed' });
      await sleep(SETTLE_MS);
      expect(await mailIdsTo(request, member.email)).toEqual([]);
    } finally {
      await call(request, admin, 'DELETE', `${SUPPRESSIONS}/${suppression}`);
    }
  });

  test('a member without an email address gets a skipped no-address delivery', async ({ request }) => {
    // A connected app's principal is an active user with no email address (spec p5/08 C12, C14).
    let addressless: Poller | null = null;
    try {
      addressless = await createPoller(request, admin, issuerA as string, [], 'app with no address');
      const target = await newSourceTarget(request);
      const created = await postWatch(request, admin, { target: target.id, member: addressless.principalId });
      expect(created.status, show(created)).toBe(201);
      await openAndMatch(request, observation(target, slotKey('no-address')));
      const delivery = await finalDeliveryOf(request, resourceOf(created).id);
      expect(delivery.attributes).toMatchObject({ status: 'skipped', reason: 'no-address' });
      expect(delivery.attributes.message ?? null).toBeNull();
    } finally {
      await deletePoller(request, admin, addressless);
    }
  });

  test('a delivery older than dispatch.max-age-minutes fails as expired, unsent', async ({ request }) => {
    test.setTimeout(300_000);
    needMailpit();
    // Held pending: a channels key with no provider and no channel sent without an answer (C11),
    // until the alert is past the one minute the setting allows; then the job's claim expires it.
    await settings(request, { 'channels.entitlement-key': channelsKey(), 'channels.when-unavailable': [], 'dispatch.max-age-minutes': 1 });
    try {
      const member = await freshMember(request);
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, member.client, target.id);
      await openAndMatch(request, observation(target, slotKey('expired')));
      const [alert] = await awaitAlerts(request, watch.id);
      const held = await until(
        () => deliveriesOf(request, alert.id),
        (rows) => rows.length === 1 && rows[0].attributes.reason === 'entitlements-unavailable',
        30_000,
      );
      expect(held[0]?.attributes, JSON.stringify(held.map((row) => row.attributes))).toMatchObject({ status: 'pending', reason: 'entitlements-unavailable' });
      // The setting's window is the wait.
      await sleep(Math.max(0, Date.parse(String(alert.attributes.createdAt)) + 65_000 - Date.now()));
      await runFanOut(request);
      const [delivery] = await awaitFinalDeliveries(request, alert.id);
      expect(delivery.attributes).toMatchObject({ status: 'failed', reason: 'expired' });
      expect(delivery.attributes.message ?? null).toBeNull();
      expect(await mailIdsTo(request, member.email)).toEqual([]);
    } finally {
      await settings(request);
    }
  });

  // -------------------------------------------------------------------------------------------
  // R10, C11: entitlement gating. kn-billing is absent until the last of these cases.
  // -------------------------------------------------------------------------------------------

  test('with the key set and kn-billing not installed, when-unavailable channels are sent', async ({ request }) => {
    await settings(request, { 'channels.entitlement-key': channelsKey() });
    try {
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, memberA.client, target.id);
      await openAndMatch(request, observation(target, slotKey('unavailable')));
      expect((await finalDeliveryOf(request, watch.id)).attributes).toMatchObject({ channel: 'email', status: 'sent' });
    } finally {
      await settings(request);
    }
  });

  test('with no key set, every channel the watch names is sent', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id, { channels: ['email'] });
    await openAndMatch(request, observation(target, slotKey('ungated')));
    const [alert] = await awaitAlerts(request, watch.id);
    const deliveries = await awaitFinalDeliveries(request, alert.id);
    expect(deliveries.map((row) => row.attributes.channel)).toEqual(['email']);
    for (const row of deliveries) expect(row.attributes.status).toBe('sent');
  });

  test('with kn-billing installed and a channels key set, an unentitled channel is skipped as not-entitled', async ({ request, moduleFixture }) => {
    test.skip(billingUrl === null, 'needs KN_BILLING_URL: kn-billing from compose/modules.yaml (spec C20)');
    test.setTimeout(300_000);
    const key = channelsKey();
    let billingVersion: string | null = null;
    let billingInstall: string | null = null;
    let plan: string | null = null;
    try {
      billingVersion = await registerVersion(request, platformAdmin as Client, proxyBilling(moduleFixture));
      billingInstall = await install(request, admin, billingVersion);
      // Every member's plan: the default plan, whose list for the key names no channel.
      plan = await defaultPlan(request, { [key]: [] });
      await settings(request, { 'channels.entitlement-key': key });
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, memberA.client, target.id);
      await openAndMatch(request, observation(target, slotKey('entitled')));
      expect((await finalDeliveryOf(request, watch.id)).attributes).toMatchObject({ channel: 'email', status: 'skipped', reason: 'not-entitled' });
    } finally {
      await settings(request);
      if (plan !== null) {
        await call(request, admin, 'PATCH', `/api/kn_billing_plans/${plan}`, { data: { type: 'kn_billing_plans', id: plan, attributes: { active: false } } });
      }
      await uninstallQuietly(request, admin, billingInstall, true);
      if (billingVersion !== null) await call(request, platformAdmin as Client, 'DELETE', `${REGISTRY}/${billingVersion}`);
    }
  });

  // -------------------------------------------------------------------------------------------
  // R12, C13: the summary event
  // -------------------------------------------------------------------------------------------

  test('an opening that alerted publishes kn-alerting.slot-opened, and a flow on it starts once', async ({ request }) => {
    const flow = await createEventFlow(request, SLOT_OPENED);
    try {
      const target = await newSourceTarget(request);
      await newWatch(request, memberA.client, target.id);
      const item = observation(target, slotKey('event'));
      await openAndMatch(request, item);
      const runs = await until(() => flowRunsFor(request, flow.id, target.id), (found) => found.length > 0, 60_000);
      expect(runs.length, 'the flow started').toBe(1);
      expect(runs[0].attributes.trigger).toMatchObject({ type: 'event', event: SLOT_OPENED });
      // A repeated report and a job run publish nothing new.
      expect((await observe(request, machine(), item)).outcome).toBe('unchanged');
      await runFanOut(request);
      await sleep(SETTLE_MS);
      expect((await flowRunsFor(request, flow.id, target.id)).length, 'it started once').toBe(1);
    } finally {
      await call(request, admin, 'DELETE', `/api/flows/${flow.id}`);
    }
  });

  test('the event carries the target, slot, window and matchedWatches, and no member id', async ({ request }) => {
    const flow = await createEventFlow(request, SLOT_OPENED);
    try {
      const target = await newSourceTarget(request, { category: 'acceptance-rooms' });
      await newWatch(request, memberA.client, target.id);
      await newWatch(request, memberB.client, target.id);
      const key = slotKey('payload');
      const { slot } = await openAndMatch(request, observation(target, key, { windowStart: '2027-07-01', windowEnd: '2027-07-02', quantity: 4 }));
      const runs = await until(() => flowRunsFor(request, flow.id, target.id), (found) => found.length > 0, 60_000);
      expect(runs.length).toBe(1);
      const input = runs[0].attributes.input as Record<string, unknown>;
      expect(input).toMatchObject({
        target: {
          id: target.id,
          name: target.attributes.name,
          source: target.attributes.source,
          externalId: target.attributes.externalId,
          category: 'acceptance-rooms',
        },
        slotKey: key,
        episode: slot.attributes.episode,
        windowStart: '2027-07-01',
        windowEnd: '2027-07-02',
        quantity: 4,
        matchedWatches: 2,
      });
      expect(Number.isNaN(Date.parse(String(input.openedAt))), `openedAt ${String(input.openedAt)}`).toBe(false);
      const text = JSON.stringify(input);
      for (const member of [memberA, memberB]) {
        expect(text, 'no member id').not.toContain(member.userId);
        expect(text, 'no member address').not.toContain(member.email);
      }
      expect(Object.keys(input).sort()).toEqual(
        ['episode', 'matchedWatches', 'openedAt', 'quantity', 'slotKey', 'target', 'windowEnd', 'windowStart'].sort(),
      );
    } finally {
      await call(request, admin, 'DELETE', `/api/flows/${flow.id}`);
    }
  });

  test('an opening that alerted no one publishes nothing', async ({ request }) => {
    const flow = await createEventFlow(request, SLOT_OPENED);
    try {
      const target = await newSourceTarget(request);
      await openAndMatch(request, observation(target, slotKey('nobody')));
      await runFanOut(request);
      await sleep(SETTLE_MS);
      expect(await flowRunsFor(request, flow.id, target.id)).toEqual([]);
    } finally {
      await call(request, admin, 'DELETE', `/api/flows/${flow.id}`);
    }
  });

  // -------------------------------------------------------------------------------------------
  // C8, C9: pages and the job
  // -------------------------------------------------------------------------------------------

  test('an opening of more watches than one page is finished by job runs, each alert once', async ({ request }) => {
    test.setTimeout(300_000);
    const member = await freshMember(request);
    const target = await newSourceTarget(request);
    const watches: string[] = [];
    for (let i = 0; i < 25; i += 1) watches.push((await newWatch(request, member.client, target.id)).id);
    const key = slotKey('pages');
    await settings(request, { 'fanout.page-size': 10, 'fanout.max-pages-per-run': 1 });
    try {
      const result = await observe(request, machine(), observation(target, key));
      expect(result.outcome).toBe('opened');
      // The inline run does one page per opening (C9); the job runs finish the rest.
      const firstPage = await until(() => alertsWithKey(request, key), (rows) => rows.length >= 10, 45_000);
      expect(firstPage.length).toBe(10);
      let slot = await record(request, SLOTS, result.slot as string);
      expect(slot.attributes.matchedEpisode ?? null, 'not matched after the first page').not.toBe(slot.attributes.episode);
      for (let run = 0; run < 6 && slot.attributes.matchedEpisode !== slot.attributes.episode; run += 1) {
        await runFanOut(request);
        slot = await record(request, SLOTS, result.slot as string);
      }
      expect(slot.attributes.matchedEpisode, JSON.stringify(slot.attributes)).toBe(slot.attributes.episode);
      const alerts = await alertsWithKey(request, key);
      expect(alerts.length).toBe(25);
      expect(new Set(alerts.map((row) => relatedId(row, 'watch')))).toEqual(new Set(watches));
    } finally {
      await settings(request);
    }
  });

  test('with the inline run off (fanout.inline-seconds 0), the job run sends the deliveries', async ({ request }) => {
    await settings(request, { 'fanout.inline-seconds': 0 });
    try {
      const target = await newSourceTarget(request);
      const watch = await newWatch(request, memberA.client, target.id);
      const result = await observe(request, machine(), observation(target, slotKey('job')));
      expect(result.outcome).toBe('opened');
      await sleep(SETTLE_MS);
      expect(await alertsOf(request, watch.id), 'no inline run').toEqual([]);
      const run = await runFanOut(request);
      expect(outputCount(run, 'alerts')).toBeGreaterThanOrEqual(1);
      expect(outputCount(run, 'sent')).toBeGreaterThanOrEqual(1);
      await awaitMatched(request, result.slot as string);
      const delivery = await finalDeliveryOf(request, watch.id);
      expect(delivery.attributes.status).toBe('sent');
    } finally {
      await settings(request);
    }
  });

  // -------------------------------------------------------------------------------------------
  // R17 (01's deferred cases): what members read
  // -------------------------------------------------------------------------------------------

  test('a member reads the alerts and deliveries of their own watch and no other\'s', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watchA = await newWatch(request, memberA.client, target.id);
    const watchB = await newWatch(request, memberB.client, target.id);
    const key = slotKey('own');
    await openAndMatch(request, observation(target, key));
    const [alertA] = await awaitAlerts(request, watchA.id);
    const [alertB] = await awaitAlerts(request, watchB.id);
    const [deliveryA] = await awaitFinalDeliveries(request, alertA.id);
    const [deliveryB] = await awaitFinalDeliveries(request, alertB.id);

    expect((await alertsWithKey(request, key, memberA.client)).map((row) => row.id)).toEqual([alertA.id]);
    expect((await call(request, memberA.client, 'GET', `/api/${ALERTS}/${alertA.id}`)).status).toBe(200);
    expectError(await call(request, memberA.client, 'GET', `/api/${ALERTS}/${alertB.id}`), 404, 'NOT_FOUND');
    expect((await deliveriesOf(request, alertA.id, memberA.client)).map((row) => row.id)).toEqual([deliveryA.id]);
    expect(await deliveriesOf(request, alertB.id, memberA.client)).toEqual([]);
    expect((await call(request, memberA.client, 'GET', `/api/${DELIVERIES}/${deliveryA.id}`)).status).toBe(200);
    expectError(await call(request, memberA.client, 'GET', `/api/${DELIVERIES}/${deliveryB.id}`), 404, 'NOT_FOUND');
  });

  test('deleting a watch deletes its alerts and deliveries', async ({ request }) => {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    await openAndMatch(request, observation(target, slotKey('cascade')));
    const [alert] = await awaitAlerts(request, watch.id);
    const [delivery] = await awaitFinalDeliveries(request, alert.id);
    const deleted = await call(request, memberA.client, 'DELETE', `/api/${WATCHES}/${watch.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    expectError(await call(request, admin, 'GET', `/api/${ALERTS}/${alert.id}`), 404, 'NOT_FOUND');
    expectError(await call(request, admin, 'GET', `/api/${DELIVERIES}/${delivery.id}`), 404, 'NOT_FOUND');
    expect(await deliveriesOf(request, alert.id)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R15: tenants
  // -------------------------------------------------------------------------------------------

  test("a second tenant's poller never alerts the first tenant's members", async ({ request }) => {
    const owner = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    test.skip(issuerB === null, 'needs TENANT_B_ISSUER: tenant B mints its own machine token');
    test.setTimeout(300_000);
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, memberA.client, target.id);
    const key = slotKey('tenant');
    let otherInstall: string | null = null;
    let otherPoller: Poller | null = null;
    try {
      otherInstall = await install(request, owner, versionId as string);
      await setFanOutActive(request, false, owner);
      otherPoller = await createPoller(request, owner, issuerB as string, [INGEST_PERMISSION], 'tenant B poller');
      await awaitIngestReady(request, otherPoller.client);
      // The same source, external id and slot key as tenant A's target: tenant B registered none.
      const onB = await observe(request, otherPoller.client, observation(target, key));
      expect(onB).toEqual({ outcome: 'unknown-target', slot: null });
      await runFanOut(request);
      await sleep(SETTLE_MS);
      expect(await alertsOf(request, watch.id)).toEqual([]);
      expect(await listed(request, admin, SLOTS, `filter[slotKey][eq]=${encodeURIComponent(key)}`)).toEqual([]);
    } finally {
      await deletePoller(request, owner, otherPoller);
      await uninstallQuietly(request, owner, otherInstall, true);
    }
  });

  // -------------------------------------------------------------------------------------------
  // C1: the upgrade
  // -------------------------------------------------------------------------------------------

  test(process.env.KN_ALERTING_P6_13 === '1'
    ? 'the upgrade from 0.2.3 preserves targets and watches and requires the reviewed new consent'
    : "the upgrade from 01's version shows the widened consent and applies without allowDestructive", async ({ request, moduleFixture }) => {
    const owner = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN: tenant A already has this version installed');
    test.skip(previousAlertingUrl === null, "needs KN_ALERTING_PREVIOUS_URL: kn-alerting at slice p6/01's version beside the stack");
    test.setTimeout(300_000);
    let previousVersion: string | null = null;
    let otherInstall: string | null = null;
    try {
      previousVersion = await registerVersion(request, platformAdmin as Client, proxyPreviousAlerting(moduleFixture));
      const winsBuilt = moduleVersion === '0.3.0';
      let retainedTarget: string | null = null;
      let retainedWatch: string | null = null;
      if (winsBuilt) {
        const previous = await call(request, platformAdmin as Client, 'GET', `${REGISTRY}/${previousVersion}`);
        expect(previous.status, show(previous)).toBe(200);
        expect(resourceOf(previous).attributes.version, 'the P6/13 upgrade predecessor is 0.2.3').toBe('0.2.3');
      }
      otherInstall = await install(request, owner, previousVersion);
      if (winsBuilt) {
        const target = await postTarget(request, owner, { source: 'acc-p613-upgrade', externalId: `preserved-${otherInstall}`, name: 'Preserved across upgrade' });
        expect(target.status, show(target)).toBe(201);
        retainedTarget = resourceOf(target).id;
        const watch = await postWatch(request, owner, { target: retainedTarget });
        expect(watch.status, show(watch)).toBe(201);
        retainedWatch = resourceOf(watch).id;
      }
      const planned = { operation: 'upgrade' as const, installId: otherInstall, versionId: versionId as string };
      const plan = await planOf(request, owner, planned);
      expect(blockersOf(plan), show(plan)).toEqual([]);
      const consent = JSON.stringify(planAttributes(plan).consent ?? {});
      for (const widened of ['observation-batches', INGEST_PERMISSION, 'fan-out', 'kn-notify.send', 'kn-billing.entitlements', 'kn_alerting_slots', 'users']) {
        expect(consent, `the consent names ${widened}`).toContain(widened);
      }
      if (winsBuilt) {
        for (const widened of ['kn_alerting_wins', 'kn_alerting_target_catalog', 'KN_ALERTING__WIN', 'KN_ALERTING__RESOLVE_TARGET', 'win-publications', 'recent-wins', 'win-stats', 'target-resolutions']) {
          expect(consent, `the consent names ${widened}`).toContain(widened);
        }
        expectError(await applyOf(request, owner, planned, resourceOf(plan).id, false), 409, 'DESTRUCTIVE_NOT_ALLOWED');
      }
      await planAndApply(request, owner, planned, winsBuilt);
      const upgraded = await awaitActive(request, owner, otherInstall);
      expect(relatedId(upgraded, 'moduleVersion') ?? versionId).toBe(versionId);
      if (retainedTarget !== null && retainedWatch !== null) {
        expect((await call(request, owner, 'GET', `/api/kn_alerting_targets/${retainedTarget}`)).status).toBe(200);
        const retained = await call(request, owner, 'GET', `/api/${WATCHES}/${retainedWatch}`);
        expect(retained.status, show(retained)).toBe(200);
        expect(relatedId(resourceOf(retained), 'target')).toBe(retainedTarget);
      }
    } finally {
      await uninstallQuietly(request, owner, otherInstall, true);
      if (previousVersion !== null) await call(request, platformAdmin as Client, 'DELETE', `${REGISTRY}/${previousVersion}`);
    }
  });
});

