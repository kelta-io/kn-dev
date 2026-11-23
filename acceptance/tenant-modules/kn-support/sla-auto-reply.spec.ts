/**
 * kn-support, SLAs, escalation and auto-reply (kn-dev specs/p6/07-support-sla-auto-reply.md §6).
 *
 * The platform admin registers kn-support through the module fixture's proxy; tenant A's admin
 * installs it in `beforeAll`, creates `inbound-hmac` and `reply-token`, and pauses the packaged
 * schedules `kn-support-sla` and `kn-support-auto-reply` so each case runs a job when it means to
 * (a paused schedule still runs on `POST /api/job-runs`, spec p3/01 C8); `afterAll` resumes them,
 * deletes the credentials and uninstalls with `removeData`.
 *
 * SLA mailboxes promise a first response in 1 minute and a resolution in 2, with the install's
 * warn offset 1 (so `warn` is due at once), breach-2 offset 1 and breach-3 offset 2. A case that
 * needs a due time passed waits for it. The auto-reply cases post SES mail signed by the SNS
 * fixture with every verdict `PASS`; HMAC mail has no verdicts.
 *
 * The cases skip without `KN_SUPPORT_URL` and `PLATFORM_*`, and until slice p6/07 is built; the
 * mail cases also skip without `MAILPIT_URL`. They run in order on one worker and share the
 * install. A case that changes an install setting restores the suite's settings in `afterEach`.
 */
import { randomBytes } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import {
  MAILPIT_URL_SET,
  TEMPLATES,
  admitted,
  deactivate,
  mailIdsTo,
  profileWith,
  readMail,
  userOn,
  waitForMail,
  type Caller,
} from '../support/alerting';
import { admin, call, create, platformAdmin, resourceOf, resourcesOf, show, sleep, until, type Client, type Resource } from '../support/api';
import { forSlice } from '../support/slices';
import { freshTopicArn, snsMessage, startSnsFixture, type SnsFixture } from '../support/sns-fixture';
import {
  AGENT_GRANTS,
  AGENT_PERMISSION,
  ALL_PASS,
  AUTO_REPLY_DECISIONS,
  AUTO_REPLY_JOB,
  ESCALATION_CONTACTS,
  ESCALATION_DELIVERIES,
  ESCALATIONS,
  INBOUND_HMAC,
  MANAGER_PERMISSION,
  REPLY,
  REPLY_TEMPLATES,
  REPLY_TOKEN,
  SET_STATUS,
  SLA_JOB,
  THREADS,
  actionCall,
  createSigningKey,
  expectOutput,
  finalEvent,
  freshAddress,
  hmacMail,
  installSupport,
  listedRows,
  mail,
  mailWithAttachments,
  newMailbox,
  outboundOf,
  patchMailbox,
  postSns,
  record,
  registerSupport,
  relatedId,
  removeSupport,
  routedMessage,
  runJob,
  sesReceived,
  setScheduleActive,
  setSettings,
  signingKey,
  supportUnavailable,
  threadOf,
  type TenantInstall,
  type Verdicts,
} from '../support/support';
import { expect, test } from '../support/test';

/** The install settings every case starts from (spec C11, C12). */
const SUITE_SETTINGS = {
  'sla-warn-offset-minutes': 1,
  'sla-breach-2-offset-minutes': 1,
  'sla-breach-3-offset-minutes': 2,
};

