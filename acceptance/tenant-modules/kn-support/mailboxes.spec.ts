/**
 * kn-support, the mailboxes (kn-dev specs/p6/05-support-inbound.md §6, the M cases).
 *
 * The platform admin registers kn-support through the module fixture's proxy; tenant A's admin
 * installs it in `beforeAll` (and tenant B's, when it is configured) and creates its
 * `inbound-hmac` credential; `afterAll` deletes the credentials and uninstalls with `removeData`.
 * The cases skip without `KN_SUPPORT_URL` and `PLATFORM_*`, and until slice p6/05 is built. They
 * run in order on one worker and share the installs.
 *
 * Callers: tenant A's admin (System Administrator, which holds `MODIFY_ALL_DATA`), an agent
 * (`INTERNAL`, spec C21's agent grants) and a user on a profile without the mailbox grants, each
 * with an admin-minted PAT.
 */
import type { APIRequestContext } from '@playwright/test';

import { admitted, deactivate, profileWith, userOn, type Caller } from '../support/alerting';
import { admin, call, errorsOf, expectError, need, platformAdmin, resourcesOf, show, tenantB, until, type Client } from '../support/api';
import { browserConfigured, signIn, test, uiPath } from '../support/browser';
import { forSlice } from '../support/slices';
import {
  AGENT_GRANTS,
  ATTACHMENTS,
  EVENTS,
  INBOUND_HMAC,
  MAILBOXES,
  MESSAGES,
  READ,
  REPLY_TOKEN,
  SES_S3,
  THREADS,
  attachmentsOf,
  createSigningKey,
  eventsOf,
  freshAddress,
  freshMessageId,
  hmacMail,
  installSupport,
  mail,
  mailboxKey,
  newMailbox,
  postMailbox,
  registerSupport,
  relatedId,
  removeSupport,
  signingKey,
  supportUnavailable,
  threadsOf,
  type TenantInstall,
} from '../support/support';
import { freshTopicArn } from '../support/sns-fixture';
import { expect } from '../support/test';

