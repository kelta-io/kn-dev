/**
 * kn-alerting's push channel (kn-dev specs/p6/14-browser-push-alerting.md R17–R19).
 *
 * A member's watch lists `email` and `push`. Each opening makes one delivery per channel: the mail is
 * read from Mailpit and the push from the push service stand-in, which plays the member's browser. No
 * case contacts a real push service. A case that cannot reach the stand-in, Mailpit or kn-billing
 * fails; none is skipped for it.
 *
 * As in dispatch.spec.ts, `beforeAll` installs kn-alerting for tenant A and pauses the packaged
 * schedule, so only the inline run and the runs a case starts work. Each case makes its own member,
 * who signs in through a portal app (only an app's token may enroll a browser).
 */
import type { APIRequestContext } from '@playwright/test';

import {
  DELIVERIES, INGEST_PERMISSION, MEMBER_GRANTS, REGISTRY, WATCHES, admitted, awaitAlerts, awaitFinalDeliveries, awaitIngestReady, awaitMatched,
  billingUrl, channelsKey, createPoller, deactivate, defaultPlan, deletePoller, deliveriesOf, dispatchUnavailable, install, issuerA, mailIdsTo,
  newSourceTarget, newWatch, observation, observe, outputCount, profileWith, proxyAlerting, proxyBilling, putSettings, readMail, record,
  registerVersion, runFanOut, setFanOutActive, slotKey, uninstallQuietly, userOn, MAIL_TIMEOUT_MS,
  type Caller, type Observation, type Poller,
} from '../support/alerting';
import { admin, call, create, platformAdmin, show, sleep, until, type Client, type Resource } from '../support/api';
import { signInThroughApp } from '../support/portal-app';
import { enrolledBrowser, pushApp, type Browser, type PushApp } from '../support/push';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

const BASE_SETTINGS: Readonly<Record<string, unknown>> = { 'slots.seen-write-seconds': 0, 'match.reopen-quiet-minutes': 0 };
const CATEGORY = 'availability-alerts';
const PREFERENCES = 'notification-preferences';
const BOTH = ['email', 'push'];
/** How long a case waits before it reads that nothing more came. */
const SETTLE_MS = 5000;

