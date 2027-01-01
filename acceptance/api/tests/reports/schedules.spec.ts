/**
 * P11.06 — a report on a schedule (kn-dev spec specs/p11/06-delivery.md §6: R1, R2, R3, R6, R7, R13,
 * R28, R29, R32). What the clock, a budget and a failure do are kn-core's own tests; what arrives is
 * acceptance/automation's `report-delivery.spec.ts`.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_jobs` region STRING, days INTEGER: two north (1, 2
 * days), one south (3 days).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../../support/owned-record-access';
import { eventually } from '../../support/collections';
import { call, createNamedCollection, createRecord, deleteCollection, errorsOf, gateOnRecordSlices, memberA, resourceOf, resourcesOf, show, tenantA, uniqueName, type Client, type UserCollection } from '../../support/records';
import { remember, setTenantSetting } from '../../support/report-ai';
import { deliveriesOf, onProfile, overRun, patchSchedule, postSchedule, postScheduleRun, readSchedule, removeSchedules, scheduled, SCHEDULES, sentNow } from '../../support/report-schedules';
import { definitionOf, type Json } from '../../support/reports';
import { codeOf, removeReports, saveReport, share } from '../../support/saved-reports';
import { forSlice, sliceBuilt } from '../../support/slices';
import { identityOf, need, WAITS } from '../../support/tenancy';

const MOST = 'reports.schedules.max-per-user';
const PEOPLE = 'reports.schedules.max-recipients';
const TESTS = 'reports.schedules.max-tests-per-hour';

test.describe('P11.06 report schedules', forSlice('p11/06'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1106s');
  const jobs = `${p}_jobs`;
  let collection: UserCollection | undefined;
  let grant: Awaited<ReturnType<typeof grantOwnedRecordAccess>> | undefined;
  let restore: (request: APIRequestContext) => Promise<void> = async () => undefined;

  const transport = (request: APIRequestContext, client: Client): FixtureCall => (method, path, body) =>
    call(request, client, method, path, body === undefined ? {} : { body });
  const other = (): Client => need(memberA, WAITS.member);
  const userOf = async (request: APIRequestContext, client: Client): Promise<string> => String((await identityOf(request, client)).userId);
  const byRegion: Json = {
    key: 'regions', title: 'Regions', collection: jobs, rows: [{ key: 'region', field: 'region' }],
    values: [{ key: 'days', fn: 'sum', field: 'days', label: 'Days' }], totals: ['rows'],
  };
  const condition = (amount: string): Json => ({ dataset: 'regions', value: 'days', of: 'total', is: 'above', amount, repeat: 'always' });

  async function report(request: APIRequestContext, name: string, client: Client = tenantA): Promise<string> {
    return (await saveReport(request, client, `${p} ${name}`, definitionOf([byRegion]))).id;
  }

  async function shared(request: APIRequestContext, id: string): Promise<string> {
    await share(request, tenantA, id, { user: ['users', await userOf(request, other())] });
    return id;
  }

  test.beforeAll(async ({ request }) => {
    test.setTimeout(180_000);
    collection = await createNamedCollection(request, tenantA, jobs, [{ name: 'region', type: 'STRING' }, { name: 'days', type: 'INTEGER' }], true, { canRead: true });
    for (const [region, days] of [['North', 1], ['North', 2], ['South', 3]] as const) await createRecord(request, tenantA, jobs, { region, days });
    if (memberA !== null) {
      grant = await grantOwnedRecordAccess(transport(request, tenantA), eventually, sliceBuilt('p2/14'), collection, { canRead: true }, transport(request, memberA));
    }
    restore = await remember(request, tenantA, [MOST, PEOPLE, TESTS]);
    await removeSchedules(request, tenantA);
  });

  test.afterAll(async ({ request }) => {
    await restore(request);
    await removeSchedules(request, tenantA);
    if (memberA !== null) await removeSchedules(request, memberA);
    await removeReports(request, memberA === null ? [tenantA] : [tenantA, memberA], p);
    if (grant !== undefined) await releaseOwnedRecordAccess(transport(request, tenantA), eventually, grant);
    if (collection !== undefined) await deleteCollection(request, tenantA, collection);
  });

  test('schema, mine only, an administrator gets 404, naming others needs SHARE_REPORTS', async ({ request }) => {
    const member = other();
    const own = await report(request, 'Mine', member);
    const made = await postSchedule(request, member, own, { name: `${p} for the board`, cron: '0 8 * * 1', attach: [{ format: 'pdf' }] });
    expect(made.status, show(made)).toBe(201);
    const schedule = resourceOf(made);
    expect(made.headers.location).toContain(`${SCHEDULES}/${schedule.id}`);
    expect(schedule.attributes).toMatchObject({ cron: '0 8 * * 1', timeZone: 'Europe/Berlin', data: 'own', active: true, pausedReason: null, attach: [{ format: 'pdf' }] });
    expect(schedule.attributes.nextRunAt).toMatch(/^\d{4}-/);
    expect(JSON.stringify(schedule.attributes.recipients)).toContain(await userOf(request, member));

    // Nobody else's, an administrator's neither; and it is in no list of theirs.
    for (const reply of [
      await readSchedule(request, tenantA, schedule.id),
      await patchSchedule(request, tenantA, schedule.id, { active: false }),
      await call(request, tenantA, 'DELETE', `${SCHEDULES}/${schedule.id}`),
      await postScheduleRun(request, tenantA, ['schedule', schedule.id]),
    ]) expect(reply.status, show(reply)).toBe(404);
    expect(resourcesOf(await call(request, tenantA, 'GET', `${SCHEDULES}?page[size]=100`)).map(({ id }) => id)).not.toContain(schedule.id);
    // What an administrator sees of it: that it is there, and not what its owner calls it.
    const registered = await call(request, tenantA, 'GET', '/api/admin/report-schedule-registrations?page[size]=100');
    expect(registered.status, show(registered)).toBe(200);
    expect(JSON.stringify(registered.body)).toContain(schedule.id);
    expect(JSON.stringify(registered.body)).not.toContain('for the board');

    for (const [attributes, pointer] of [
      [{ cron: 'every monday' }, '/data/attributes/cron'], [{ timeZone: 'Mars/Base' }, '/data/attributes/timeZone'],
      [{ channels: [] }, '/data/attributes/channels'], [{ ownerId: 'x' }, '/data/attributes/ownerId'],
      [{ condition: { ...condition('1'), value: 'nothing' } }, '/data/attributes/condition'],
    ] as const) {
      const refused = await postSchedule(request, member, own, attributes as Json);
      expect(refused.status, `${pointer}: ${show(refused)}`).toBe(400);
      expect(JSON.stringify(errorsOf(refused))).toContain(pointer);
    }

    const everyone = { recipients: [{ kind: 'user', id: await userOf(request, tenantA) }] };
    const moved = await onProfile(request, member, ['API_ACCESS', 'CREATE_REPORTS']);
    try {
      const refused = await postSchedule(request, member, own, everyone);
      expect([refused.status, JSON.stringify(refused.body).includes('SHARE_REPORTS')], show(refused)).toEqual([403, true]);
      // To themselves alone it is theirs to send.
      await scheduled(request, member, own);
    } finally {
      await moved.back();
    }
    expect((await call(request, member, 'DELETE', `${SCHEDULES}/${schedule.id}`)).status).toBe(204);
    expect((await readSchedule(request, member, schedule.id)).status).toBe(404);
  });

  test('someone who cannot open the report is not added', async ({ request }) => {
    const id = await report(request, 'Closed');
    const named = { recipients: [{ kind: 'user', id: await userOf(request, other()) }] };
    const refused = await postSchedule(request, tenantA, id, named);
    expect([refused.status, codeOf(refused)], show(refused)).toEqual([409, 'REPORT_RECIPIENT_CANNOT_OPEN']);
    expect(JSON.stringify(refused.body)).toContain(named.recipients[0].id);
    await shared(request, id);
    await scheduled(request, tenantA, id, named);
  });

  test('too often is refused', async ({ request }) => {
    const id = await report(request, 'Often');
    const refused = await postSchedule(request, tenantA, id, { cron: '*/5 * * * *' });
    expect([refused.status, codeOf(refused)], show(refused)).toEqual([400, 'reportScheduleTooOften']);
    expect(JSON.stringify(errorsOf(refused))).toContain('/data/attributes/cron');
    const fits = await scheduled(request, tenantA, id, { cron: '*/15 * * * *', active: false });
    const changed = await patchSchedule(request, tenantA, fits.id, { cron: '0,1 8 * * *' });
    expect([changed.status, codeOf(changed)], show(changed)).toEqual([400, 'reportScheduleTooOften']);
    // Send now keeps the same distance.
    const now = await scheduled(request, tenantA, id);
    expect((await sentNow(request, tenantA, now.id)).attributes).toMatchObject({ status: 'done', test: false });
    const again = await postScheduleRun(request, tenantA, ['schedule', now.id]);
    expect([again.status, codeOf(again)], show(again)).toEqual([429, 'REPORT_SCHEDULE_TOO_SOON']);
    expect(Number(again.headers['retry-after'])).toBeGreaterThan(0);
  });

  test("another person's own figures read the same whether the line was crossed or not", async ({ request }) => {
    test.setTimeout(180_000);
    const id = await shared(request, await report(request, 'Quiet'));
    const recipients = [{ kind: 'user', id: await userOf(request, tenantA) }, { kind: 'user', id: await userOf(request, other()) }];
    const seen: Json[] = [];
    // The sum is 6: once crossed, once not.
    for (const amount of ['5', '1000']) {
      const schedule = await scheduled(request, tenantA, id, { condition: condition(amount), recipients, channels: ['in-app'] });
      const run = await sentNow(request, tenantA, schedule.id);
      const rows = await deliveriesOf(request, tenantA, run.id);
      expect(rows).toHaveLength(2);
      const mine = rows.find((row) => row.status !== 'handled');
      expect([mine?.status, mine?.reason]).toEqual(amount === '5' ? ['sent', null] : ['notSent', 'conditionNotMet']);
      seen.push(rows.find((row) => row.status === 'handled') ?? {});
      const { slot: _slot, ...attributes } = run.attributes;
      expect(JSON.stringify(attributes), 'no count of what was sent').not.toMatch(/"sent"|"notSent"|"failed"/);
    }
    expect(seen[0]).toMatchObject({ status: 'handled', reason: null, channels: [] });
    expect(seen[1]).toEqual(seen[0]);
  });

  test('a test goes to the caller alone and says so', async ({ request }) => {
    const id = await shared(request, await report(request, 'Tried'));
    const reply = await postScheduleRun(request, other(), ['report', id], { channels: ['in-app'], condition: condition('1000') });
    expect(reply.status, show(reply)).toBe(202);
    const run = await overRun(request, other(), resourceOf(reply).id);
    expect(run.attributes).toMatchObject({ test: true, status: 'done', recipients: 1 });
    // The line is not crossed, and a test is sent all the same.
    expect((await deliveriesOf(request, other(), run.id)).map(({ status }) => status)).toEqual(['sent']);
    const withOthers = await postScheduleRun(request, tenantA, ['report', id], { recipients: [] });
    expect(withOthers.status, show(withOthers)).toBe(400);
  });

  test('the limits', async ({ request }) => {
    test.setTimeout(180_000);
    await removeSchedules(request, tenantA);
    const id = await shared(request, await report(request, 'Limits'));
    const two = { recipients: [{ kind: 'user', id: await userOf(request, tenantA) }, { kind: 'user', id: await userOf(request, other()) }], channels: ['in-app'] };
    const crowd = await scheduled(request, tenantA, id, two);
    await setTenantSetting(request, tenantA, PEOPLE, 1);
    await setTenantSetting(request, tenantA, TESTS, 1);
    await setTenantSetting(request, tenantA, MOST, 1);
    try {
      let refused = await postSchedule(request, tenantA, id);
      await eventually('the limit holds', async () => {
        if (refused.status === 201) {
          await call(request, tenantA, 'DELETE', `${SCHEDULES}/${resourceOf(refused).id}`);
          refused = await postSchedule(request, tenantA, id);
        }
        return refused.status !== 201;
      });
      expect([refused.status, codeOf(refused)], show(refused)).toEqual([409, 'QUOTA_EXCEEDED']);

      // Too many people: it fails and says so, and nobody gets it.
      const run = await sentNow(request, tenantA, crowd.id);
      expect(run.attributes).toMatchObject({ status: 'failed', reason: 'tooManyRecipients' });
      expect(await deliveriesOf(request, tenantA, run.id)).toEqual([]);

      const first = await postScheduleRun(request, tenantA, ['report', id], { channels: ['in-app'] });
      expect(first.status, show(first)).toBe(202);
      await overRun(request, tenantA, resourceOf(first).id);
      const second = await postScheduleRun(request, tenantA, ['report', id], { channels: ['in-app'] });
      expect([second.status, codeOf(second)], show(second)).toEqual([429, 'REPORT_TEST_LIMIT']);
    } finally {
      for (const key of [MOST, PEOPLE, TESTS]) await setTenantSetting(request, tenantA, key, undefined);
    }
  });
});
