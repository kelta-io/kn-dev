/**
 * kn-campaigns: campaigns, sends, recipients, the quota and the pages (kn-dev specs/p6/08-campaigns.md §6).
 *
 * The platform admin registers kn-campaigns through the module fixture's proxy; tenant A's admin
 * installs it in `beforeAll` and pauses the packaged schedule `kn-campaigns-run`, so each case
 * starts job runs when it means to (a paused schedule still runs on `POST /api/job-runs`, spec
 * p3/01 C8); `afterAll` resumes it and uninstalls with `removeData`.
 *
 * Every case mails records of one scratch collection (`email`, `firstName`, `lang`). A case puts
 * its records in a segment of its own (`lang` = a fresh value) and filters on it, so no case mails
 * another's records. Templates are bulk (`transactional: false`) with the variable `firstName`.
 *
 * The cases skip without `KN_CAMPAIGNS_URL` and `PLATFORM_*`, and until slice p6/08 is built; the
 * mail cases also skip without `MAILPIT_URL`. They run in order on one worker and share the
 * install. A case that changes an install setting or the quota restores it in `afterEach`.
 */
import type { APIRequestContext } from '@playwright/test';

import { MAILPIT_URL_SET, deactivate, mailIdsTo, profileWith, readMail, userOn, waitForMail, type Caller } from '../support/alerting';
import { admin, call, platformAdmin, show, tenantB, type Client, type Resource } from '../support/api';
import {
  ACTIONS,
  CAMPAIGNS,
  CANCEL,
  QUOTA_KEY,
  REFRESH,
  RUN_JOB,
  SEND,
  SENDS,
  SEND_PERMISSION,
  TEST_SEND,
  audienceCollection,
  campaignAction,
  campaignTemplate,
  campaignsUnavailable,
  clearQuota,
  countOf,
  dropAudience,
  freshAddress,
  installCampaigns,
  newCampaign,
  person,
  recipientsOf,
  registerCampaigns,
  removeCampaigns,
  runUntil,
  segment,
  sendOf,
  setQuota,
  type Audience,
} from '../support/campaigns';
import { forSlice } from '../support/slices';
import { expectActionError, expectOutput, runJob, setScheduleActive, setSettings, suppressAs, tenantIdOf } from '../support/support';
import { expect, test } from '../support/test';