test.describe('kn-alerting: push (spec p6/14)', forSlice('p6/14'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext;
  let versionId: string | null = null;
  let installId: string | null = null;
  let poller: Poller | null = null;
  let app: PushApp | null = null;
  let memberProfile = '';
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    test.setTimeout(240_000);
    const why = dispatchUnavailable(platformAdmin);
    expect(why, why ?? '').toBeNull();
    context = await playwright.request.newContext();
    versionId = await registerVersion(context, platformAdmin as Client, proxyAlerting(moduleFixture));
    installId = await install(context, admin, versionId);
    await putSettings(context, installId, BASE_SETTINGS);
    await setFanOutActive(context, false);
    poller = await createPoller(context, admin, issuerA as string, [INGEST_PERMISSION]);
    await awaitIngestReady(context, poller.client);
    memberProfile = await profileWith(context, { ...MEMBER_GRANTS, [PREFERENCES]: { canRead: true, canCreate: true, canEdit: true } });
    app = await pushApp(context);
  });

  test.afterAll(async () => {
    if (context === undefined) return;
    await deletePoller(context, admin, poller);
    for (const user of users) await deactivate(context, user);
    if (app !== null) await app.remove(context);
    await uninstallQuietly(context, admin, installId, true);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `${REGISTRY}/${versionId}`);
    await context.dispose();
  });

  interface Member extends Caller {
    /** The mails they had before any alert: the invitation and the sign-in link. */
    readonly before: readonly string[];
  }

  /** A fresh member, signed in through the app. */
  async function newMember(request: APIRequestContext): Promise<Member> {
    const made = await userOn(request, memberProfile, 'PORTAL', 'a member with push');
    users.push(made.userId);
    const client = await signInThroughApp(request, (app as PushApp).portal, made);
    await admitted(request, client, `/api/${WATCHES}?page[size]=1`);
    return { ...made, client, before: await mailIdsTo(request, made.email) };
  }

  function enroll(request: APIRequestContext, member: Member): Promise<Browser> {
    return enrolledBrowser(request, app as PushApp, member.client);
  }

  interface Opened { readonly target: Resource; readonly item: Observation; readonly alert: Resource; readonly deliveries: Readonly<Record<string, Resource>> }

  /**
   * `member` watches a new target on email and push, and a slot of it opens; waits for both outcomes.
   * With `pushWaits`, the push has only been decided once and waits for its next attempt.
   */
  async function openingFor(request: APIRequestContext, member: Member, pushWaits = false): Promise<Opened> {
    const target = await newSourceTarget(request);
    const watch = await newWatch(request, member.client, target.id, { channels: BOTH });
    const item = observation(target, slotKey('push'));
    const result = await observe(request, (poller as Poller).client, item);
    expect(result.outcome, JSON.stringify(result)).toBe('opened');
    await awaitMatched(request, result.slot as string);
    const alerts = await awaitAlerts(request, watch.id);
    expect(alerts.length).toBe(1);
    const rows = pushWaits
      ? await until(
          () => deliveriesOf(request, alerts[0].id),
          (found) => found.length === 2 && found.every((row) => (row.attributes.channel === 'push' ? row.attributes.reason !== null : row.attributes.status !== 'pending')),
          45_000,
        )
      : await awaitFinalDeliveries(request, alerts[0].id);
    expect(rows.map((row) => String(row.attributes.channel)).sort()).toEqual(BOTH);
    return { target, item, alert: alerts[0], deliveries: Object.fromEntries(rows.map((row) => [String(row.attributes.channel), row])) };
  }

  /** The ids of the alert mails `member` has. */
  async function alertMails(request: APIRequestContext, member: Member): Promise<string[]> {
    return (await mailIdsTo(request, member.email)).filter((id) => !member.before.includes(id));
  }

  /** Waits for the one alert mail of `opened`. */
  async function expectMail(request: APIRequestContext, member: Member, opened: Opened): Promise<void> {
    const ids = await until(() => alertMails(request, member), (found) => found.length > 0, MAIL_TIMEOUT_MS);
    expect(ids.length, 'one alert mail').toBe(1);
    expect((await readMail(request, ids[0])).subject).toContain(String(opened.target.attributes.name));
  }

  /** Waits for the browser's one push of `opened`. */
  async function expectPush(browser: Browser, opened: Opened): Promise<void> {
    await expect.poll(async () => (await browser.received()).length, { timeout: 30_000 }).toBe(1);
    const [push] = await browser.received();
    expect(push.status).toBe(201);
    expect(push.payload).toMatchObject({ title: `Now available: ${String(opened.target.attributes.name)}`, route: '/' });
    expect(String(push.payload.body)).toContain('A slot you watch has opened');
  }

  test('an opening sends email and push once each', async ({ request }) => {
    const member = await newMember(request);
    const browser = await enroll(request, member);
    const opened = await openingFor(request, member);
    for (const channel of BOTH) {
      expect(opened.deliveries[channel].attributes, channel).toMatchObject({ status: 'sent', attempts: 1 });
      expect(typeof opened.deliveries[channel].attributes.message).toBe('string');
    }
    expect(opened.deliveries.push.attributes.message).not.toBe(opened.deliveries.email.attributes.message);
    await expectPush(browser, opened);
    await expectMail(request, member, opened);
    await sleep(SETTLE_MS);
    expect((await browser.received()).length, 'one push').toBe(1);
    expect((await alertMails(request, member)).length, 'one mail').toBe(1);
  });

  test('a member with no browser is skipped as no-device and still gets email', async ({ request }) => {
    const member = await newMember(request);
    const opened = await openingFor(request, member);
    expect(opened.deliveries.push.attributes).toMatchObject({ status: 'skipped', reason: 'no-device' });
    expect(opened.deliveries.email.attributes).toMatchObject({ status: 'sent' });
    await expectMail(request, member, opened);
  });

  test('a member who turned the category off gets no push', async ({ request }) => {
    const member = await newMember(request);
    const browser = await enroll(request, member);
    const off = await create(request, member.client, `/api/${PREFERENCES}`, PREFERENCES, { event: CATEGORY, channel: 'push', enabled: false });
    expect(off.status, show(off)).toBe(201);
    const opened = await openingFor(request, member);
    expect(opened.deliveries.push.attributes).toMatchObject({ status: 'skipped', reason: 'preference' });
    expect(opened.deliveries.email.attributes).toMatchObject({ status: 'sent' });
    await expectMail(request, member, opened);
    await sleep(SETTLE_MS);
    expect(await browser.received()).toEqual([]);
  });

  test("push needs the plan's channel", async ({ request, moduleFixture }) => {
    expect(billingUrl, 'needs KN_BILLING_URL: kn-billing beside the stack').not.toBeNull();
    test.setTimeout(420_000);
    const installed = installId as string;
    const key = channelsKey();
    const plans: string[] = [];
    let billingVersion: string | null = null;
    let billingInstall: string | null = null;
    const retire = async (plan: string): Promise<void> => {
      await call(request, admin, 'PATCH', `/api/kn_billing_plans/${plan}`, { data: { type: 'kn_billing_plans', id: plan, attributes: { active: false } } });
    };
    try {
      await putSettings(request, installed, { ...BASE_SETTINGS, 'channels.entitlement-key': key });

      // No answer from kn-billing (it is not installed): email is sent, and push waits for an answer.
      const unanswered = await newMember(request);
      const first = await enroll(request, unanswered);
      const withoutBilling = await openingFor(request, unanswered, true);
      expect(withoutBilling.deliveries.email.attributes).toMatchObject({ status: 'sent' });
      expect(withoutBilling.deliveries.push.attributes).toMatchObject({ status: 'pending', reason: 'entitlements-unavailable' });

      billingVersion = await registerVersion(request, platformAdmin as Client, proxyBilling(moduleFixture));
      billingInstall = await install(request, admin, billingVersion);

      // A plan that lists only email.
      plans.push(await defaultPlan(request, { [key]: ['email'] }));
      const basic = await newMember(request);
      const second = await enroll(request, basic);
      const withoutPush = await openingFor(request, basic);
      expect(withoutPush.deliveries.email.attributes).toMatchObject({ status: 'sent' });
      expect(withoutPush.deliveries.push.attributes).toMatchObject({ status: 'skipped', reason: 'not-entitled' });

      // The push that waited gets its answer on a later run: not entitled.
      const waited = withoutBilling.deliveries.push.id;
      const answered = await until(
        async () => {
          await runFanOut(request);
          await sleep(2000);
          return record(request, DELIVERIES, waited);
        },
        (row) => row.attributes.status !== 'pending',
        120_000,
      );
      expect(answered.attributes).toMatchObject({ status: 'skipped', reason: 'not-entitled' });
      await retire(plans[0]);

      // A plan that lists push as well.
      plans.push(await defaultPlan(request, { [key]: BOTH }));
      const paid = await newMember(request);
      const third = await enroll(request, paid);
      const withPush = await openingFor(request, paid);
      expect(withPush.deliveries.email.attributes).toMatchObject({ status: 'sent' });
      expect(withPush.deliveries.push.attributes).toMatchObject({ status: 'sent' });
      await expectPush(third, withPush);
      expect(await first.received()).toEqual([]);
      expect(await second.received()).toEqual([]);
    } finally {
      await putSettings(request, installed, BASE_SETTINGS);
      for (const plan of plans) await retire(plan);
      await uninstallQuietly(request, admin, billingInstall, true);
      if (billingVersion !== null) await call(request, platformAdmin as Client, 'DELETE', `${REGISTRY}/${billingVersion}`);
    }
  });

  test('a repeated run sends nothing twice', async ({ request }) => {
    const member = await newMember(request);
    const browser = await enroll(request, member);
    const opened = await openingFor(request, member);
    await expectPush(browser, opened);
    await expectMail(request, member, opened);
    expect((await observe(request, (poller as Poller).client, opened.item)).outcome).toBe('unchanged');
    for (let run = 0; run < 2; run += 1) {
      const done = await runFanOut(request);
      for (const count of ['alerts', 'sent', 'failed', 'retrying']) expect(outputCount(done, count), count).toBe(0);
    }
    await sleep(SETTLE_MS);
    expect((await browser.received()).length, 'one push').toBe(1);
    expect((await alertMails(request, member)).length, 'one mail').toBe(1);
    const rows = await deliveriesOf(request, opened.alert.id);
    expect(rows.length).toBe(2);
    for (const channel of BOTH) {
      const now = await record(request, DELIVERIES, opened.deliveries[channel].id);
      expect(now.attributes, channel).toMatchObject({ status: 'sent', attempts: 1, message: opened.deliveries[channel].attributes.message });
    }
  });
});
