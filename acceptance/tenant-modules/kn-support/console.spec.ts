/**
 * kn-support, the console and replies (kn-dev specs/p6/06-support-console.md §6).
 *
 * The platform admin registers kn-support through the module fixture's proxy; tenant A's admin
 * (and tenant B's, when it is configured) installs it in `beforeAll` and creates the credentials
 * `inbound-hmac` and `reply-token`; `afterAll` deletes them and uninstalls with `removeData`. Mail
 * reaches a mailbox through the HMAC sender (`support/support.ts`); replies are read in Mailpit.
 *
 * Callers, each with an admin-minted PAT:
 * - an agent: `INTERNAL`, read on mailboxes, threads and messages, `KN_FILES__USE`, `KN_SUPPORT__AGENT`;
 * - a manager: the agent's grants plus `KN_SUPPORT__MANAGER`;
 * - a user holding `KN_SUPPORT__AGENT` without the read grants;
 * - a portal user and an inactive internal user, as assignees only.
 *
 * The cases skip without `KN_SUPPORT_URL` and `PLATFORM_*`, and until slice p6/06 is built; the
 * mail cases also skip without `MAILPIT_URL`, the browser cases without `UI_*`, the cross-tenant
 * case without tenant B. They run in order on one worker and share the installs.
 */
import { randomBytes, randomUUID } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import {
  MAILPIT_URL_SET,
  TEMPLATES,
  admitted,
  deactivate,
  mailIdsTo,
  profileWith,
  userIdOf,
  userOn,
  waitForMail,
  type Caller,
} from '../support/alerting';
import { admin, call, need, platformAdmin, resourceOf, resourcesOf, show, tenantB, until, type Client, type Resource } from '../support/api';
import { browserConfigured, signIn, test, uiPath } from '../support/browser';
import { forSlice } from '../support/slices';
import {
  ACTIONS,
  AGENT_GRANTS,
  AGENT_PERMISSION,
  ASSIGN,
  CLAIM,
  INBOUND_HMAC,
  MAILBOXES,
  MANAGER_PERMISSION,
  REPLY,
  REPLY_TEMPLATE,
  REPLY_TOKEN,
  SET_STATUS,
  THREADS,
  actionCall,
  createSigningKey,
  expectActionError,
  expectOutput,
  freshAddress,
  hmacMail,
  installSupport,
  mail,
  messagesOf,
  newMailbox,
  outboundOf,
  patchMailbox,
  record,
  registerSupport,
  relatedId,
  removeSupport,
  replyAddress,
  setSettings,
  signingKey,
  supportUnavailable,
  suppressAs,
  tenantIdOf,
  type TenantInstall,
} from '../support/support';
import { expect } from '../support/test';
import { wire } from '../../support/wire';