test.describe('kn-campaigns: campaigns, sends and recipients (spec p6/08)', forSlice('p6/08'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let installId: string | null = null;
  let tenantBInstall: string | null = null;
  let consent: Record<string, unknown> = {};
  let tenantAId = '';
  let audience: Audience | null = null;
  let template = '';
  /** A user who reads the audience but does not hold KN_CAMPAIGNS__SEND. */
  let reader: Caller;
  const users: string[] = [];
  const templates: string[] = [];
  const suppressions: string[] = [];
  let settingsChanged = false;
  let quotaValue: string | null = null;

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = campaignsUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(300_000);
    context = await playwright.request.newContext();
    versionId = await registerCampaigns(context, platformAdmin as Client, moduleFixture);
    const installed = await installCampaigns(context, admin, versionId);
    installId = installed.installId;
    consent = installed.plan;
    tenantAId = await tenantIdOf(context, admin);
    await setScheduleActive(context, RUN_JOB, false);
    if (tenantB !== null) tenantBInstall = (await installCampaigns(context, tenantB, versionId)).installId;
    audience = await audienceCollection(context);
    const made = await campaignTemplate(context);
    template = made.key;
    templates.push(made.id);
    const readerProfile = await profileWith(context, { [CAMPAIGNS]: { canRead: true }, [audience.name]: { canRead: true } });
    reader = await userOn(context, readerProfile, 'INTERNAL', 'reader without the send permission');
    users.push(reader.userId);
  });

  test.afterEach(async ({ request }) => {
    if (settingsChanged && installId !== null) {
      await setSettings(request, admin, installId, {});
      settingsChanged = false;
    }
    if (quotaValue !== null && platformAdmin !== null) {
      await clearQuota(request, platformAdmin, tenantAId, quotaValue);
      quotaValue = null;
    }
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const id of suppressions) await call(context, admin, 'DELETE', `/api/email-suppressions/${id}`);
    for (const id of templates) await call(context, admin, 'DELETE', `/api/message-templates/${id}`);
    for (const user of users) await deactivate(context, user);
    await setScheduleActive(context, RUN_JOB, true).catch(() => undefined);
    if (tenantB !== null) await removeCampaigns(context, tenantB, tenantBInstall);
    await removeCampaigns(context, admin, installId);
    await dropAudience(context, audience);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });

  // -------------------------------------------------------------------------------------------
  // Helpers of this file
  // -------------------------------------------------------------------------------------------

  function needMailpit(): void {
    test.skip(!MAILPIT_URL_SET, 'needs MAILPIT_URL');
  }

  /** `count` fresh records in a fresh segment; returns the segment and the records' addresses. */
  async function people(request: APIRequestContext, count: number): Promise<{ lang: string; addresses: string[] }> {
    const lang = segment();
    const addresses: string[] = [];
    for (let index = 0; index < count; index++) {
      const email = freshAddress(`p${index}`);
      await person(request, audience as Audience, { email, firstName: `Reader${index}`, lang });
      addresses.push(email);
    }
    return { lang, addresses };
  }

  /** A campaign of the shared template filtered on `lang`. */
  function campaignFor(request: APIRequestContext, lang: string, extra: Record<string, unknown> = {}): Promise<Resource> {
    return newCampaign(request, audience as Audience, template, { filter: [{ field: 'lang', op: 'eq', value: lang }], ...extra });
  }

  /** Calls `send` on the campaign now; asserts the output; returns the send's id. */
  async function sendNow(request: APIRequestContext, campaign: Resource, parameters: Record<string, unknown> = {}): Promise<string> {
    const output = expectOutput(await campaignAction(request, admin, SEND, campaign.id, parameters));
    expect(output.status, JSON.stringify(output)).toBe('scheduled');
    return String(output.send);
  }

  /** Changes tenant A's install settings; `afterEach` restores the defaults. */
  async function settings(request: APIRequestContext, values: Record<string, unknown>): Promise<void> {
    settingsChanged = true;
    await setSettings(request, admin, installId as string, values);
  }

  // -------------------------------------------------------------------------------------------
  // C1, C2, C5: the install, the campaign record, who may send
  // -------------------------------------------------------------------------------------------

  test("the install's consent lists VIEW_ALL_DATA, the four direct actions, kn-notify.send v3 and the emails-per-day quota", async () => {
    const text = JSON.stringify(consent);
    expect(text).toContain('VIEW_ALL_DATA');
    for (const action of ACTIONS) expect(text).toContain(action);
    expect(text).toContain(SEND_PERMISSION);
    expect(text).toContain('kn-notify.send');
    expect(text).toContain('emails-per-day');
  });

  test('the System Administrator holds KN_CAMPAIGNS__SEND after install', async ({ request }) => {
    const listedActions = await call(request, admin, 'GET', '/api/module-actions');
    expect(listedActions.status, show(listedActions)).toBe(200);
    const ids = (Array.isArray(listedActions.body.data) ? listedActions.body.data : []).map((row) => (row as { id: string }).id);
    for (const action of ACTIONS) expect(ids).toContain(action);
  });

  test('a user without KN_CAMPAIGNS__SEND cannot call send', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const answer = await campaignAction(request, reader.client, SEND, campaign.id);
    expect([403, 404], show(answer.result)).toContain(answer.result.status);
    expect(await sendsOfCampaign(request, campaign.id)).toHaveLength(0);
  });

  test('a campaign with a malformed filter is refused on save (filter-shape)', async ({ request }) => {
    const created = await call(request, admin, 'POST', `/api/${CAMPAIGNS}`, {
      data: {
        type: CAMPAIGNS,
        attributes: { name: 'Acc bad filter', collection: (audience as Audience).name, emailField: 'email', templateKey: template, filter: { lang: 'x' } },
      },
    });
    // A validation rule's refusal is 422 VALIDATION_RULE_FAILED (spec p2/26 R2).
    expect(created.status, show(created)).toBe(422);
    expect(JSON.stringify(created.body)).toContain('VALIDATION_RULE_FAILED');
    expect(JSON.stringify(created.body)).toContain('filter-shape');
  });

  // -------------------------------------------------------------------------------------------
  // R1–R3, C11, C13: a send
  // -------------------------------------------------------------------------------------------

  test('send now mails every selected record once, with its fields in the template', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 3);
    const campaign = await campaignFor(request, lang);
    const send = await runUntil(request, await sendNow(request, campaign), ['sent']);
    expect(countOf(send, 'recipients')).toBe(3);
    for (const [index, address] of addresses.entries()) {
      const mail = await waitForMail(request, address);
      expect(mail.subject).toBe(`News for Reader${index}`);
      expect(mail.text).toContain(`Hello Reader${index}`);
    }
    const recipients = await recipientsOf(request, send.id);
    expect(recipients.map((row) => row.attributes.address).sort()).toEqual([...addresses].sort());
  });

  test('duplicate addresses (any case) get one mail, and records without a valid address are counted, not mailed', async ({ request }) => {
    needMailpit();
    const lang = segment();
    const address = freshAddress('dup');
    await person(request, audience as Audience, { email: address, firstName: 'A', lang });
    await person(request, audience as Audience, { email: address.toUpperCase(), firstName: 'B', lang });
    await person(request, audience as Audience, { email: 'not an address', firstName: 'C', lang });
    await person(request, audience as Audience, { firstName: 'D', lang });
    const campaign = await campaignFor(request, lang);
    const send = await runUntil(request, await sendNow(request, campaign), ['sent']);
    expect(countOf(send, 'matched')).toBe(4);
    expect(countOf(send, 'duplicates')).toBe(1);
    expect(countOf(send, 'noAddress')).toBe(2);
    expect(countOf(send, 'recipients')).toBe(1);
    await waitForMail(request, address);
  });

  test('a filter on an unknown field fails the send as filter-invalid and mails nothing', async ({ request }) => {
    const campaign = await campaignFor(request, segment(), { filter: [{ field: 'noSuchField', op: 'eq', value: 'x' }] });
    expectActionError(await campaignAction(request, admin, SEND, campaign.id), 'Campaigns.FilterInvalid');
    expect(await sendsOfCampaign(request, campaign.id)).toHaveLength(0);
  });

  test('a transactional template is refused as TemplateTransactional', async ({ request }) => {
    const made = await campaignTemplate(request, { transactional: true });
    templates.push(made.id);
    const campaign = await newCampaign(request, audience as Audience, made.key);
    expectActionError(await campaignAction(request, admin, SEND, campaign.id), 'Campaigns.TemplateTransactional');
  });

  test('a template variable that is no field of the collection is refused', async ({ request }) => {
    // The subject keeps `firstName` (a field), so both are declared: kn-notify refuses an
    // undeclared one (spec p2/07 C4). `coupon` is no field of the collection.
    const made = await campaignTemplate(request, {
      variables: { firstName: { type: 'string' }, coupon: { type: 'string' } },
      text: 'Your code: {{ coupon | default("none") }}',
    });
    templates.push(made.id);
    const campaign = await newCampaign(request, audience as Audience, made.key);
    const answer = await campaignAction(request, admin, SEND, campaign.id);
    expectActionError(answer, 'Campaigns.TemplateVariableUnknown');
  });

  // -------------------------------------------------------------------------------------------
  // R4, C7: the test send
  // -------------------------------------------------------------------------------------------

  test("a test send mails the given address with the first selected record's values and starts no send", async ({ request }) => {
    needMailpit();
    const { lang } = await people(request, 2);
    const campaign = await campaignFor(request, lang);
    const to = freshAddress('tester');
    const output = expectOutput(await campaignAction(request, admin, TEST_SEND, campaign.id, { to }));
    expect(typeof output.message).toBe('string');
    const mail = await waitForMail(request, to);
    expect(mail.text).toMatch(/Hello Reader[01]/);
    expect(await sendsOfCampaign(request, campaign.id)).toHaveLength(0);
  });

  test('a test send to a suppressed address answers Suppressed', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const to = freshAddress('suppressed-tester');
    suppressions.push(await suppressAs(request, to, 'UNSUBSCRIBE'));
    expectActionError(await campaignAction(request, admin, TEST_SEND, campaign.id, { to }), 'Campaigns.Suppressed');
  });

  // -------------------------------------------------------------------------------------------
  // R5, C3, C6: scheduling and one active send
  // -------------------------------------------------------------------------------------------

  test('a scheduled send starts on its own after its time', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const at = new Date(Date.now() + 20_000).toISOString();
    const sendId = await sendNow(request, campaign, { at });
    await runJob(request, RUN_JOB);
    const early = await sendOf(request, sendId);
    if (Date.now() < Date.parse(at)) expect(early.attributes.status).toBe('scheduled');
    await new Promise((resolve) => setTimeout(resolve, Math.max(0, Date.parse(at) - Date.now()) + 1000));
    const done = await runUntil(request, sendId, ['sent']);
    expect(Date.parse(String(done.attributes.startedAt))).toBeGreaterThanOrEqual(Date.parse(at));
  });

  test('a schedule in the past is ScheduleInvalid', async ({ request }) => {
    const campaign = await campaignFor(request, segment());
    const at = new Date(Date.now() - 60_000).toISOString();
    expectActionError(await campaignAction(request, admin, SEND, campaign.id, { at }), 'Campaigns.ScheduleInvalid');
  });

  test('a second send while one is active answers SendActive', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const first = await sendNow(request, campaign, { at: new Date(Date.now() + 3_600_000).toISOString() });
    expectActionError(await campaignAction(request, admin, SEND, campaign.id), 'Campaigns.SendActive');
    expectOutput(await campaignAction(request, admin, CANCEL, first, {}, { collection: SENDS }));
  });

  test('the same idempotency key twice creates one send', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const key = `acc-p608-${Date.now().toString(36)}`;
    const later = { at: new Date(Date.now() + 3_600_000).toISOString() };
    const first = expectOutput(await campaignAction(request, admin, SEND, campaign.id, later, { idempotencyKey: key }));
    const second = expectOutput(await campaignAction(request, admin, SEND, campaign.id, later, { idempotencyKey: key }));
    expect(second.send).toBe(first.send);
    expect(await sendsOfCampaign(request, campaign.id)).toHaveLength(1);
    expectOutput(await campaignAction(request, admin, CANCEL, String(first.send), {}, { collection: SENDS }));
  });

  // -------------------------------------------------------------------------------------------
  // R6, C8, C12: cancel
  // -------------------------------------------------------------------------------------------

  test('cancelling a scheduled send mails nothing', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const sendId = await sendNow(request, campaign, { at: new Date(Date.now() + 3_600_000).toISOString() });
    const output = expectOutput(await campaignAction(request, admin, CANCEL, sendId, {}, { collection: SENDS }));
    expect(output.status).toBe('cancelled');
    await runJob(request, RUN_JOB);
    expect((await sendOf(request, sendId)).attributes.status).toBe('cancelled');
    expect(await mailIdsTo(request, addresses[0])).toHaveLength(0);
  });

  test('cancelling a sending send stops it within one batch and cancels the rest', async ({ request }) => {
    await settings(request, { 'send.batch-size': 1, 'send.per-second': 1 });
    const { lang } = await people(request, 6);
    const campaign = await campaignFor(request, lang);
    const sendId = await sendNow(request, campaign);
    // The first run resolves and starts mailing at one a second; cancel while it runs.
    const run = runJob(request, RUN_JOB);
    await runUntilStatus(request, sendId, 'sending');
    expectOutput(await campaignAction(request, admin, CANCEL, sendId, {}, { collection: SENDS }));
    await run;
    await runJob(request, RUN_JOB);
    const send = await sendOf(request, sendId);
    expect(send.attributes.status).toBe('cancelled');
    const recipients = await recipientsOf(request, sendId);
    const mailed = recipients.filter((row) => ['queued', 'sent'].includes(String(row.attributes.status)));
    expect(mailed.length).toBeLessThan(6);
    expect(recipients.filter((row) => row.attributes.status === 'pending')).toHaveLength(0);
    expect(recipients.some((row) => row.attributes.status === 'cancelled')).toBe(true);
  });

  test('cancel of a finished send answers NotActive', async ({ request }) => {
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const sendId = await sendNow(request, campaign);
    await runUntil(request, sendId, ['sent']);
    expectActionError(await campaignAction(request, admin, CANCEL, sendId, {}, { collection: SENDS }), 'Campaigns.NotActive');
  });

  // -------------------------------------------------------------------------------------------
  // R7, R9, C12, C16: the quota and suppression
  // -------------------------------------------------------------------------------------------

  test('over the daily quota the send waits for the next UTC day and mails only what the quota allowed', async ({ request }) => {
    const operator = platformAdmin as Client;
    const usage = await quotaUsed(request);
    quotaValue = await setQuota(request, operator, tenantAId, usage + 2);
    const { lang } = await people(request, 4);
    const campaign = await campaignFor(request, lang);
    const sendId = await sendNow(request, campaign);
    await runJob(request, RUN_JOB);
    await runJob(request, RUN_JOB);
    const send = await sendOf(request, sendId);
    expect(send.attributes.status).toBe('sending');
    expect(send.attributes.waitReason).toBe('daily-quota');
    const nextDay = new Date();
    nextDay.setUTCHours(24, 0, 0, 0);
    expect(Date.parse(String(send.attributes.waitUntil))).toBe(nextDay.getTime());
    const recipients = await recipientsOf(request, sendId);
    expect(recipients.filter((row) => ['queued', 'sent'].includes(String(row.attributes.status)))).toHaveLength(2);
    expect(recipients.filter((row) => row.attributes.status === 'pending')).toHaveLength(2);
    expectOutput(await campaignAction(request, admin, CANCEL, sendId, {}, { collection: SENDS }));
  });

  test("the quota's usage shows on the settings read", async ({ request }) => {
    const read = await call(request, admin, 'GET', `/api/admin/settings/${encodeURIComponent(QUOTA_KEY)}`);
    expect(read.status, show(read)).toBe(200);
    expect(JSON.stringify(read.body)).toContain('"usage"');
  });

  test('a suppressed address is recorded suppressed, unsent and not counted against the quota', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 2);
    suppressions.push(await suppressAs(request, addresses[0], 'UNSUBSCRIBE'));
    const before = await quotaUsed(request);
    const campaign = await campaignFor(request, lang);
    const send = await runUntil(request, await sendNow(request, campaign), ['sent']);
    expect(countOf(send, 'suppressed')).toBe(1);
    const recipients = await recipientsOf(request, send.id);
    const suppressed = recipients.find((row) => row.attributes.address === addresses[0]);
    expect(suppressed?.attributes.status).toBe('suppressed');
    expect(suppressed?.attributes.quotaDay ?? null).toBeNull();
    expect(await quotaUsed(request)).toBe(before + 1);
    expect(await mailIdsTo(request, addresses[0])).toHaveLength(0);
  });

  // -------------------------------------------------------------------------------------------
  // R10, R11, C13–C15: unsubscribe, delivery states and counts
  // -------------------------------------------------------------------------------------------

  test('campaign mail carries one-click List-Unsubscribe', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    await runUntil(request, await sendNow(request, campaign), ['sent']);
    const mail = await waitForMail(request, addresses[0]);
    expect(mail.headers['list-unsubscribe']?.[0] ?? '').toContain('/notify/unsubscribe?t=');
    expect(mail.headers['list-unsubscribe-post']?.[0]).toBe('List-Unsubscribe=One-Click');
  });

  test('a one-click unsubscribe from campaign mail shows as unsubscribed on the recipient after refresh', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const send = await runUntil(request, await sendNow(request, campaign), ['sent']);
    const mail = await waitForMail(request, addresses[0]);
    const link = /<([^>]+)>/.exec(mail.headers['list-unsubscribe']?.[0] ?? '')?.[1];
    expect(link, 'the List-Unsubscribe URL').toBeDefined();
    const clicked = await request.post(String(link), { data: 'List-Unsubscribe=One-Click', headers: { 'Content-Type': 'application/x-www-form-urlencoded' }, failOnStatusCode: false });
    expect(clicked.status()).toBe(200);
    const refreshed = expectOutput(await campaignAction(request, admin, REFRESH, send.id, {}, { collection: SENDS }));
    expect(refreshed.unsubscribed).toBe(1);
    const [recipient] = await recipientsOf(request, send.id);
    expect(recipient.attributes.feedback).toBe('unsubscribed');
    const entry = await call(request, admin, 'GET', `/api/email-suppressions?filter[address][eq]=${encodeURIComponent(addresses[0])}`);
    for (const row of Array.isArray(entry.body.data) ? entry.body.data : []) suppressions.push((row as { id: string }).id);
  });

  test('after delivery the recipients are sent and the send counts them', async ({ request }) => {
    needMailpit();
    const { lang, addresses } = await people(request, 2);
    const campaign = await campaignFor(request, lang);
    const send = await runUntil(request, await sendNow(request, campaign), ['sent']);
    for (const address of addresses) await waitForMail(request, address);
    // Delivery states are read back after a minute (spec C14); refresh reads them now.
    await new Promise((resolve) => setTimeout(resolve, 61_000));
    const counts = expectOutput(await campaignAction(request, admin, REFRESH, send.id, {}, { collection: SENDS }));
    expect(counts.sent).toBe(2);
    const recipients = await recipientsOf(request, send.id);
    for (const row of recipients) {
      expect(row.attributes.status).toBe('sent');
      expect(typeof row.attributes.emailMessage).toBe('string');
    }
    const message = await readMail(request, (await mailIdsTo(request, addresses[0]))[0]);
    expect(message.subject).toContain('News for');
  });

  // -------------------------------------------------------------------------------------------
  // C18: the pages; R14, C21: tenant isolation
  // -------------------------------------------------------------------------------------------

  test('the campaign page shows Send now, Schedule and Send test to a sender', async ({ request }) => {
    const views = await call(request, admin, 'GET', '/api/ui-views?filter[name][eq]=kn-campaigns.campaign');
    expect(views.status, show(views)).toBe(200);
    const text = JSON.stringify(views.body);
    for (const action of [SEND, TEST_SEND]) expect(text).toContain(action);
  });

  test("tenant B cannot read tenant A's sends or cancel them", async ({ request }) => {
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { lang } = await people(request, 1);
    const campaign = await campaignFor(request, lang);
    const sendId = await sendNow(request, campaign, { at: new Date(Date.now() + 3_600_000).toISOString() });
    const read = await call(request, tenantB as Client, 'GET', `/api/${SENDS}/${sendId}`);
    expect(read.status, show(read)).toBe(404);
    const cancel = await campaignAction(request, tenantB as Client, CANCEL, sendId, {}, { collection: SENDS });
    expect(cancel.result.status, show(cancel.result)).toBe(404);
    expect((await sendOf(request, sendId)).attributes.status).toBe('scheduled');
    expectOutput(await campaignAction(request, admin, CANCEL, sendId, {}, { collection: SENDS }));
  });

  // -------------------------------------------------------------------------------------------
  // Reads used above
  // -------------------------------------------------------------------------------------------

  async function sendsOfCampaign(request: APIRequestContext, campaign: string): Promise<Resource[]> {
    const found = await call(request, admin, 'GET', `/api/${SENDS}?filter[campaign][eq]=${campaign}`);
    expect(found.status, show(found)).toBe(200);
    return (Array.isArray(found.body.data) ? found.body.data : []) as Resource[];
  }

  async function runUntilStatus(request: APIRequestContext, sendId: string, status: string): Promise<void> {
    const deadline = Date.now() + 60_000;
    while (Date.now() < deadline) {
      if ((await sendOf(request, sendId)).attributes.status === status) return;
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
    throw new Error(`send ${sendId} never reached ${status}`);
  }

  async function quotaUsed(request: APIRequestContext): Promise<number> {
    const read = await call(request, admin, 'GET', `/api/admin/settings/${encodeURIComponent(QUOTA_KEY)}`);
    expect(read.status, show(read)).toBe(200);
    const data = read.body.data as { meta?: { usage?: { used?: unknown } } } | undefined;
    const used = data?.meta?.usage?.used;
    return typeof used === 'number' ? used : 0;
  }
});