test.describe('kn-support: SLAs, escalation and auto-reply (spec p6/07)', forSlice('p6/07'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let fixture: SnsFixture | null = null;
  let versionId: string | null = null;
  let tenantA: TenantInstall | null = null;
  let hmacSecret = '';
  /** An HMAC mailbox with a 1-minute first response and a 2-minute resolution. */
  let slaBox: Resource;
  /** An SES mailbox with auto-reply on, and its topic. */
  let replyBox: Resource;
  let topic = '';
  let agent: Caller;
  let manager: Caller;
  /** A thread made in `beforeAll` in its own mailbox, so it is past every level when its case runs. */
  let lateThread = '';
  /** That mailbox's one contact, for breach-3. */
  let lateContact: Caller;
  const users: string[] = [];
  const templates: string[] = [];
  let settingsChanged = false;

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = supportUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(300_000);
    context = await playwright.request.newContext();
    fixture = await startSnsFixture();
    versionId = await registerSupport(context, platformAdmin as Client, moduleFixture);
    const installed = await installSupport(context, admin, versionId);
    tenantA = { client: admin, installId: installed.installId, credentials: new Map() };
    hmacSecret = signingKey();
    tenantA.credentials.set(INBOUND_HMAC, await createSigningKey(context, admin, INBOUND_HMAC, hmacSecret));
    tenantA.credentials.set(REPLY_TOKEN, await createSigningKey(context, admin, REPLY_TOKEN, signingKey()));
    await setSettings(context, admin, tenantA.installId, SUITE_SETTINGS);
    for (const job of [SLA_JOB, AUTO_REPLY_JOB]) await setScheduleActive(context, job, false);
    slaBox = await newMailbox(context, admin, { provider: 'hmac', extra: { slaFirstResponseMinutes: 1, slaResolutionMinutes: 2 } });
    topic = freshTopicArn();
    replyBox = await newMailbox(context, admin, { provider: 'ses', sesTopicArn: topic, extra: { autoReplyEnabled: true } });
    const agentProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE', AGENT_PERMISSION]);
    agent = await userOn(context, agentProfile, 'INTERNAL', 'agent');
    const managerProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE', AGENT_PERMISSION, MANAGER_PERMISSION]);
    manager = await userOn(context, managerProfile, 'INTERNAL', 'manager');
    users.push(agent.userId, manager.userId);
    const late = await escalationBox(context, ['breach-3']);
    lateContact = late.contacts['breach-3'];
    lateThread = (await customerMail(context, late.box)).thread.id;
    for (const caller of [agent, manager]) await admitted(context, caller.client, `/api/${THREADS}?page[size]=1`);
  });

  test.afterEach(async ({ request }) => {
    if (!settingsChanged || tenantA === null) return;
    await setSettings(request, admin, tenantA.installId, SUITE_SETTINGS);
    settingsChanged = false;
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const job of [SLA_JOB, AUTO_REPLY_JOB]) await setScheduleActive(context, job, true).catch(() => undefined);
    for (const id of templates) await call(context, admin, 'DELETE', `${TEMPLATES}/${id}`);
    for (const user of users) await deactivate(context, user);
    await removeSupport(context, tenantA);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    if (fixture !== null) await fixture.close();
    await context.dispose();
  });

  // -------------------------------------------------------------------------------------------
  // Helpers of this file
  // -------------------------------------------------------------------------------------------

  function needMailpit(): void {
    test.skip(!MAILPIT_URL_SET, 'needs MAILPIT_URL');
  }

  async function addContact(request: APIRequestContext, box: Resource, level: string, user: string): Promise<Resource> {
    const created = await create(request, admin, `/api/${ESCALATION_CONTACTS}`, ESCALATION_CONTACTS, { level }, {
      mailbox: { data: { type: 'kn_support_mailboxes', id: box.id } },
      user: { data: { type: 'users', id: user } },
    });
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created);
  }

  /**
   * A fresh HMAC mailbox with the suite's SLA and one fresh contact per level in `levels`, so its
   * contacts receive only its escalations.
   */
  async function escalationBox(
    request: APIRequestContext,
    levels: readonly string[],
    minutes: { first?: number; resolution?: number } = {},
  ): Promise<{ box: Resource; contacts: Record<string, Caller> }> {
    const box = await newMailbox(request, admin, {
      provider: 'hmac',
      extra: { slaFirstResponseMinutes: minutes.first ?? 1, slaResolutionMinutes: minutes.resolution ?? 2 },
    });
    const profile = await profileWith(request, AGENT_GRANTS);
    const contacts: Record<string, Caller> = {};
    for (const level of levels) {
      contacts[level] = await userOn(request, profile, 'INTERNAL', `${level} contact`);
      users.push(contacts[level].userId);
      await addContact(request, box, level, contacts[level].userId);
    }
    return { box, contacts };
  }

  /** An HMAC customer mail to `box`. */
  async function customerMail(
    request: APIRequestContext,
    box: Resource = slaBox,
    input: { headers?: string; subject?: string } = {},
  ): Promise<{ message: Resource; thread: Resource; requester: string }> {
    const requester = freshAddress('customer');
    const { message, thread } = await hmacMail(request, admin, box, mail('plain.eml', { from: requester, ...input }), hmacSecret);
    return { message, thread, requester };
  }

  /** An SES customer mail to the auto-reply mailbox, every verdict `PASS` unless given. */
  async function sesCustomerMail(
    request: APIRequestContext,
    input: { subject?: string; body?: string; headers?: string; raw?: Buffer; verdicts?: Verdicts; from?: string } = {},
  ): Promise<{ message: Resource; thread: Resource; requester: string }> {
    const requester = input.from ?? freshAddress('customer');
    const raw = input.raw ?? mail('plain.eml', { from: requester, subject: input.subject, body: input.body, headers: input.headers });
    const envelope = snsMessage({ type: 'Notification', topicArn: topic, message: sesReceived({ content: raw, verdicts: input.verdicts ?? ALL_PASS }) });
    const answer = await postSns(request, admin, String(replyBox.attributes.key), envelope);
    expect(answer.status, answer.text).toBe(200);
    const message = await routedMessage(request, await finalEvent(request, replyBox.id, envelope.MessageId));
    return { message, thread: await threadOf(request, message), requester };
  }

  function thread(request: APIRequestContext, id: string): Promise<Resource> {
    return record(request, THREADS, id);
  }

  function escalationsOf(request: APIRequestContext, threadId: string): Promise<Resource[]> {
    return listedRows(request, ESCALATIONS, `filter[thread][eq]=${threadId}`);
  }

  async function deliveriesOf(request: APIRequestContext, threadId: string): Promise<Resource[]> {
    const rows: Resource[] = [];
    for (const escalation of await escalationsOf(request, threadId)) {
      rows.push(...(await listedRows(request, ESCALATION_DELIVERIES, `filter[escalation][eq]=${escalation.id}`)));
    }
    return rows;
  }

  /** The escalation mails to `to` (subject `[<level>] …`): a contact also gets kn-identity's invitation when it is created. */
  async function escalationMailsTo(request: APIRequestContext, to: string): Promise<string[]> {
    const ids: string[] = [];
    for (const id of await mailIdsTo(request, to)) if ((await readMail(request, id)).subject.startsWith('[')) ids.push(id);
    return ids;
  }

  /** Waits until `at` (an ISO time) plus `extraMs` has passed. */
  async function waitPast(at: unknown, extraMs = 2_000): Promise<void> {
    const wait = Date.parse(String(at)) + extraMs - Date.now();
    if (wait > 0) await sleep(wait);
  }

  async function settings(request: APIRequestContext, values: Record<string, unknown>): Promise<void> {
    settingsChanged = true;
    await setSettings(request, admin, (tenantA as TenantInstall).installId, { ...SUITE_SETTINGS, ...values });
  }

  /** A tenant message template for auto-replies, with the three variables C12 sends; returns its key. */
  async function replyMessageTemplate(request: APIRequestContext, text: string): Promise<string> {
    const key = `acc.p607_${randomBytes(4).toString('hex')}`;
    const created = await create(request, admin, TEMPLATES, 'message-templates', {
      key,
      locale: 'en',
      name: `Acceptance ${key}`,
      // The subject variable is already the reply subject (`Re: …`, spec §3 As built, C12).
      subject: '{{ subject }}',
      text,
      html: `<p>${text}</p>`,
      variables: {
        type: 'object',
        properties: { subject: { type: 'string' }, requesterName: { type: 'string' }, mailboxName: { type: 'string' } },
      },
    });
    expect(created.status, show(created)).toBe(201);
    templates.push(resourceOf(created).id);
    return key;
  }

  /** A reply template of the auto-reply mailbox. */
  async function replyTemplate(request: APIRequestContext, attributes: Record<string, unknown>): Promise<Resource> {
    const created = await create(
      request,
      admin,
      `/api/${REPLY_TEMPLATES}`,
      REPLY_TEMPLATES,
      { category: `cat-${randomBytes(3).toString('hex')}`, autoSend: true, minConfidence: 0.5, ...attributes },
      { mailbox: { data: { type: 'kn_support_mailboxes', id: replyBox.id } } },
    );
    expect(created.status, show(created)).toBe(201);
    return resourceOf(created);
  }

  /** Runs the auto-reply job, then reads the message's decision; asserts there is one. */
  async function decisionOf(request: APIRequestContext, messageId: string): Promise<Resource> {
    await runJob(request, AUTO_REPLY_JOB);
    const [decision, ...more] = await listedRows(request, AUTO_REPLY_DECISIONS, `filter[message][eq]=${messageId}`);
    expect(more).toEqual([]);
    expect(decision, `a decision for message ${messageId}`).toBeDefined();
    return decision;
  }

  /** A unique keyword pair the cases match on. */
  function keywords(): [string, string] {
    const tag = randomBytes(3).toString('hex');
    return [`parcel${tag}`, `tracking${tag}`];
  }

  // -------------------------------------------------------------------------------------------
  // R1, R2, C1, C8: due times
  // -------------------------------------------------------------------------------------------

  test('a new thread gets its due times from the mailbox, pending; a thread that needs no reply or is spam gets none', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    // Due times count from the instant kn-support opens the thread, its `lastMessageAt`; the
    // record's `createdAt` is stamped by the platform a few milliseconds later (spec §3 As built).
    const created = Date.parse(String(opened.attributes.lastMessageAt));
    expect(Date.parse(String(opened.attributes.slaFirstResponseDueAt)) - created).toBe(60_000);
    expect(Date.parse(String(opened.attributes.slaResolutionDueAt)) - created).toBe(120_000);
    expect(opened.attributes.slaFirstResponseState).toBe('pending');
    expect(opened.attributes.slaResolutionState).toBe('pending');
    const { thread: bulk } = await customerMail(request, slaBox, { headers: 'Precedence: bulk\n' });
    expect(bulk.attributes.needsReply).toBe(false);
    expect(bulk.attributes.slaFirstResponseDueAt ?? null).toBeNull();
    expect(bulk.attributes.slaFirstResponseState).toBe('none');
    const spamBox = await newMailbox(request, admin, { provider: 'ses', sesTopicArn: freshTopicArn(), extra: { slaFirstResponseMinutes: 1 } });
    const spamTopic = String(spamBox.attributes.sesTopicArn);
    const envelope = snsMessage({ type: 'Notification', topicArn: spamTopic, message: sesReceived({ content: mail('plain.eml'), verdicts: { ...ALL_PASS, spam: 'FAIL' } }) });
    expect((await postSns(request, admin, String(spamBox.attributes.key), envelope)).status).toBe(200);
    const spam = await threadOf(request, await routedMessage(request, await finalEvent(request, spamBox.id, envelope.MessageId)));
    expect(spam.attributes.status).toBe('spam');
    expect(spam.attributes.slaFirstResponseState).toBe('none');
    const { thread: none } = await customerMail(request, await newMailbox(request, admin, { provider: 'hmac' }));
    expect(none.attributes.slaFirstResponseState, 'a mailbox without an SLA sets none').toBe('none');
  });

  test("a message joining a thread keeps its due times; changing the mailbox's minutes changes no thread", async ({ request }) => {
    const box = await newMailbox(request, admin, { provider: 'hmac', extra: { slaFirstResponseMinutes: 30 } });
    const first = await customerMail(request, box, { subject: 'Joined thread' });
    const due = first.thread.attributes.slaFirstResponseDueAt;
    const joined = await hmacMail(
      request,
      admin,
      box,
      mail('plain.eml', { from: first.requester, subject: 'Re: Joined thread', headers: `In-Reply-To: <${String(first.message.attributes.messageId)}>\n` }),
      hmacSecret,
    );
    expect(joined.thread.id).toBe(first.thread.id);
    expect(joined.thread.attributes.slaFirstResponseDueAt).toBe(due);
    await patchMailbox(request, admin, box.id, { slaFirstResponseMinutes: 90 });
    expect((await thread(request, first.thread.id)).attributes.slaFirstResponseDueAt).toBe(due);
    const later = await customerMail(request, box);
    const created = Date.parse(String(later.thread.attributes.lastMessageAt));
    expect(Date.parse(String(later.thread.attributes.slaFirstResponseDueAt)) - created).toBe(90 * 60_000);
  });

  // -------------------------------------------------------------------------------------------
  // R5–R7, C9, C11, C16: the SLA job. The late case runs first: no case before it runs a job.
  // -------------------------------------------------------------------------------------------

  test('a late sweep fires only the highest passed level and records the lower ones superseded', async ({ request }) => {
    test.setTimeout(360_000);
    const late = await thread(request, lateThread);
    // breach-3 of the first response: due + 2 minutes; of the resolution: due + 2 minutes.
    await waitPast(late.attributes.slaResolutionDueAt, 120_000);
    await runJob(request, SLA_JOB);
    const rows = await escalationsOf(request, lateThread);
    for (const clock of ['first-response', 'resolution']) {
      const ofClock = rows.filter((row) => row.attributes.clock === clock);
      expect(ofClock.filter((row) => row.attributes.status === 'fired').map((row) => row.attributes.level), clock).toEqual(['breach-3']);
      expect(ofClock.filter((row) => row.attributes.status === 'superseded').map((row) => String(row.attributes.level)).sort(), clock).toEqual(
        ['breach', 'breach-2', 'warn'],
      );
    }
    const deliveries = await deliveriesOf(request, lateThread);
    expect(deliveries.map((row) => relatedId(row, 'user'))).toEqual([lateContact.userId, lateContact.userId]);
    expect((await thread(request, lateThread)).attributes.slaFirstResponseState).toBe('breached');
  });

  test('warn sets at-risk and mails the warn contacts with the level, the subject and the thread link', async ({ request }) => {
    needMailpit();
    const subject = `Warn ${randomBytes(3).toString('hex')}`;
    // Both clocks' warn due at once: with the suite's warn offset 1, a 1-minute promise.
    const { box, contacts } = await escalationBox(request, ['warn'], { first: 1, resolution: 1 });
    const warnContact = contacts.warn;
    const { thread: opened } = await customerMail(request, box, { subject });
    await runJob(request, SLA_JOB);
    const after = await thread(request, opened.id);
    expect(after.attributes.slaFirstResponseState).toBe('at-risk');
    const fired = (await escalationsOf(request, opened.id)).filter((row) => row.attributes.status === 'fired');
    expect(fired.map((row) => [row.attributes.clock, row.attributes.level]).sort()).toEqual([
      ['first-response', 'warn'],
      ['resolution', 'warn'],
    ]);
    const sent = await until(() => escalationMailsTo(request, warnContact.email), (ids) => ids.length >= 2, 60_000);
    expect(sent.length, 'one mail per clock').toBe(2);
    const read = await readMail(request, sent[0]);
    expect(read.subject).toBe(`[warn] ${subject}`);
    expect(read.text).toContain(`/m/kn-support/threads/${opened.id}`);
    expect(read.text).toMatch(/^https?:\/\//m);
    const deliveries = await deliveriesOf(request, opened.id);
    expect(deliveries.every((row) => row.attributes.status === 'sent'), JSON.stringify(deliveries)).toBe(true);
    expect(deliveries.every((row) => relatedId(row, 'user') === warnContact.userId)).toBe(true);
  });

  test('breach sets breached and mails the breach contacts once, however many runs', async ({ request }) => {
    needMailpit();
    test.setTimeout(240_000);
    const { box, contacts } = await escalationBox(request, ['breach']);
    const breachContact = contacts.breach;
    const { thread: opened } = await customerMail(request, box);
    await waitPast(opened.attributes.slaFirstResponseDueAt);
    await runJob(request, SLA_JOB);
    await runJob(request, SLA_JOB);
    const after = await thread(request, opened.id);
    expect(after.attributes.slaFirstResponseState).toBe('breached');
    const breach = (await escalationsOf(request, opened.id)).filter((row) => row.attributes.level === 'breach' && row.attributes.clock === 'first-response');
    expect(breach).toHaveLength(1);
    const mailed = await until(
      async () => (await deliveriesOf(request, opened.id)).filter((row) => relatedId(row, 'user') === breachContact.userId),
      (rows) => rows.length > 0 && rows.every((row) => row.attributes.status === 'sent'),
      60_000,
    );
    expect(mailed).toHaveLength(1);
    const mailed2 = await until(() => escalationMailsTo(request, breachContact.email), (ids) => ids.length > 0, 60_000);
    expect(mailed2, 'one mail for the one breach').toHaveLength(1);
  });

  test('a level without contacts mails nobody; an inactive contact is skipped', async ({ request }) => {
    test.setTimeout(240_000);
    const box = await newMailbox(request, admin, { provider: 'hmac', extra: { slaFirstResponseMinutes: 1 } });
    const gone = await userOn(request, await profileWith(request, AGENT_GRANTS), 'INTERNAL', 'inactive contact');
    users.push(gone.userId);
    await addContact(request, box, 'breach', gone.userId);
    await deactivate(request, gone.userId);
    const { thread: opened } = await customerMail(request, box);
    await waitPast(opened.attributes.slaFirstResponseDueAt);
    await runJob(request, SLA_JOB);
    const rows = await escalationsOf(request, opened.id);
    expect(rows.find((row) => row.attributes.level === 'warn' || row.attributes.level === 'breach'), JSON.stringify(rows)).toBeDefined();
    const deliveries = await deliveriesOf(request, opened.id);
    expect(deliveries, 'warn has no contact: no row').toHaveLength(1);
    expect(deliveries[0].attributes.status).toBe('skipped');
    expect(deliveries[0].attributes.reason).toBe('user-inactive');
  });

  test('a waiting thread makes no escalation until it reopens', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'waiting' }));
    await runJob(request, SLA_JOB);
    expect(await escalationsOf(request, opened.id)).toEqual([]);
    expect((await thread(request, opened.id)).attributes.slaFirstResponseDueAt).toBe(opened.attributes.slaFirstResponseDueAt);
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'open' }));
    await runJob(request, SLA_JOB);
    expect((await escalationsOf(request, opened.id)).length).toBeGreaterThan(0);
  });

  // -------------------------------------------------------------------------------------------
  // R3, R4, C10: the clocks stop where their events happen
  // -------------------------------------------------------------------------------------------

  test('a reply before due meets the first-response clock; resolving meets the resolution clock', async ({ request }) => {
    needMailpit();
    const { thread: opened, requester } = await customerMail(request);
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'On time.' }));
    await waitForMail(request, requester);
    expect((await thread(request, opened.id)).attributes.slaFirstResponseState).toBe('met');
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'resolved' }));
    const after = await thread(request, opened.id);
    expect(after.attributes.slaResolutionState).toBe('met');
    await runJob(request, SLA_JOB);
    expect(await escalationsOf(request, opened.id), 'both clocks met: nothing fires').toEqual([]);
  });

  test('a clock that breached stays breached when the reply comes', async ({ request }) => {
    needMailpit();
    test.setTimeout(240_000);
    const { thread: opened, requester } = await customerMail(request);
    await waitPast(opened.attributes.slaFirstResponseDueAt);
    await runJob(request, SLA_JOB);
    expect((await thread(request, opened.id)).attributes.slaFirstResponseState).toBe('breached');
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Late.' }));
    await waitForMail(request, requester);
    const after = await thread(request, opened.id);
    expect(after.attributes.slaFirstResponseState).toBe('breached');
    expect(after.attributes.firstResponseAt).toEqual(expect.any(String));
  });

  test('marking a thread spam clears its clocks', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'spam' }));
    const after = await thread(request, opened.id);
    expect([after.attributes.slaFirstResponseState, after.attributes.slaResolutionState]).toEqual(['none', 'none']);
    expect(after.attributes.slaFirstResponseDueAt ?? null).toBeNull();
    expect(after.attributes.slaResolutionDueAt ?? null).toBeNull();
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'open' }));
    expect((await thread(request, opened.id)).attributes.slaFirstResponseState, 'leaving spam sets nothing back').toBe('none');
  });

  test('contacts are tenant records; no caller writes escalations or deliveries', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    await runJob(request, SLA_JOB);
    const [escalation] = await escalationsOf(request, opened.id);
    expect(escalation).toBeDefined();
    const contact = await addContact(request, slaBox, 'breach-2', manager.userId);
    const removed = await call(request, admin, 'DELETE', `/api/${ESCALATION_CONTACTS}/${contact.id}`);
    expect(removed.status, show(removed)).toBe(204);
    const forged = await create(request, admin, `/api/${ESCALATIONS}`, ESCALATIONS, { clock: 'resolution', level: 'breach', status: 'fired' }, {
      thread: { data: { type: THREADS, id: opened.id } },
    });
    expect(forged.status, show(forged)).toBe(403);
    const patched = await call(request, admin, 'PATCH', `/api/${ESCALATIONS}/${escalation.id}`, {
      data: { type: ESCALATIONS, id: escalation.id, attributes: { status: 'superseded' } },
    });
    expect(patched.status, show(patched)).toBe(403);
    const delivery = await create(request, admin, `/api/${ESCALATION_DELIVERIES}`, ESCALATION_DELIVERIES, { status: 'pending' }, {
      escalation: { data: { type: ESCALATIONS, id: escalation.id } },
      user: { data: { type: 'users', id: manager.userId } },
    });
    expect(delivery.status, show(delivery)).toBe(403);
  });

  // -------------------------------------------------------------------------------------------
  // R9–R13, C12–C14: auto-reply
  // -------------------------------------------------------------------------------------------

  test('with shadow on, a matching first mail records shadow and sends nothing', async ({ request }) => {
    const [one, two] = keywords();
    const template = await replyTemplate(request, { messageTemplate: await replyMessageTemplate(request, 'Shadow answer.'), matchKeywords: [one, two] });
    const { message, requester } = await sesCustomerMail(request, { body: `Where is my ${one}? I have the ${two} number.` });
    const decision = await decisionOf(request, message.id);
    expect(decision.attributes.outcome).toBe('shadow');
    expect(relatedId(decision, 'template')).toBe(template.id);
    expect(decision.attributes.confidence).toBe(1);
    expect(decision.attributes.ambiguous).toBe(false);
    if (MAILPIT_URL_SET) expect(await mailIdsTo(request, requester)).toEqual([]);
  });

  test('with shadow off, a matching first mail is answered from its template, Auto-Submitted auto-replied, threaded, and recorded sent', async ({ request }) => {
    needMailpit();
    await settings(request, { 'auto-reply-shadow': false });
    const [one, two] = keywords();
    await replyTemplate(request, { messageTemplate: await replyMessageTemplate(request, 'Your parcel answer, {{ requesterName }}.'), matchKeywords: [one, two] });
    const { message, thread: opened, requester } = await sesCustomerMail(request, { subject: 'Parcel', body: `${one} ${two}` });
    const decision = await decisionOf(request, message.id);
    expect(decision.attributes.outcome).toBe('sent');
    const sent = await waitForMail(request, requester);
    expect(sent.subject).toBe('Re: Parcel');
    expect(sent.text).toContain('Your parcel answer, Acceptance Customer.');
    expect(sent.headers['auto-submitted']).toEqual(['auto-replied']);
    expect(sent.headers['in-reply-to']).toEqual([`<${String(message.attributes.messageId)}>`]);
    const [outbound] = await outboundOf(request, opened.id);
    expect(relatedId(decision, 'reply')).toBe(outbound.id);
    expect(relatedId(outbound, 'author')).toBeNull();
    expect((await thread(request, opened.id)).attributes.autoReplyCount).toBe(1);
  });

  test('each veto is recorded with its code and sends nothing', async ({ request }) => {
    await settings(request, { 'auto-reply-shadow': false, 'auto-reply-max-body-chars': 400 });
    const key = await replyMessageTemplate(request, 'Veto answer.');
    const cases: [string, () => Promise<{ message: Resource; requester: string }>][] = [];
    const words = (): [string, string] => keywords();
    const [noA] = words();
    cases.push(['no-match', () => sesCustomerMail(request, { body: `nothing about ${noA}` })]);
    {
      const [a, b] = words();
      await replyTemplate(request, { messageTemplate: key, matchKeywords: [a, b], autoSend: false });
      cases.push(['not-auto-send', () => sesCustomerMail(request, { body: `${a} ${b}` })]);
    }
    {
      const [a, b] = words();
      await replyTemplate(request, { messageTemplate: key, matchKeywords: [a, b], minConfidence: 0.9 });
      cases.push(['low-confidence', () => sesCustomerMail(request, { body: `only ${a}` })]);
    }
    {
      const [a, b] = words();
      await replyTemplate(request, { messageTemplate: key, matchKeywords: [a, b] });
      await replyTemplate(request, { messageTemplate: key, matchKeywords: [a, b] });
      cases.push(['ambiguous', () => sesCustomerMail(request, { body: `${a} ${b}` })]);
    }
    {
      const [a, b] = words();
      await replyTemplate(request, { messageTemplate: key, matchKeywords: [a, b], category: 'refund' });
      cases.push(['blocked-category', () => sesCustomerMail(request, { body: `${a} ${b}` })]);
    }
    const [ma, mb] = words();
    await replyTemplate(request, { messageTemplate: key, matchKeywords: [ma, mb] });
    cases.push(['automated', () => sesCustomerMail(request, { body: `${ma} ${mb}`, headers: 'Precedence: bulk\n' })]);
    cases.push(['has-attachments', async () => {
      const requester = freshAddress('customer');
      return sesCustomerMail(request, { raw: mailWithAttachments([64], { from: requester, body: `${ma} ${mb}` }), from: requester });
    }]);
    cases.push(['body-too-long', () => sesCustomerMail(request, { body: `${ma} ${mb} ${'x'.repeat(500)}` })]);
    for (const [veto, send] of cases) {
      const { message, requester } = await send();
      const decision = await decisionOf(request, message.id);
      expect([decision.attributes.outcome, decision.attributes.veto], veto).toEqual(['vetoed', veto]);
      if (MAILPIT_URL_SET) expect(await mailIdsTo(request, requester), veto).toEqual([]);
    }
    // not-first-contact: the second inbound message of a thread.
    const first = await sesCustomerMail(request, { subject: 'Twice', body: 'no keywords here' });
    await decisionOf(request, first.message.id);
    const second = await sesCustomerMail(request, {
      from: first.requester,
      subject: 'Re: Twice',
      body: `${ma} ${mb}`,
      headers: `In-Reply-To: <${String(first.message.attributes.messageId)}>\n`,
    });
    expect(second.thread.id).toBe(first.thread.id);
    const decision = await decisionOf(request, second.message.id);
    expect([decision.attributes.outcome, decision.attributes.veto]).toEqual(['vetoed', 'not-first-contact']);
  });

  test('HMAC mail is vetoed dmarc-not-passed', async ({ request }) => {
    await settings(request, { 'auto-reply-shadow': false });
    const box = await newMailbox(request, admin, { provider: 'hmac', extra: { autoReplyEnabled: true } });
    const [a, b] = keywords();
    const created = await create(
      request,
      admin,
      `/api/${REPLY_TEMPLATES}`,
      REPLY_TEMPLATES,
      { category: 'tracking', messageTemplate: await replyMessageTemplate(request, 'Hmac answer.'), matchKeywords: [a, b], autoSend: true, minConfidence: 0.5 },
      { mailbox: { data: { type: 'kn_support_mailboxes', id: box.id } } },
    );
    expect(created.status, show(created)).toBe(201);
    const { message } = await customerMail(request, box, { subject: `${a} ${b}` });
    const decision = await decisionOf(request, message.id);
    expect([decision.attributes.outcome, decision.attributes.veto]).toEqual(['vetoed', 'dmarc-not-passed']);
  });

  test('the daily budget stops auto-replies once spent', async ({ request }) => {
    needMailpit();
    await settings(request, { 'auto-reply-shadow': false });
    const [a, b] = keywords();
    await replyTemplate(request, { messageTemplate: await replyMessageTemplate(request, 'Budget answer.'), matchKeywords: [a, b] });
    const sentToday = (await listedRows(request, AUTO_REPLY_DECISIONS, `filter[mailbox][eq]=${replyBox.id}&filter[outcome][eq]=sent`)).length;
    await patchMailbox(request, admin, replyBox.id, { maxAutoRepliesPerDay: sentToday + 1 });
    try {
      const first = await sesCustomerMail(request, { body: `${a} ${b}` });
      expect((await decisionOf(request, first.message.id)).attributes.outcome).toBe('sent');
      const second = await sesCustomerMail(request, { body: `${a} ${b}` });
      const decision = await decisionOf(request, second.message.id);
      expect([decision.attributes.outcome, decision.attributes.veto]).toEqual(['vetoed', 'daily-budget']);
      expect(await mailIdsTo(request, second.requester)).toEqual([]);
    } finally {
      await patchMailbox(request, admin, replyBox.id, { maxAutoRepliesPerDay: 200 });
    }
  });

  test('a mailbox with auto-reply off records no decision', async ({ request }) => {
    const { message } = await customerMail(request, await newMailbox(request, admin, { provider: 'hmac' }));
    await runJob(request, AUTO_REPLY_JOB);
    expect(await listedRows(request, AUTO_REPLY_DECISIONS, `filter[message][eq]=${message.id}`)).toEqual([]);
  });

  test('one decision per message, however many runs', async ({ request }) => {
    const { message } = await sesCustomerMail(request, { body: 'nothing to match' });
    await runJob(request, AUTO_REPLY_JOB);
    await runJob(request, AUTO_REPLY_JOB);
    expect(await listedRows(request, AUTO_REPLY_DECISIONS, `filter[message][eq]=${message.id}`)).toHaveLength(1);
  });

  test('an auto-reply leaves the first-response clock pending', async ({ request }) => {
    needMailpit();
    await settings(request, { 'auto-reply-shadow': false });
    await patchMailbox(request, admin, replyBox.id, { slaFirstResponseMinutes: 60 });
    try {
      const [a, b] = keywords();
      await replyTemplate(request, { messageTemplate: await replyMessageTemplate(request, 'Clock answer.'), matchKeywords: [a, b] });
      const { message, thread: opened, requester } = await sesCustomerMail(request, { body: `${a} ${b}` });
      expect((await decisionOf(request, message.id)).attributes.outcome).toBe('sent');
      await waitForMail(request, requester);
      const after = await thread(request, opened.id);
      expect(after.attributes.slaFirstResponseState).toBe('pending');
      expect(after.attributes.firstResponseAt ?? null).toBeNull();
    } finally {
      await patchMailbox(request, admin, replyBox.id, { slaFirstResponseMinutes: null });
    }
  });

  // -------------------------------------------------------------------------------------------
  // R14, C15: the report
  // -------------------------------------------------------------------------------------------

  test("a customer's mail within 72 hours of an auto-reply stamps followedUpAt", async ({ request }) => {
    needMailpit();
    await settings(request, { 'auto-reply-shadow': false });
    const [a, b] = keywords();
    await replyTemplate(request, { messageTemplate: await replyMessageTemplate(request, 'Follow-up answer.'), matchKeywords: [a, b] });
    const first = await sesCustomerMail(request, { subject: 'Follow up', body: `${a} ${b}` });
    const decision = await decisionOf(request, first.message.id);
    expect(decision.attributes.outcome).toBe('sent');
    expect(decision.attributes.followedUpAt ?? null).toBeNull();
    await waitForMail(request, first.requester);
    await sesCustomerMail(request, {
      from: first.requester,
      subject: 'Re: Follow up',
      body: 'That did not help.',
      headers: `In-Reply-To: <${String(first.message.attributes.messageId)}>\n`,
    });
    expect((await record(request, AUTO_REPLY_DECISIONS, decision.id)).attributes.followedUpAt).toEqual(expect.any(String));
  });

  test('the auto-replies page is a seeded view whose route needs KN_SUPPORT__MANAGER', async ({ request }) => {
    const found = await call(request, admin, 'GET', `/api/ui-routes?filter[path][eq]=${encodeURIComponent('/m/kn-support/auto-replies')}`);
    expect(found.status, show(found)).toBe(200);
    const [route] = resourcesOf(found);
    expect(route, show(found)).toBeDefined();
    expect(route.attributes.permissions).toEqual([MANAGER_PERMISSION]);
    const view = await call(request, admin, 'GET', `/api/ui-views?filter[name][eq]=kn-support.auto-replies`);
    expect(view.status, show(view)).toBe(200);
    expect(JSON.stringify(view.body)).toContain(AUTO_REPLY_DECISIONS);
  });
});
