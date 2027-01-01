/**
 * P11.06 — what a schedule sends arrives (kn-dev spec specs/p11/06-delivery.md §6: R9, R13, R17–R19,
 * R21, R22, R25). Who may make one is acceptance/api's `schedules.spec.ts` and `copies.spec.ts`; the
 * clock, a budget, a refused address and a chat channel are kn-core's and kn-notify's own tests.
 *
 * Each record is read by who made it alone, so the same report says something else to each reader.
 * A mail is found by the report's name, which has this run's prefix. MAILPIT_URL is required.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { onOwnProfile, type OwnProfile } from '../../support/own-profile';
import { admin, call, create, dropScratch, member, need, resourceOf, resourcesOf, scratchCollection, show, update, until, type Client, type Resource, type Scratch } from '../support/api';
import { attachmentOf, freshRecipient, MAIL_TIMEOUT_MS, newestMailsTo, type MailWithFiles } from '../support/mail';
import { removeTenantSetting, writeTenantSetting } from '../support/retention';
import { forSlice } from '../support/slices';

type Json = Record<string, unknown>;
const DOMAINS = 'reports.copies.allowed-domains';
const PERMISSIONS = ['API_ACCESS', 'CREATE_REPORTS', 'SHARE_REPORTS', 'EXPORT_REPORTS', 'SEND_REPORT_COPIES'];

test.describe('P11.06 a report that arrives by itself', forSlice('p11/06'), () => {
  const prefix = `acc_p1106m_${Date.now().toString(36)}`;
  let jobs: Scratch | null = null;
  let grant: Awaited<ReturnType<typeof grantOwnedRecordAccess>> | undefined;
  const mine: [Client, string][] = [];
  const people = new Map<Client, { readonly id: string; readonly address: string }>();
  const as = (request: APIRequestContext, client: Client) => (method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: Json) => call(request, client, method, path, body);
  const settle = async (what: string, check: () => Promise<boolean>): Promise<void> => {
    expect(await until(check, (ok) => ok, 60_000), what).toBe(true);
  };
  const other = (): Client => need(member, 'MEMBER_TOKEN is required');

  test.beforeAll(async ({ request }) => {
    test.setTimeout(240_000);
    jobs = await scratchCollection(request, admin, [{ name: 'region', type: 'STRING' }], { canRead: true, canCreate: true });
    grant = await grantOwnedRecordAccess(as(request, admin), settle, true, jobs, { canRead: true, canCreate: true }, as(request, other()));
    const owned = await update(request, admin, `/api/collections/${jobs.id}`, 'collections', jobs.id, { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true });
    expect(owned.status, show(owned)).toBe(200);
    // Four of the administrator's, who sees all seven; three of the member's.
    for (const [client, count] of [[admin, 4], [other(), 3]] as const) {
      const me = resourceOf(await call(request, client, 'GET', '/api/me'));
      people.set(client, { id: me.id, address: String(me.attributes.email) });
      for (let n = 0; n < count; n += 1) {
        const row = await until(() => create(request, client, `/api/${jobs?.name}`, String(jobs?.name), { region: 'North' }), ({ status }) => status === 201, 60_000);
        expect(row.status, show(row)).toBe(201);
      }
    }
  });

  test.afterAll(async ({ request }) => {
    await removeTenantSetting(request, admin, DOMAINS);
    for (const [client, path] of mine.reverse()) await call(request, client, 'DELETE', path);
    if (grant !== undefined) await releaseOwnedRecordAccess(as(request, admin), settle, grant);
    await dropScratch(request, admin, jobs);
  });

  const who = (client: Client) => people.get(client) as { readonly id: string; readonly address: string };
  const named = (client: Client): Json => ({ kind: 'user', id: who(client).id });

  async function saved(request: APIRequestContext, client: Client, name: string): Promise<string> {
    const definition = { schemaVersion: 1, datasets: [{ key: 'jobs', title: 'Jobs', collection: jobs?.name, values: [{ key: 'n', fn: 'count', label: 'Jobs done' }] }] };
    const reply = await create(request, client, '/api/reports', 'reports', { displayName: `${prefix} ${name}`, definition });
    expect(reply.status, show(reply)).toBe(201);
    mine.push([client, `/api/reports/${resourceOf(reply).id}`]);
    return resourceOf(reply).id;
  }

  async function shared(request: APIRequestContext, report: string): Promise<string> {
    const reply = await create(request, admin, '/api/report-shares', 'report-shares', { access: 'open' }, {
      report: { data: { type: 'reports', id: report } }, user: { data: { type: 'users', id: who(other()).id } },
    });
    expect(reply.status, show(reply)).toBe(201);
    return resourceOf(reply).id;
  }

  async function scheduled(request: APIRequestContext, client: Client, report: string, attributes: Json): Promise<string> {
    const reply = await create(request, client, '/api/report-schedules', 'report-schedules', {
      cron: '0 3 29 2 *', timeZone: 'Europe/Berlin', channels: ['email'], summary: false, ...attributes,
    }, { report: { data: { type: 'reports', id: report } } });
    expect(reply.status, show(reply)).toBe(201);
    mine.push([client, `/api/report-schedules/${resourceOf(reply).id}`]);
    return resourceOf(reply).id;
  }

  /** Sends it now; what became of each message, once the run is over. */
  async function sent(request: APIRequestContext, client: Client, schedule: string): Promise<Resource[]> {
    const begun = await create(request, client, '/api/report-schedule-runs', 'report-schedule-runs', {}, { schedule: { data: { type: 'report-schedules', id: schedule } } });
    expect(begun.status, show(begun)).toBe(202);
    const { id } = resourceOf(begun);
    const over = await until(async () => resourceOf(await call(request, client, 'GET', `/api/report-schedule-runs/${id}`)), ({ attributes }) => attributes.status !== 'running', 60_000);
    expect(over.attributes.status, JSON.stringify(over.attributes)).toBe('done');
    return resourcesOf(await call(request, client, 'GET', `/api/report-deliveries?filter[run]=${id}`));
  }

  const holding = async (request: APIRequestContext, address: string, name: string): Promise<MailWithFiles[]> =>
    (await newestMailsTo(request, address)).filter(({ html }) => html.includes(`${prefix} ${name}`));
  const arrived = async (request: APIRequestContext, address: string, name: string): Promise<MailWithFiles> => {
    const mails = await until(() => holding(request, address, name), ({ length }) => length > 0, MAIL_TIMEOUT_MS);
    expect(mails, `one mail of ${name} to ${address}`).toHaveLength(1);
    return mails[0];
  };
  /** The link of a mail's one-click stop. */
  const stopOf = (mail: MailWithFiles): string => {
    expect(mail.headers['list-unsubscribe-post']).toEqual(['List-Unsubscribe=One-Click']);
    return /<([^>]+)>/.exec(mail.headers['list-unsubscribe']?.[0] ?? '')?.[1] ?? '';
  };
  const click = (request: APIRequestContext, link: string) =>
    request.post(link, { headers: { 'content-type': 'application/x-www-form-urlencoded' }, data: 'List-Unsubscribe=One-Click', failOnStatusCode: false });

  test('two people get their own figures; a report shared no longer sends nothing', async ({ request }) => {
    test.setTimeout(180_000);
    const report = await saved(request, admin, 'Both');
    const share = await shared(request, report);
    const schedule = { attach: [{ format: 'csv' }], recipients: [named(admin), named(other())] };
    const rows = await sent(request, admin, await scheduled(request, admin, report, schedule));
    expect(rows.map(({ attributes }) => attributes.status)).toEqual(['sent', 'handled']);
    for (const [client, count] of [[admin, '7'], [other(), '3']] as const) {
      const mail = await arrived(request, who(client).address, 'Both');
      // What a lock screen shows says nothing.
      expect(mail.subject).not.toContain(prefix);
      expect(mail.text.replace(/\s+/g, ' ')).toContain(`Jobs done: ${count}`);
      expect(mail.text).toContain(`/app/reports/${report}`);
      const csv = await attachmentOf(request, mail.id, mail.files[0]?.part ?? '');
      expect(csv.toString('utf8')).toContain(`"${count}"`);
    }
    // Nobody's log says what another person was sent.
    const logged = await call(request, admin, 'GET', '/api/notify/email-messages?page[size]=50&sort=-createdAt');
    expect(logged.status, show(logged)).toBe(200);
    expect(resourcesOf(logged).filter(({ attributes }) => attributes.recipient === who(other()).address && JSON.stringify(attributes).includes(prefix))).toEqual([]);

    expect((await call(request, admin, 'DELETE', `/api/report-shares/${share}`)).status).toBe(204);
    await sent(request, admin, await scheduled(request, admin, report, { recipients: [named(admin)], channels: ['in-app'] }));
    const refused = await create(request, admin, '/api/report-schedules', 'report-schedules', { cron: '0 3 29 2 *', timeZone: 'UTC', channels: ['email'], recipients: [named(other())] },
      { report: { data: { type: 'reports', id: report } } });
    expect(refused.status, show(refused)).toBe(409);
    expect(await holding(request, who(other()).address, 'Both')).toHaveLength(1);
  });

  test('an alert says what crossed the line, and only then is sent', async ({ request }) => {
    const report = await saved(request, admin, 'Alert');
    const line = (amount: string): Json => ({ condition: { dataset: 'jobs', value: 'n', of: 'total', is: 'above', amount, repeat: 'always' }, recipients: [named(admin)] });
    const quiet = await sent(request, admin, await scheduled(request, admin, report, line('100')));
    expect(quiet.map(({ attributes }) => [attributes.status, attributes.reason])).toEqual([['notSent', 'conditionNotMet']]);
    await sent(request, admin, await scheduled(request, admin, report, line('5')));
    const mail = await arrived(request, who(admin).address, 'Alert');
    expect(mail.text).toContain('Jobs done');
    expect(mail.text).toContain('5');
  });

  test('one click stops this schedule and no other mail', async ({ request }) => {
    test.setTimeout(180_000);
    const [first, second] = [await saved(request, admin, 'Stopped'), await saved(request, admin, 'Kept')];
    for (const report of [first, second]) await shared(request, report);
    const both = { recipients: [named(admin), named(other())] };
    await sent(request, admin, await scheduled(request, admin, first, both));
    const link = stopOf(await arrived(request, who(other()).address, 'Stopped'));
    expect(link).not.toContain(who(other()).address);
    const shown = await request.get(link);
    expect(shown.status()).toBe(200);
    expect((await call(request, other(), 'GET', '/api/report-subscriptions')).status).toBe(200);
    const states = async (): Promise<unknown[]> => resourcesOf(await call(request, other(), 'GET', '/api/report-subscriptions')).map(({ attributes }) => attributes.stopped);
    const before = (await states()).filter((stopped) => stopped === true).length;
    expect((await click(request, link)).status()).toBe(200);
    expect((await states()).filter((stopped) => stopped === true)).toHaveLength(before + 1);
    // Another schedule's message still arrives, and the address takes all other mail.
    await sent(request, admin, await scheduled(request, admin, second, both));
    await arrived(request, who(other()).address, 'Kept');
    const suppressed = await call(request, admin, 'GET', '/api/email-suppressions?page[size]=100');
    expect(suppressed.status, show(suppressed)).toBe(200);
    expect(JSON.stringify(suppressed.body)).not.toContain(who(other()).address);
  });

  test('a copy goes to an outside address, says whose it is, and can be stopped', async ({ request }) => {
    test.setTimeout(240_000);
    let moved: OwnProfile | undefined;
    const schedules: string[] = [];
    try {
      const allowed = await writeTenantSetting(request, admin, DOMAINS, ['example.com']);
      expect([200, 201], show(allowed)).toContain(allowed.status);
      moved = await onOwnProfile(as(request, admin), as(request, other()), settle, PERMISSIONS);
      const profile = resourceOf(await call(request, admin, 'GET', `/api/users/${who(other()).id}`)).relationships as Record<string, { data: Json }>;
      const access = await create(request, admin, '/api/profile-object-permissions', 'profile-object-permissions', { canRead: true }, {
        profileId: { data: profile.profileId.data }, collectionId: { data: { type: 'collections', id: jobs?.id } },
      });
      expect(access.status, show(access)).toBe(201);
      const report = await saved(request, other(), 'Copied');
      const address = freshRecipient();
      const copy = { data: 'copy', confirmed: true, attach: [{ format: 'pdf' }], recipients: [{ kind: 'address', address }, named(admin)] };
      await settle('a copy may be scheduled', async () => {
        const reply = await create(request, other(), '/api/report-schedules', 'report-schedules', { cron: '0 3 29 2 *', timeZone: 'UTC', channels: ['email'], summary: false, ...copy },
          { report: { data: { type: 'reports', id: report } } });
        if (reply.status === 201) schedules.push(resourceOf(reply).id);
        else expect([400, 403], show(reply)).toContain(reply.status);
        return reply.status === 201;
      });
      mine.push([other(), `/api/report-schedules/${schedules[0]}`]);
      await sent(request, other(), schedules[0]);
      const mail = await arrived(request, address, 'Copied');
      // The member's three, and a file, and no way into the workspace.
      expect(mail.to).toEqual([address]);
      expect(mail.text.replace(/\s+/g, ' ')).toContain('Jobs done: 3');
      expect(mail.files.map(({ type }) => type)).toEqual(['application/pdf']);
      expect(mail.text).not.toContain('/app/reports/');
      // The administrator, who sees seven, gets the same three in a mail of their own.
      const inside = await arrived(request, who(admin).address, 'Copied');
      expect(inside.text.replace(/\s+/g, ' ')).toContain('Jobs done: 3');
      expect(`${inside.html}${inside.text}`).not.toContain(address);

      expect((await click(request, stopOf(mail))).status()).toBe(200);
      const after = await call(request, other(), 'GET', `/api/report-schedules/${schedules[0]}`);
      const told = (resourceOf(after).attributes.recipients as Json[]).find(({ kind }) => kind === 'address');
      expect(told?.stopped, show(after)).toBe(true);
    } finally {
      if (schedules[0] !== undefined) await call(request, other(), 'DELETE', `/api/report-schedules/${schedules[0]}`);
      await moved?.back();
    }
  });
});
