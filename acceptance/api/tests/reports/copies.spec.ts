/**
 * P11.06 — a copy of one's own figures for others (kn-dev spec specs/p11/06-delivery.md §6, R21–R25).
 * What is in the mails is acceptance/automation's `report-delivery.spec.ts`.
 *
 * The member owns the report and the copies. They are moved to a profile of this file's own, since no
 * seeded one holds `SEND_REPORT_COPIES` (R21), and back at the end.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, memberA, resourceOf, show, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { remember, setTenantSetting } from '../../support/report-ai';
import { COPIES, deliveriesOf, onProfile, patchSchedule, postSchedule, postScheduleRun, readSchedule, removeSchedules, scheduled, sentNow } from '../../support/report-schedules';
import { definitionOf, type Json } from '../../support/reports';
import { codeOf, patchReport, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

const DOMAINS = 'reports.copies.allowed-domains';
const PERMISSIONS = ['API_ACCESS', 'CREATE_REPORTS', 'SHARE_REPORTS', 'EXPORT_REPORTS', COPIES] as const;

test.describe('P11.06 copies of a report', forSlice('p11/06'), () => {
  gateOnRecordSlices();
  test.skip(memberA === null, WAITS.member);

  const p = uniqueName('acc_p1106c');
  const jobs = `${p}_jobs`;
  let collection: UserCollection | undefined;
  // `moved` outlives the hook that makes it, and a hook's own `request` does not.
  let context: APIRequestContext | undefined;
  let moved: Awaited<ReturnType<typeof onProfile>> | undefined;
  let grant: Awaited<ReturnType<typeof grantOwnedRecordAccess>> | undefined;
  let restore: (request: APIRequestContext) => Promise<void> = async () => undefined;

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const owner = (): Client => need(memberA, WAITS.member);
  const byRegion = (key: string): Json => ({
    key, title: 'Regions', collection: jobs, rows: [{ key: 'region', field: 'region' }], values: [{ key: 'days', fn: 'sum', field: 'days' }],
  });

  async function report(request: APIRequestContext, name: string): Promise<string> {
    return (await saveReport(request, owner(), `${p} ${name}`, definitionOf([byRegion('regions')]))).id;
  }

  /** A confirmed copy for the administrator, who was given no share. */
  async function copy(request: APIRequestContext, extra: Json = {}): Promise<Json> {
    const { userId } = await identityOf(request, tenantA);
    return { data: 'copy', confirmed: true, recipients: [{ kind: 'user', id: userId }], channels: ['email'], ...extra };
  }

  test.beforeAll(async ({ request, playwright }) => {
    test.setTimeout(240_000);
    if (memberA === null) return;
    context = await playwright.request.newContext();
    collection = await createNamedCollection(request, tenantA, jobs, [{ name: 'region', type: 'STRING' }, { name: 'days', type: 'INTEGER' }], true, { canRead: true });
    for (const [region, days] of [['North', 1], ['South', 3]] as const) await createRecord(request, tenantA, jobs, { region, days });
    moved = await onProfile(context, memberA, PERMISSIONS);
    grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), collection, { canRead: true }, transport(request, memberA));
    restore = await remember(request, tenantA, [DOMAINS]);
  });

  test.afterAll(async ({ request }) => {
    if (memberA === null) return;
    await restore(request);
    await removeSchedules(request, memberA);
    await removeReports(request, [memberA], p);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (moved !== undefined) await moved.back();
    if (collection !== undefined) await deleteCollection(request, tenantA, collection);
    await context?.dispose();
  });

  test('needs the permission, on save and at the run; says whose it is', async ({ request }) => {
    test.setTimeout(180_000);
    const id = await report(request, 'Allowed');
    const asked = await copy(request);
    await moved?.take(COPIES);
    const refused = await postSchedule(request, owner(), id, asked);
    expect([refused.status, JSON.stringify(refused.body).includes(COPIES)], show(refused)).toEqual([403, true]);
    await moved?.grant(COPIES);
    const { confirmed: _confirmed, ...unread } = asked;
    const unconfirmed = await postSchedule(request, owner(), id, unread);
    expect([unconfirmed.status, codeOf(unconfirmed)], show(unconfirmed)).toEqual([409, 'REPORT_COPY_UNCONFIRMED']);

    const schedule = await scheduled(request, owner(), id, asked);
    expect(schedule.attributes.data).toBe('copy');
    const run = await sentNow(request, owner(), schedule.id);
    expect(run.attributes).toMatchObject({ status: 'done', recipients: 1 });
    // A copy is told in full: the figures are the owner's own.
    await eventually('it was sent', async () => (await deliveriesOf(request, owner(), run.id))[0]?.status === 'sent');

    const later = await scheduled(request, owner(), id, asked);
    await moved?.take(COPIES);
    try {
      const stopped = await sentNow(request, owner(), later.id);
      expect(stopped.attributes.status, JSON.stringify(stopped.attributes)).toBe('skipped');
      expect(await deliveriesOf(request, owner(), stopped.id)).toEqual([]);
      const paused = resourceOf(await readSchedule(request, owner(), later.id));
      expect(paused.attributes).toMatchObject({ active: false, pausedReason: 'noPermission' });
    } finally {
      await moved?.grant(COPIES);
    }
  });

  test("an editor's change stops the copy until the owner confirms", async ({ request }) => {
    test.setTimeout(180_000);
    const id = await report(request, 'Edited');
    await share(request, owner(), id, { user: ['users', String((await identityOf(request, tenantA)).userId)] }, { access: 'edit' });
    const schedule = await scheduled(request, owner(), id, await copy(request));
    const changed = await patchReport(request, tenantA, id, { definition: definitionOf([byRegion('regions'), byRegion('more')]) });
    expect(changed.status, show(changed)).toBe(200);
    const run = await sentNow(request, owner(), schedule.id);
    expect(run.attributes).toMatchObject({ status: 'skipped', reason: 'reportChanged' });
    expect(await deliveriesOf(request, owner(), run.id)).toEqual([]);
    expect(resourceOf(await readSchedule(request, owner(), schedule.id)).attributes.pausedReason).toBe('copyChanged');

    const unread = await patchSchedule(request, owner(), schedule.id, { active: true });
    expect([unread.status, codeOf(unread)], show(unread)).toEqual([409, 'REPORT_COPY_UNCONFIRMED']);
    const now = await postScheduleRun(request, owner(), ['schedule', schedule.id]);
    expect(codeOf(now), show(now)).toBe('REPORT_COPY_UNCONFIRMED');
    const confirmed = await patchSchedule(request, owner(), schedule.id, { active: true, confirmed: true });
    expect(confirmed.status, show(confirmed)).toBe(200);
    expect(resourceOf(confirmed).attributes).toMatchObject({ active: true, pausedReason: null });
  });

  test('an administrator stops it, cannot start it', async ({ request }) => {
    const id = await report(request, 'Stopped');
    const schedule = await scheduled(request, owner(), id, await copy(request));
    const stop = (attributes: Json) => call(request, tenantA, 'PATCH', `/api/admin/report-schedule-registrations/${schedule.id}`, {
      body: { data: { type: 'report-schedule-registrations', id: schedule.id, attributes } },
    });
    const started = await stop({ cron: '0 8 * * *' });
    expect(started.status, show(started)).toBe(400);
    const stopped = await stop({ active: false });
    expect(stopped.status, show(stopped)).toBe(200);
    expect(resourceOf(await readSchedule(request, owner(), schedule.id)).attributes).toMatchObject({ active: false, pausedReason: 'stoppedByAdmin' });
    for (const reply of [
      await patchSchedule(request, owner(), schedule.id, { active: true, confirmed: true }),
      await postScheduleRun(request, owner(), ['schedule', schedule.id]),
    ]) expect([reply.status, codeOf(reply)], show(reply)).toEqual([409, 'REPORT_SCHEDULE_STOPPED']);
  });

  test('no domain, a listed one, a subdomain, one taken off', async ({ request }) => {
    test.setTimeout(180_000);
    const id = await report(request, 'Outside');
    const address = `${p.replaceAll('_', '-')}@example.com`;
    const outside = await copy(request, { recipients: [{ kind: 'address', address }] });
    const none = await postSchedule(request, owner(), id, outside);
    expect([none.status, codeOf(none)], show(none)).toEqual([400, 'reportCopyDomain']);
    expect(JSON.stringify(errorsOf(none))).toContain('/data/attributes/recipients/0/address');
    await setTenantSetting(request, tenantA, DOMAINS, ['example.com']);
    let made = await postSchedule(request, owner(), id, outside);
    await eventually('the domain is allowed', async () => {
      if (made.status === 400) made = await postSchedule(request, owner(), id, outside);
      return made.status === 201;
    });
    for (const elsewhere of ['x@mail.example.com', 'x@example.org']) {
      const refused = await postSchedule(request, owner(), id, { ...outside, recipients: [{ kind: 'address', address: elsewhere }] });
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([400, 'reportCopyDomain']);
    }
    const own = await postSchedule(request, owner(), id, { recipients: [{ kind: 'address', address }] });
    expect(own.status, 'own figures go to nobody outside').toBe(400);

    await setTenantSetting(request, tenantA, DOMAINS, []);
    await eventually('the domain is off', async () => codeOf(await postSchedule(request, owner(), id, outside)) === 'reportCopyDomain');
    const run = await sentNow(request, owner(), resourceOf(made).id);
    const rows = await deliveriesOf(request, owner(), run.id);
    expect(rows.map(({ status }) => status)).not.toContain('sent');
    expect(JSON.stringify(rows)).not.toContain(address);
  });
});