test.describe('kn-support: the console and replies (spec p6/06)', forSlice('p6/06'), () => {
  test.describe.configure({ mode: 'serial' });

  let context: APIRequestContext | null = null;
  let versionId: string | null = null;
  let tenantA: TenantInstall | null = null;
  let tenantBInstall: TenantInstall | null = null;
  let consent: Record<string, unknown> = {};
  let hmacSecret = '';
  let replySecret = '';
  let tenantAId = '';
  /** The shared mailbox: it has a `replyDomain`, so replies carry a reply token. */
  let mailbox: Resource;
  let replyDomain = '';
  let agent: Caller;
  let manager: Caller;
  /** Holds `KN_SUPPORT__AGENT` but no read on threads. */
  let blind: Caller;
  let portal: Caller;
  let inactive: Caller;
  const users: string[] = [];
  const suppressions: string[] = [];
  let settingsChanged = false;

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = supportUnavailable(platformAdmin);
    test.skip(why !== null, why ?? '');
    test.setTimeout(300_000);
    context = await playwright.request.newContext();
    versionId = await registerSupport(context, platformAdmin as Client, moduleFixture);
    const installed = await installSupport(context, admin, versionId);
    consent = installed.plan;
    tenantA = { client: admin, installId: installed.installId, credentials: new Map() };
    tenantAId = await tenantIdOf(context, admin);
    hmacSecret = signingKey();
    replySecret = signingKey();
    tenantA.credentials.set(INBOUND_HMAC, await createSigningKey(context, admin, INBOUND_HMAC, hmacSecret));
    tenantA.credentials.set(REPLY_TOKEN, await createSigningKey(context, admin, REPLY_TOKEN, replySecret));
    replyDomain = `reply-${randomBytes(3).toString('hex')}.example.com`;
    mailbox = await newMailbox(context, admin, { provider: 'hmac', extra: { replyDomain } });
    if (tenantB !== null) {
      const other = await installSupport(context, tenantB, versionId);
      tenantBInstall = { client: tenantB, installId: other.installId, credentials: new Map() };
      tenantBInstall.credentials.set(INBOUND_HMAC, await createSigningKey(context, tenantB, INBOUND_HMAC, hmacSecret));
    }
    const agentProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE', AGENT_PERMISSION]);
    agent = await userOn(context, agentProfile, 'INTERNAL', 'agent');
    const managerProfile = await profileWith(context, AGENT_GRANTS, ['KN_FILES__USE', AGENT_PERMISSION, MANAGER_PERMISSION]);
    manager = await userOn(context, managerProfile, 'INTERNAL', 'manager');
    const blindProfile = await profileWith(context, { [MAILBOXES]: AGENT_GRANTS[MAILBOXES] }, [AGENT_PERMISSION]);
    blind = await userOn(context, blindProfile, 'INTERNAL', 'agent without read on threads');
    portal = await userOn(context, agentProfile, 'PORTAL', 'portal user');
    inactive = await userOn(context, agentProfile, 'INTERNAL', 'inactive user');
    users.push(agent.userId, manager.userId, blind.userId, portal.userId, inactive.userId);
    await deactivate(context, inactive.userId);
    for (const caller of [agent, manager]) await admitted(context, caller.client, `/api/${THREADS}?page[size]=1`);
    await admitted(context, blind.client, '/api/module-actions');
  });

  test.afterEach(async ({ request }) => {
    if (!settingsChanged || tenantA === null) return;
    await setSettings(request, admin, tenantA.installId, {});
    settingsChanged = false;
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const id of suppressions) await call(context, admin, 'DELETE', `/api/email-suppressions/${id}`);
    for (const user of users) await deactivate(context, user);
    await removeSupport(context, tenantBInstall);
    await removeSupport(context, tenantA);
    if (platformAdmin !== null && versionId !== null) await call(context, platformAdmin, 'DELETE', `/api/admin/module-versions/${versionId}`);
    await context.dispose();
  });

  // -------------------------------------------------------------------------------------------
  // Helpers of this file
  // -------------------------------------------------------------------------------------------

  function needMailpit(): void {
    test.skip(!MAILPIT_URL_SET, 'needs MAILPIT_URL');
  }

  /** A fresh customer mail to `target` (the shared mailbox by default); returns its message and thread. */
  async function customerMail(
    request: APIRequestContext,
    input: { subject?: string; headers?: string; from?: string; fixture?: string } = {},
    target: Resource = mailbox,
  ): Promise<{ message: Resource; thread: Resource; requester: string }> {
    const requester = input.from ?? freshAddress('customer');
    const raw = mail(input.fixture ?? 'plain.eml', { from: requester, subject: input.subject, headers: input.headers });
    const { message, thread } = await hmacMail(request, admin, target, raw, hmacSecret);
    return { message, thread, requester };
  }

  /** The thread as the admin reads it now. */
  function thread(request: APIRequestContext, id: string): Promise<Resource> {
    return record(request, THREADS, id);
  }

  /** The local part of a mailbox's address. */
  function localOf(target: Resource): string {
    const address = String(target.attributes.address);
    return address.slice(0, address.indexOf('@'));
  }

  /** The one header value of `name` in `headers` (names lower case), or null. */
  function header(headers: Record<string, string[]>, name: string): string | null {
    const values = headers[name] ?? [];
    return values.length === 0 ? null : values[0];
  }

  /** Changes tenant A's install settings; `afterEach` restores the defaults. */
  async function settings(request: APIRequestContext, values: Record<string, unknown>): Promise<void> {
    settingsChanged = true;
    await setSettings(request, admin, (tenantA as TenantInstall).installId, values);
  }

  // -------------------------------------------------------------------------------------------
  // C1, C5, C6: what the install declares, and who may call what
  // -------------------------------------------------------------------------------------------

  test("the install's consent lists the four direct actions, their permissions and kn-notify.send v2", async () => {
    const text = JSON.stringify(consent.consent ?? consent);
    for (const needle of [...ACTIONS.map((action) => action.split('.')[1]), AGENT_PERMISSION, MANAGER_PERMISSION, 'kn-notify.send']) {
      expect(text, `the consent names ${needle}: ${text}`).toContain(needle);
    }
    expect(text, 'the port at version 2').toMatch(/kn-notify\.send[^}]*"version":\s*2/);
  });

  test('module-actions lists claim, set-status and reply to an agent, assign only to a manager, none to a user without the permissions', async ({ request }) => {
    const listedFor = async (client: Client): Promise<string[]> => {
      const listed = await call(request, client, 'GET', '/api/module-actions');
      expect(listed.status, show(listed)).toBe(200);
      return resourcesOf(listed)
        .filter((action) => action.attributes.module === 'kn-support')
        .map((action) => action.id);
    };
    expect((await listedFor(agent.client)).sort()).toEqual([CLAIM, REPLY, SET_STATUS].sort());
    expect((await listedFor(manager.client)).sort()).toEqual([...ACTIONS].sort());
    const plainProfile = await profileWith(request, AGENT_GRANTS);
    const plain = await userOn(request, plainProfile, 'INTERNAL', 'reader without the permissions');
    users.push(plain.userId);
    await admitted(request, plain.client, '/api/module-actions');
    expect(await listedFor(plain.client)).toEqual([]);
  });

  // -------------------------------------------------------------------------------------------
  // R3, R4, C7, C8: claim and assign
  // -------------------------------------------------------------------------------------------

  test('an agent claims an open thread and becomes its assignee', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    expect(relatedId(opened, 'assignee')).toBeNull();
    const output = expectOutput(await actionCall(request, agent.client, CLAIM, opened.id));
    expect(output).toEqual({ thread: opened.id, assignee: agent.userId });
    const claimed = await thread(request, opened.id);
    expect(relatedId(claimed, 'assignee')).toBe(agent.userId);
    expect(claimed.attributes.assignedAt).toEqual(expect.any(String));
    expect(claimed.attributes.status, 'claiming changes no status').toBe('open');
    // Claiming again answers the same and changes nothing.
    expectOutput(await actionCall(request, agent.client, CLAIM, opened.id));
    expect((await thread(request, opened.id)).attributes.assignedAt).toBe(claimed.attributes.assignedAt);
  });

  test('claiming or assigning a closed thread is ThreadClosed', async ({ request }) => {
    for (const status of ['resolved', 'closed', 'archived', 'spam']) {
      const { thread: opened } = await customerMail(request);
      expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status }));
      expectActionError(await actionCall(request, agent.client, CLAIM, opened.id), 'Support.ThreadClosed');
      expectActionError(await actionCall(request, manager.client, ASSIGN, opened.id, { assignee: agent.userId }), 'Support.ThreadClosed');
      const after = await thread(request, opened.id);
      expect(relatedId(after, 'assignee'), status).toBeNull();
      expect(after.attributes.status, status).toBe(status);
    }
  });

  test('a manager assigns to an active internal user and unassigns; a portal, inactive or unknown user is AssigneeInvalid', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    expect(expectOutput(await actionCall(request, manager.client, ASSIGN, opened.id, { assignee: agent.userId }))).toEqual({
      thread: opened.id,
      assignee: agent.userId,
    });
    expect(relatedId(await thread(request, opened.id), 'assignee')).toBe(agent.userId);
    for (const assignee of [portal.userId, inactive.userId, wire('usr', randomUUID())]) {
      expectActionError(await actionCall(request, manager.client, ASSIGN, opened.id, { assignee }), 'Support.AssigneeInvalid');
      expect(relatedId(await thread(request, opened.id), 'assignee'), assignee).toBe(agent.userId);
    }
    expectOutput(await actionCall(request, manager.client, ASSIGN, opened.id, { assignee: null }));
    const cleared = await thread(request, opened.id);
    expect(relatedId(cleared, 'assignee')).toBeNull();
    expect(cleared.attributes.assignedAt ?? null).toBeNull();
    expect(cleared.attributes.status).toBe('open');
  });

  test('assign is 404 to an agent without the manager permission', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    const tried = await actionCall(request, agent.client, ASSIGN, opened.id, { assignee: agent.userId });
    expect(tried.result.status, show(tried.result)).toBe(404);
    expect(relatedId(await thread(request, opened.id), 'assignee')).toBeNull();
  });

  // -------------------------------------------------------------------------------------------
  // R1, R15, C6: core decides who may act on which thread
  // -------------------------------------------------------------------------------------------

  test('every action is 404 to a caller who cannot read the thread', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    const calls: [string, Record<string, unknown>][] = [
      [CLAIM, {}],
      [SET_STATUS, { status: 'resolved' }],
      [REPLY, { body: 'Should never be sent.' }],
    ];
    for (const [action, parameters] of calls) {
      const tried = await actionCall(request, blind.client, action, opened.id, parameters);
      expect(tried.result.status, `${action}: ${show(tried.result)}`).toBe(404);
      // An unknown thread answers the same.
      const unknown = await actionCall(request, agent.client, action, wire('sth', randomUUID()), parameters);
      expect(unknown.result.status, `${action} on an unknown id: ${show(unknown.result)}`).toBe(404);
    }
    const after = await thread(request, opened.id);
    expect(after.attributes.status).toBe('open');
    expect(relatedId(after, 'assignee')).toBeNull();
    expect(await outboundOf(request, opened.id)).toEqual([]);
  });

  test("tenant B's agent cannot act on tenant A's thread: 404", async ({ request }) => {
    const client = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const { thread: opened } = await customerMail(request);
    for (const [action, parameters] of [
      [CLAIM, {}],
      [SET_STATUS, { status: 'spam' }],
      [REPLY, { body: 'Cross-tenant.' }],
    ] as const) {
      const tried = await actionCall(request, client, action, opened.id, parameters);
      expect(tried.result.status, `${action}: ${show(tried.result)}`).toBe(404);
    }
    expect((await thread(request, opened.id)).attributes.status).toBe('open');
  });

  // -------------------------------------------------------------------------------------------
  // R5, C9: status
  // -------------------------------------------------------------------------------------------

  test('set-status moves a thread through waiting, resolved, closed, open; resolvedAt and closedAt are stamped once; an unknown status is 400', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    expect(expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'waiting' }))).toEqual({ thread: opened.id, status: 'waiting' });
    let current = await thread(request, opened.id);
    expect(current.attributes.status).toBe('waiting');
    expect(current.attributes.resolvedAt ?? null).toBeNull();
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'resolved' }));
    current = await thread(request, opened.id);
    const resolvedAt = current.attributes.resolvedAt;
    expect(resolvedAt).toEqual(expect.any(String));
    expect(current.attributes.closedAt ?? null).toBeNull();
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'closed' }));
    current = await thread(request, opened.id);
    const closedAt = current.attributes.closedAt;
    expect(closedAt).toEqual(expect.any(String));
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'open' }));
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'resolved' }));
    expectOutput(await actionCall(request, agent.client, SET_STATUS, opened.id, { status: 'archived' }));
    current = await thread(request, opened.id);
    expect(current.attributes.status).toBe('archived');
    expect(current.attributes.resolvedAt, 'stamped once').toBe(resolvedAt);
    expect(current.attributes.closedAt, 'stamped once').toBe(closedAt);
    for (const status of ['assigned', 'OPEN', '', 'deleted']) {
      const tried = await actionCall(request, agent.client, SET_STATUS, opened.id, { status });
      expect(tried.result.status, `${status}: ${show(tried.result)}`).toBe(400);
    }
    expect((await thread(request, opened.id)).attributes.status).toBe('archived');
  });

  test('no caller writes assignee, status or awaitingReply through the records API, MODIFY_ALL_DATA included', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    for (const caller of [admin, agent.client, manager.client]) {
      for (const attributes of [{ status: 'resolved' }, { awaitingReply: false }, { firstResponseAt: new Date().toISOString() }]) {
        const patched = await call(request, caller, 'PATCH', `/api/${THREADS}/${opened.id}`, { data: { type: THREADS, id: opened.id, attributes } });
        expect(patched.status, `${caller.label} ${JSON.stringify(attributes)}: ${show(patched)}`).toBe(403);
      }
      const assigned = await call(request, caller, 'PATCH', `/api/${THREADS}/${opened.id}`, {
        data: { type: THREADS, id: opened.id, attributes: {}, relationships: { assignee: { data: { type: 'users', id: agent.userId } } } },
      });
      expect(assigned.status, `${caller.label} assigns: ${show(assigned)}`).toBe(403);
    }
    const after = await thread(request, opened.id);
    expect(after.attributes.status).toBe('open');
    expect(relatedId(after, 'assignee')).toBeNull();
  });

  // -------------------------------------------------------------------------------------------
  // R6–R12, C11–C14: replies
  // -------------------------------------------------------------------------------------------

  test('a reply reaches the requester only (a recipient parameter is 400), with the subject Re:, the mailbox name, the reply token in Reply-To, In-Reply-To and References, and no Auto-Submitted', async ({ request }) => {
    needMailpit();
    const parentId = `${randomUUID()}@acc.example.net`;
    const { message, thread: opened, requester } = await customerMail(request, {
      subject: 'Order question',
      headers: `References: <${parentId}>\n`,
    });
    // No parameter chooses a recipient: the input schema is closed.
    const steered = await actionCall(request, agent.client, REPLY, opened.id, { body: 'Steered.', to: 'elsewhere@example.com' });
    expect(steered.result.status, show(steered.result)).toBe(400);
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Thanks, we are on it.' }));
    const sent = await waitForMail(request, requester);
    expect(await mailIdsTo(request, 'elsewhere@example.com')).toEqual([]);
    expect(sent.subject).toBe('Re: Order question');
    expect(sent.text).toContain('Thanks, we are on it.');
    expect(sent.text).toContain(String(mailbox.attributes.name));
    expect(header(sent.headers, 'from') ?? '', 'the mailbox name is the From name').toContain(String(mailbox.attributes.name));
    expect(header(sent.headers, 'reply-to')).toContain(replyAddress(localOf(mailbox), replyDomain, replySecret, tenantAId, opened.id));
    const inReplyTo = `<${String(message.attributes.messageId)}>`;
    expect(header(sent.headers, 'in-reply-to')).toBe(inReplyTo);
    expect((header(sent.headers, 'references') ?? '').split(/\s+/)).toEqual([`<${parentId}>`, inReplyTo]);
    expect(header(sent.headers, 'auto-submitted'), "a person's reply is not automatic mail").toBeNull();
    // A subject that already starts with re: gets no second one.
    const again = await customerMail(request, { subject: 'RE: Already a reply' });
    expectOutput(await actionCall(request, agent.client, REPLY, again.thread.id, { body: 'Second.' }));
    expect((await waitForMail(request, again.requester)).subject).toBe('RE: Already a reply');
  });

  test('a reply records an outbound message with its author, Message-ID and deliveryStatus, and stamps firstResponseAt, lastOutboundAt and awaitingReply', async ({ request }) => {
    needMailpit();
    const { thread: opened, requester } = await customerMail(request);
    expect(opened.attributes.awaitingReply).toBe(true);
    const output = expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Recorded reply.' }));
    const sent = await waitForMail(request, requester);
    const [outbound, ...more] = await outboundOf(request, opened.id);
    expect(more).toEqual([]);
    expect(output.message).toBe(outbound.id);
    expect(['queued', 'sent']).toContain(output.deliveryStatus);
    expect(outbound.attributes.kind).toBe('email');
    expect(relatedId(outbound, 'author')).toBe(agent.userId);
    expect(outbound.attributes.bodyText).toBe('Recorded reply.');
    expect(outbound.attributes.toAddresses, 'one TEXT address, as inbound mail stores it').toBe(requester);
    expect(`<${String(outbound.attributes.messageId)}>`).toBe(header(sent.headers, 'message-id'));
    expect(output.messageId).toBe(outbound.attributes.messageId);
    expect(outbound.attributes.emailMessage).toEqual(expect.any(String));
    const after = await thread(request, opened.id);
    expect(after.attributes.firstResponseAt).toEqual(expect.any(String));
    expect(after.attributes.lastOutboundAt).toEqual(expect.any(String));
    expect(after.attributes.awaitingReply).toBe(false);
    expect(after.attributes.messageCount).toBe(2);
  });

  test('a second reply keeps firstResponseAt', async ({ request }) => {
    needMailpit();
    const { thread: opened, requester } = await customerMail(request);
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'First.' }));
    await waitForMail(request, requester);
    const first = await thread(request, opened.id);
    expectOutput(await actionCall(request, manager.client, REPLY, opened.id, { body: 'Second.' }));
    await until(() => mailIdsTo(request, requester), (ids) => ids.length === 2, 60_000);
    const second = await thread(request, opened.id);
    expect(second.attributes.firstResponseAt).toBe(first.attributes.firstResponseAt);
    expect(String(second.attributes.lastOutboundAt) >= String(first.attributes.lastOutboundAt)).toBe(true);
    expect((await outboundOf(request, opened.id)).map((row) => relatedId(row, 'author'))).toEqual([agent.userId, manager.userId]);
  });

  test('two calls with one idempotencyKey send one mail and record one message', async ({ request }) => {
    needMailpit();
    const { thread: opened, requester } = await customerMail(request);
    const idempotencyKey = randomUUID();
    const first = expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Once.' }, { idempotencyKey }));
    const second = expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Once.' }, { idempotencyKey }));
    expect(second.message).toBe(first.message);
    await waitForMail(request, requester);
    expect(await mailIdsTo(request, requester)).toHaveLength(1);
    expect(await outboundOf(request, opened.id)).toHaveLength(1);
  });

  test('a reply after a bounce or auto-submitted mail is AutomatedMail; to an unattended requester NoReplyAddress; on spam Spam; none writes a message', async ({ request }) => {
    const cases: [string, { headers?: string; from?: string }, string][] = [
      ['bounce', { headers: 'Return-Path: <>\n' }, 'Support.AutomatedMail'],
      ['auto-submitted', { headers: 'Auto-Submitted: auto-replied\n' }, 'Support.AutomatedMail'],
      ['unattended', { from: `noreply-${randomBytes(3).toString('hex')}@example.net` }, 'Support.NoReplyAddress'],
    ];
    for (const [label, input, name] of cases) {
      const { thread: opened } = await customerMail(request, input);
      expectActionError(await actionCall(request, agent.client, REPLY, opened.id, { body: `To ${label}.` }), name);
      expect(await outboundOf(request, opened.id), label).toEqual([]);
    }
    // The unattended list is the install's setting (spec p6/05 C12).
    const local = `desk${randomBytes(3).toString('hex')}`;
    await settings(request, { 'unattended-local-parts': [local] });
    const custom = await customerMail(request, { from: `${local}@example.net` });
    expectActionError(await actionCall(request, agent.client, REPLY, custom.thread.id, { body: 'Custom list.' }), 'Support.NoReplyAddress');
    const { thread: spam } = await customerMail(request);
    expectOutput(await actionCall(request, agent.client, SET_STATUS, spam.id, { status: 'spam' }));
    expectActionError(await actionCall(request, agent.client, REPLY, spam.id, { body: 'To spam.' }), 'Support.Spam');
    expect(await outboundOf(request, spam.id)).toEqual([]);
    // Bulk mail may be answered.
    needMailpit();
    const bulk = await customerMail(request, { headers: 'Precedence: bulk\n' });
    expectOutput(await actionCall(request, agent.client, REPLY, bulk.thread.id, { body: 'To a list.' }));
    await waitForMail(request, bulk.requester);
  });

  test('a reply to a bounced address is Suppressed and records a suppressed message; an unsubscribed address still gets it', async ({ request }) => {
    needMailpit();
    const bounced = await customerMail(request);
    suppressions.push(await suppressAs(request, bounced.requester, 'BOUNCE'));
    expectActionError(await actionCall(request, agent.client, REPLY, bounced.thread.id, { body: 'Bounced.' }), 'Support.Suppressed');
    const [row] = await outboundOf(request, bounced.thread.id);
    expect(row.attributes.deliveryStatus).toBe('suppressed');
    const after = await thread(request, bounced.thread.id);
    expect(after.attributes.firstResponseAt ?? null, 'a suppressed reply is no response').toBeNull();
    expect(after.attributes.awaitingReply).toBe(true);
    expect(await mailIdsTo(request, bounced.requester)).toEqual([]);
    const unsubscribed = await customerMail(request);
    suppressions.push(await suppressAs(request, unsubscribed.requester, 'UNSUBSCRIBE'));
    expectOutput(await actionCall(request, agent.client, REPLY, unsubscribed.thread.id, { body: 'A reply is transactional.' }));
    await waitForMail(request, unsubscribed.requester);
  });

  test("the customer's answer to the reply joins the thread by its reply token, and awaitingReply is true again", async ({ request }) => {
    needMailpit();
    const { thread: opened, requester } = await customerMail(request, { subject: 'Token round trip' });
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Please answer this mail.' }));
    const sent = await waitForMail(request, requester);
    const replyTo = (header(sent.headers, 'reply-to') ?? '').replace(/^.*</, '').replace(/>.*$/, '');
    expect(replyTo).toContain(`@${replyDomain}`);
    const answer = await hmacMail(request, admin, mailbox, mail('plain.eml', { from: requester, to: replyTo, subject: 'Changed subject' }), hmacSecret);
    expect(answer.thread.id).toBe(opened.id);
    const after = await thread(request, opened.id);
    expect(after.attributes.awaitingReply).toBe(true);
    expect(after.attributes.messageCount).toBe(3);
  });

  test('a mailbox without replyDomain replies with Reply-To the mailbox address', async ({ request }) => {
    needMailpit();
    const plain = await newMailbox(request, admin, { provider: 'hmac' });
    const { thread: opened, requester } = await customerMail(request, {}, plain);
    expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'No token.' }));
    const sent = await waitForMail(request, requester);
    expect(header(sent.headers, 'reply-to')).toContain(String(plain.attributes.address));
    expect(header(sent.headers, 'reply-to')).not.toContain('+r');
  });

  test("replyFromAddress without the tenant's relay is SendRefused and records a failed message", async ({ request }) => {
    const own = await newMailbox(request, admin, { provider: 'hmac' });
    await patchMailbox(request, admin, own.id, { replyFromAddress: freshAddress('help'), replyFromName: 'Help Desk' });
    const { thread: opened, requester } = await customerMail(request, {}, own);
    expectActionError(await actionCall(request, agent.client, REPLY, opened.id, { body: 'From my own domain.' }), 'Support.SendRefused');
    const [row] = await outboundOf(request, opened.id);
    expect(row.attributes.deliveryStatus).toBe('failed');
    expect((await thread(request, opened.id)).attributes.firstResponseAt ?? null).toBeNull();
    if (MAILPIT_URL_SET) expect(await mailIdsTo(request, requester)).toEqual([]);
  });

  test('an empty body or one over 100000 characters is 400 and sends nothing', async ({ request }) => {
    const { thread: opened } = await customerMail(request);
    for (const body of ['', 'x'.repeat(100_001)]) {
      const tried = await actionCall(request, agent.client, REPLY, opened.id, { body });
      expect(tried.result.status, `${body.length} characters: ${show(tried.result)}`).toBe(400);
    }
    const missing = await actionCall(request, agent.client, REPLY, opened.id, {});
    expect(missing.result.status, show(missing.result)).toBe(400);
    expect(await outboundOf(request, opened.id)).toEqual([]);
  });

  test('an edited kn_support.reply template is what the customer receives', async ({ request }) => {
    needMailpit();
    const found = await call(request, admin, 'GET', `${TEMPLATES}?filter[key][eq]=${REPLY_TEMPLATE}&filter[locale][eq]=en`);
    expect(found.status, show(found)).toBe(200);
    const [template] = resourcesOf(found);
    expect(template, 'the packaged kn_support.reply template').toBeDefined();
    expect(template.attributes.transactional).toBe(true);
    const original = template.attributes.text;
    const edited = await call(request, admin, 'PATCH', `${TEMPLATES}/${template.id}`, {
      data: { type: 'message-templates', id: template.id, attributes: { text: '{{ body }}\n\n-- Edited signature' } },
    });
    expect(edited.status, show(edited)).toBe(200);
    try {
      const { thread: opened, requester } = await customerMail(request);
      expectOutput(await actionCall(request, agent.client, REPLY, opened.id, { body: 'Signed reply.' }));
      const sent = await waitForMail(request, requester);
      expect(sent.text).toContain('Signed reply.');
      expect(sent.text).toContain('-- Edited signature');
    } finally {
      await call(request, admin, 'PATCH', `${TEMPLATES}/${template.id}`, {
        data: { type: 'message-templates', id: template.id, attributes: { text: original } },
      });
    }
  });

  // -------------------------------------------------------------------------------------------
  // R1, R2, R13, C15–C17: the console in the browser
  // -------------------------------------------------------------------------------------------

  test('(browser) an agent opens the inbox, a thread and an HTML message: the body is in an empty-sandbox frame and Load images puts the remote image tags in place (none load under the default image origins)', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    const subject = `Console html ${randomBytes(3).toString('hex')}`;
    const { message, thread: opened } = await customerMail(request, { fixture: 'html.eml', subject });
    expect(Number(message.attributes.blockedImages)).toBeGreaterThan(0);
    await signIn(page);
    await page.goto(uiPath('/m/kn-support/inbox'));
    await page.getByText(subject).first().click();
    await expect(page).toHaveURL(new RegExp(`/m/kn-support/threads/${opened.id}`));
    // The related list links its first column (kn-sdk-web RelatedList); the row itself is not a link.
    await page.getByRole('row').filter({ hasText: 'inbound' }).first().getByRole('link', { name: 'inbound' }).click();
    await expect(page).toHaveURL(new RegExp(`/m/kn-support/messages/${message.id}`));
    const frame = page.getByTestId('view-node-mail-body-document-frame');
    await expect(frame).toBeVisible();
    expect(await frame.getAttribute('sandbox'), 'an empty sandbox: no script, no same origin').toBe('');
    expect(await frame.getAttribute('referrerpolicy')).toBe('no-referrer');
    const body = page.frameLocator('[data-testid="view-node-mail-body-document-frame"]');
    await expect(body.getByText('reader').first()).toBeVisible();
    await expect(body.locator('img[src^="http"]')).toHaveCount(0);
    await expect(page.getByTestId('view-node-mail-body-document-remote-images')).toBeVisible();
    await page.getByTestId('view-node-mail-body-document-load-images').click();
    await expect(body.locator('img[src^="https://tracker.example.com/"]').first()).toBeAttached();
    expect(await page.getByTestId('view-node-mail-body-document-frame').getAttribute('sandbox'), 'loading images adds no sandbox token').toBe('');
  });

  test('(browser) an agent claims and replies from the thread page and the reply shows in the thread', async ({ page, request }) => {
    test.skip(!browserConfigured(), 'needs UI_BASE_URL, UI_TENANT_SLUG, UI_USERNAME and UI_PASSWORD');
    needMailpit();
    const { thread: opened, requester } = await customerMail(request, { subject: `Console reply ${randomBytes(3).toString('hex')}` });
    const me = await userIdOf(request, admin);
    await signIn(page);
    await page.goto(uiPath(`/m/kn-support/threads/${opened.id}`));
    await page.getByRole('button', { name: /^claim$/i }).click();
    await until(async () => relatedId(await thread(request, opened.id), 'assignee'), (assignee) => assignee === me, 15_000);
    expect(relatedId(await thread(request, opened.id), 'assignee')).toBe(me);
    await page.getByRole('button', { name: /^reply$/i }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByRole('textbox').first().fill('Answered from the console.');
    await dialog.getByRole('button', { name: /^send$/i }).click();
    await expect(page.getByRole('row').filter({ hasText: 'outbound' }).first(), 'the reply shows without a reload').toBeVisible();
    const sent = await waitForMail(request, requester);
    expect(sent.text).toContain('Answered from the console.');
    expect((await messagesOf(request, opened.id)).filter((row) => row.attributes.direction === 'outbound')).toHaveLength(1);
    expect(resourceOf(await call(request, admin, 'GET', `/api/${THREADS}/${opened.id}`)).attributes.awaitingReply).toBe(false);
  });
});