test.describe('kn-support: mailboxes (spec p6/05)', forSlice('p6/05'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let tenantA: TenantInstall | null = null;
  let tenantBInstall: TenantInstall | null = null;
  let consent: Record<string, unknown> = {};
  let hmacSecret = '';
  let agent: Caller;
  let outsider: Caller;
  const users: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = supportUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(300_000);
    context = await playwright.request.newContext();
    versionId = await registerSupport(context, platformAdmin as Client, moduleFixture);
    const installed = await installSupport(context, admin, versionId);
    consent = installed.plan;
    tenantA = { client: admin, installId: installed.installId, credentials: new Map() };
    hmacSecret = signingKey();
    tenantA.credentials.set(INBOUND_HMAC, await createSigningKey(context, admin, INBOUND_HMAC, hmacSecret));
    if (tenantB !== null) {
      const other = await installSupport(context, tenantB, versionId);
      tenantBInstall = { client: tenantB, installId: other.installId, credentials: new Map() };
    }
    const agentProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE']);
    agent = await userOn(context, agentProfile, 'INTERNAL', 'agent');
    const plainProfile = await profileWith(context, { [MAILBOXES]: READ });
    outsider = await userOn(context, plainProfile, 'INTERNAL', 'user without the mailbox grants');
    users.push(agent.userId, outsider.userId);
    for (const caller of [agent, outsider]) await admitted(context, caller.client, `/api/${MAILBOXES}?page[size]=1`);
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const user of users) await deactivate(context, user);
    await removeSupport(context, tenantBInstall);
    await removeSupport(context, tenantA);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });

  // -------------------------------------------------------------------------------------------
  // C1: the install
  // -------------------------------------------------------------------------------------------

  test("the install's consent lists the inbound route, the redrive job, the kn-files port and the three credentials", async () => {
    const text = JSON.stringify(consent.consent ?? consent);
    for (const needle of ['inbound', 'redrive', 'kn-files.attachments', INBOUND_HMAC, REPLY_TOKEN, SES_S3]) {
      expect(text, `the consent names ${needle}: ${text}`).toContain(needle);
    }
    const packaged = JSON.stringify(consent.package ?? {});
    for (const name of [MAILBOXES, EVENTS, THREADS, MESSAGES]) expect(packaged, `the plan creates ${name}`).toContain(name);
  });

  // -------------------------------------------------------------------------------------------
  // R1, C2: the mailbox record
  // -------------------------------------------------------------------------------------------

  test('an admin creates a mailbox; a duplicate address or key is refused', async ({ request }) => {
    const first = await newMailbox(request, admin, { provider: 'hmac' });
    expect(first.attributes.active, JSON.stringify(first.attributes)).toBe(true);
    expect(first.attributes.maxMessageBytes).toBe(26_214_400);
    expect(first.attributes.maxAttachments).toBe(20);
    expect(first.attributes.subjectThreadingDays).toBe(7);
    const sameAddress = await postMailbox(request, admin, {
      name: 'Same address',
      key: mailboxKey(),
      address: first.attributes.address,
      provider: 'hmac',
    });
    expectError(sameAddress, 400, 'unique', '/data/attributes/address');
    const sameKey = await postMailbox(request, admin, { name: 'Same key', key: first.attributes.key, address: freshAddress(), provider: 'hmac' });
    expectError(sameKey, 400, 'unique', '/data/attributes/key');
    const upper = await postMailbox(request, admin, { name: 'Upper', key: mailboxKey(), address: 'Support-Upper@example.com', provider: 'hmac' });
    expect(upper.status, `an upper-case address is refused: ${show(upper)}`).toBe(400);
    const badKey = await postMailbox(request, admin, { name: 'Bad key', key: 'Not_A_Key', address: freshAddress(), provider: 'hmac' });
    expect(badKey.status, `a key outside the pattern is refused: ${show(badKey)}`).toBe(400);
  });

  test('an ses mailbox needs a topic and a bucket; an hmac mailbox takes neither', async ({ request }) => {
    const base = () => ({ name: 'Rules', key: mailboxKey(), address: freshAddress() });
    expectError(await postMailbox(request, admin, { ...base(), provider: 'ses', sesBucket: 'ses-inbound' }), 422, 'VALIDATION_RULE_FAILED', '/data/attributes/sesTopicArn');
    expectError(await postMailbox(request, admin, { ...base(), provider: 'ses', sesTopicArn: freshTopicArn() }), 422, 'VALIDATION_RULE_FAILED', '/data/attributes/sesBucket');
    expectError(await postMailbox(request, admin, { ...base(), provider: 'hmac', sesTopicArn: freshTopicArn() }), 422, 'VALIDATION_RULE_FAILED', '/data/attributes/provider');
    expectError(await postMailbox(request, admin, { ...base(), provider: 'hmac', sesBucket: 'ses-inbound' }), 422, 'VALIDATION_RULE_FAILED', '/data/attributes/provider');
    const badTopic = await postMailbox(request, admin, { ...base(), provider: 'ses', sesTopicArn: 'arn:aws:sqs:eu-west-1:000000000000:q', sesBucket: 'ses-inbound' });
    expect(badTopic.status, `a topic outside the ARN grammar: ${show(badTopic)}`).toBe(400);
    const ses = await postMailbox(request, admin, { ...base(), provider: 'ses', sesTopicArn: freshTopicArn(), sesBucket: 'ses-inbound' });
    expect(ses.status, show(ses)).toBe(201);
    const hmac = await postMailbox(request, admin, { ...base(), provider: 'hmac' });
    expect(hmac.status, show(hmac)).toBe(201);
  });

  test('a mailbox key cannot be changed', async ({ request }) => {
    const mailbox = await newMailbox(request, admin, { provider: 'hmac' });
    const changed = await call(request, admin, 'PATCH', `/api/${MAILBOXES}/${mailbox.id}`, {
      data: { type: MAILBOXES, id: mailbox.id, attributes: { key: mailboxKey() } },
    });
    expect(changed.status, show(changed)).toBe(400);
    expect(errorsOf(changed)[0]?.source?.pointer, show(changed)).toBe('/data/attributes/key');
    const renamed = await call(request, admin, 'PATCH', `/api/${MAILBOXES}/${mailbox.id}`, {
      data: { type: MAILBOXES, id: mailbox.id, attributes: { name: 'Renamed' } },
    });
    expect(renamed.status, `other fields still change: ${show(renamed)}`).toBe(200);
  });

  test('without the mailbox grants an internal user cannot create or edit a mailbox', async ({ request }) => {
    const mailbox = await newMailbox(request, admin, { provider: 'hmac' });
    for (const caller of [outsider, agent]) {
      const read = await call(request, caller.client, 'GET', `/api/${MAILBOXES}/${mailbox.id}`);
      expect(read.status, `${caller.client.label} reads the mailbox: ${show(read)}`).toBe(200);
      expectError(await postMailbox(request, caller.client, { name: 'x', key: mailboxKey(), address: freshAddress(), provider: 'hmac' }), 403, 'FORBIDDEN');
      expectError(
        await call(request, caller.client, 'PATCH', `/api/${MAILBOXES}/${mailbox.id}`, { data: { type: MAILBOXES, id: mailbox.id, attributes: { name: 'x' } } }),
        403,
        'FORBIDDEN',
      );
      expectError(await call(request, caller.client, 'DELETE', `/api/${MAILBOXES}/${mailbox.id}`), 403, 'FORBIDDEN');
    }
  });

  // -------------------------------------------------------------------------------------------
  // C3–C5: what only the module writes
  // -------------------------------------------------------------------------------------------

  test('no caller but the module writes events, threads or messages, MODIFY_ALL_DATA included', async ({ request }) => {
    const mailbox = await newMailbox(request, admin, { provider: 'hmac' });
    const { event, message, thread } = await hmacMail(request, admin, mailbox, mail('plain.eml'), hmacSecret);
    const toMailbox = { mailbox: { data: { type: MAILBOXES, id: mailbox.id } } };
    const attempts: [string, Record<string, unknown>, Record<string, unknown>][] = [
      [EVENTS, { provider: 'hmac', providerEventId: `sha256:${'0'.repeat(64)}`, status: 'routed' }, toMailbox],
      [THREADS, { requesterEmail: 'x@example.com', status: 'open', subject: 'forged' }, toMailbox],
      [MESSAGES, { direction: 'inbound', kind: 'email', dedupeKey: 'forged' }, { thread: { data: { type: THREADS, id: thread.id } } }],
    ];
    for (const caller of [admin, agent.client]) {
      for (const [collection, attributes, relationships] of attempts) {
        const tried = await call(request, caller, 'POST', `/api/${collection}`, { data: { type: collection, attributes, relationships } });
        expect(tried.status, `${caller.label} creates on ${collection}: ${show(tried)}`).toBe(403);
      }
      for (const [collection, id, attributes] of [
        [EVENTS, event.id, { status: 'failed' }],
        [THREADS, thread.id, { status: 'resolved' }],
        [MESSAGES, message.id, { bodyText: 'forged' }],
      ] as const) {
        const patched = await call(request, caller, 'PATCH', `/api/${collection}/${id}`, { data: { type: collection, id, attributes } });
        expect(patched.status, `${caller.label} edits ${collection}: ${show(patched)}`).toBe(403);
        const deleted = await call(request, caller, 'DELETE', `/api/${collection}/${id}`);
        expect(deleted.status, `${caller.label} deletes from ${collection}: ${show(deleted)}`).toBe(403);
      }
    }
  });

  // kn-core bug: DELETE of a master record with module-written children answers 503 DATABASE_BUSY after 'authorization snapshot unavailable'.
  test.fixme('deleting a mailbox deletes its threads, messages and their attachments', async ({ request }) => {
    const mailbox = await newMailbox(request, admin, { provider: 'hmac' });
    const { event, message, thread } = await hmacMail(request, admin, mailbox, mail('with-attachment.eml'), hmacSecret);
    const parts = await attachmentsOf(request, MESSAGES, message.id);
    expect(parts.length, JSON.stringify(parts)).toBe(1);
    const deleted = await call(request, admin, 'DELETE', `/api/${MAILBOXES}/${mailbox.id}`);
    expect(deleted.status, show(deleted)).toBe(204);
    for (const [collection, id] of [
      [THREADS, thread.id],
      [MESSAGES, message.id],
      [EVENTS, event.id],
    ] as const) {
      expectError(await call(request, admin, 'GET', `/api/${collection}/${id}`), 404, 'NOT_FOUND');
    }
    // kn-files removes a deleted record's attachments (spec p6/04): the part stops answering.
    const gone = await until(
      () => call(request, admin, 'GET', `${ATTACHMENTS}/${parts[0].id}`),
      (read) => read.status === 404,
      120_000,
    );
    expect(gone.status, show(gone)).toBe(404);
  });

  // -------------------------------------------------------------------------------------------
  // C21: the setup page
  // -------------------------------------------------------------------------------------------

  test('(browser) the setup page lists mailboxes and deliveries and shows the inbound URL', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const mailbox = await newMailbox(request, admin, { provider: 'hmac', extra: { name: `Setup ${Date.now().toString(36)}` } });
    await hmacMail(request, admin, mailbox, mail('plain.eml'), hmacSecret);
    const key = String(mailbox.attributes.key);
    await signIn(page);
    await page.goto(uiPath('/m/kn-support/setup'));
    await expect(page.getByText(String(mailbox.attributes.name)).first()).toBeVisible();
    await page.goto(uiPath(`/m/kn-support/setup/mailboxes/${mailbox.id}`));
    await expect(page.getByText(`/modules/kn-support/inbound/${key}`).first()).toBeVisible();
    await page.goto(uiPath('/m/kn-support/setup'));
    await page.getByRole('tab', { name: /deliveries/i }).click();
    await expect(page.getByRole('tabpanel')).toBeVisible();
    const deliveries = page.getByRole('table', { name: /inbound deliveries/i });
    await expect(deliveries.getByRole('cell', { name: /^routed$/i }).first()).toBeVisible();
  });

  // -------------------------------------------------------------------------------------------
  // R25: tenant isolation
  // -------------------------------------------------------------------------------------------

  test("tenant B reads none of tenant A's mailboxes, threads or events", async ({ request }) => {
    const client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    expect(tenantBInstall, 'tenant B has kn-support installed').not.toBeNull();
    const mailbox = await newMailbox(request, admin, { provider: 'hmac' });
    const { event, thread, message } = await hmacMail(request, admin, mailbox, mail('plain.eml', { messageId: freshMessageId() }), hmacSecret);
    for (const [collection, id] of [
      [MAILBOXES, mailbox.id],
      [THREADS, thread.id],
      [EVENTS, event.id],
      [MESSAGES, message.id],
    ] as const) {
      expectError(await call(request, client, 'GET', `/api/${collection}/${id}`), 404, 'NOT_FOUND');
      const list = await call(request, client, 'GET', `/api/${collection}?page[size]=200`);
      expect(list.status, show(list)).toBe(200);
      expect(resourcesOf(list).map((row) => row.id)).not.toContain(id);
    }
    expect((await threadsOf(request, mailbox.id, client)).length).toBe(0);
    expect((await eventsOf(request, mailbox.id, client)).length).toBe(0);
    expect(relatedId(thread, 'mailbox')).toBe(mailbox.id);
  });
});
