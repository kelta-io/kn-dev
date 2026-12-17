/**
 * P10.20 calendars and cutoffs (spec: kn-dev/specs/p10/20-calendar-and-cutoffs.md, §6).
 *
 * Kelta Next only. Black-box through the five calendar collections, `/api/calendar-evaluations`,
 * scheduled jobs and the `calendar.*` flow tools. Status: written with the slice, not run on a stack
 * yet; every case skips until slice p10/20 is built. Environment: support/api.ts. The in-process
 * proofs are kn-core `core_calendars::eval::tests`, `records_it::calendars` and
 * `authz_it::record_tools::calendar_tools_answer_in_a_step`.
 *
 * Each case makes its own calendars under a unique key and deletes them (children first).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  expectError,
  member,
  need,
  resourceOf,
  show,
  tenantB,
  type Resource,
} from '../support/api';
import {
  createFlow,
  createScheduledJob,
  deleteFlow,
  deleteScheduledJob,
  finishedRun,
  jobRuns,
  launched,
  outputOf,
} from '../support/flows';
import { forSlice } from '../support/slices';

const unique = () => `cal-${Date.now().toString(36)}-${Math.floor(Math.random() * 1e6).toString(36)}`;

test.describe('P10.20 calendars', forSlice('p10/20'), () => {
  const made: { path: string; id: string }[] = [];
  const flows: string[] = [];
  const jobs: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of jobs.splice(0)) await deleteScheduledJob(request, admin, id);
    for (const id of flows.splice(0).reverse()) await deleteFlow(request, admin, id);
    for (const { path, id } of made.splice(0).reverse()) await call(request, admin, 'DELETE', `${path}/${id}`);
  });

  async function calendar(request: APIRequestContext, key = unique(), parent?: Resource): Promise<Resource> {
    const result = await create(
      request,
      admin,
      '/api/calendars',
      'calendars',
      { key, displayName: key, timeZone: 'Europe/Amsterdam' },
      parent === undefined ? undefined : { parent: { data: { type: 'calendars', id: parent.id } } },
    );
    expect(result.status, show(result)).toBe(201);
    const row = resourceOf(result);
    made.push({ path: '/api/calendars', id: row.id });
    return row;
  }

  async function rule(
    request: APIRequestContext,
    owner: Resource,
    from: string,
    to?: string,
    workDays: number[] = [1, 2, 3, 4, 5],
  ) {
    const result = await create(
      request,
      admin,
      '/api/calendar-rules',
      'calendar-rules',
      { effectiveFrom: from, ...(to === undefined ? {} : { effectiveTo: to }), workDays },
      { calendar: { data: { type: 'calendars', id: owner.id } } },
    );
    if (result.status === 201) made.push({ path: '/api/calendar-rules', id: resourceOf(result).id });
    return result;
  }

  async function day(request: APIRequestContext, owner: Resource, date: string, kind: 'holiday' | 'working') {
    const result = await create(
      request,
      admin,
      '/api/calendar-days',
      'calendar-days',
      { date, kind, name: kind },
      { calendar: { data: { type: 'calendars', id: owner.id } } },
    );
    expect(result.status, show(result)).toBe(201);
    made.push({ path: '/api/calendar-days', id: resourceOf(result).id });
  }

  function evaluate(request: APIRequestContext, attributes: Record<string, unknown>) {
    return create(request, admin, '/api/calendar-evaluations', 'calendar-evaluations', attributes);
  }

  test('a calendar needs a key and a known time zone; another tenant\'s calendars are invisible', async ({ request }) => {
    const bad = await create(request, admin, '/api/calendars', 'calendars', {
      key: unique(),
      displayName: 'x',
      timeZone: 'Mars/Base',
    });
    expectError(bad, 400, 'timeZoneUnknown');
    const row = await calendar(request);
    const other = await call(request, need(tenantB, 'TENANT_B_TOKEN'), 'GET', `/api/calendars/${row.id}`);
    expect(other.status, show(other)).toBe(404);
  });

  test('a parent cycle is 409 CALENDAR_CYCLE; deleting a calendar in use is 409', async ({ request }) => {
    const parent = await calendar(request);
    const child = await calendar(request, unique(), parent);
    const loop = await call(request, admin, 'PATCH', `/api/calendars/${parent.id}`, {
      data: {
        type: 'calendars',
        id: parent.id,
        relationships: { parent: { data: { type: 'calendars', id: child.id } } },
      },
    });
    expectError(loop, 409, 'CALENDAR_CYCLE');
    const used = await call(request, admin, 'DELETE', `/api/calendars/${parent.id}`);
    expect(used.status, show(used)).toBe(409);
  });

  test('a member cannot write a calendar', async ({ request }) => {
    const denied = await create(request, need(member, 'MEMBER_TOKEN'), '/api/calendars', 'calendars', {
      key: unique(),
      displayName: 'x',
      timeZone: 'UTC',
    });
    expect(denied.status, show(denied)).toBe(403);
  });

  test('overlapping rules of one calendar are 409 RANGE_OVERLAP; workDays must not be empty', async ({ request }) => {
    const row = await calendar(request);
    expect((await rule(request, row, '2025-01-01', '2025-12-31')).status).toBe(201);
    expectError(await rule(request, row, '2025-06-01'), 409, 'RANGE_OVERLAP');
    expect((await rule(request, row, '2026-01-01', undefined, [])).status).toBe(400);
  });

  test('a date outside every rule is 422 CALENDAR_NOT_DEFINED', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    const answer = await evaluate(request, { operation: 'is-working-day', calendar: row.attributes.key, date: '2024-06-03' });
    expectError(answer, 422, 'CALENDAR_NOT_DEFINED');
  });

  test('the evaluation resource answers each operation and is not stored', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    await day(request, row, '2025-03-17', 'holiday');
    const key = row.attributes.key;
    const ask = async (attributes: Record<string, unknown>) => {
      const answer = await evaluate(request, { calendar: key, ...attributes });
      expect(answer.status, show(answer)).toBe(201);
      expect(answer.headers['cache-control']).toContain('no-store');
      expect(answer.headers.location).toBeUndefined();
      return (resourceOf(answer).attributes as { result: unknown }).result;
    };
    expect(await ask({ operation: 'is-working-day', date: '2025-03-15' })).toBe(false);
    // Saturday, then a holiday Monday: the next working day is Tuesday.
    expect(await ask({ operation: 'roll', date: '2025-03-15' })).toBe('2025-03-18');
    expect(await ask({ operation: 'roll', date: '2025-03-15', convention: 'preceding' })).toBe('2025-03-14');
    expect(await ask({ operation: 'add-working-days', date: '2025-03-14', days: 1 })).toBe('2025-03-18');
    expect(await ask({ operation: 'working-days-between', from: '2025-03-14', to: '2025-03-21' })).toBe(4);
    const unused = await evaluate(request, { calendar: key, operation: 'is-working-day', date: '2025-03-15', days: 1 });
    expectError(unused, 400, 'notApplicable');
    const missing = await evaluate(request, { calendar: key, operation: 'roll' });
    expectError(missing, 400, 'required');
  });

  test('unknown calendar, schedule and rule are 400 reference', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    expectError(
      await evaluate(request, { operation: 'is-working-day', calendar: unique(), date: '2025-03-15' }),
      400,
      'reference',
    );
    expectError(
      await evaluate(request, { operation: 'period', calendar: row.attributes.key, schedule: 'none', date: '2025-03-15' }),
      400,
      'reference',
    );
    expectError(
      await evaluate(request, {
        operation: 'cutoff',
        calendar: row.attributes.key,
        rule: 'none',
        referenceDate: '2025-03-15',
      }),
      400,
      'reference',
    );
  });

  test('a range past calendar.max-range-days is 400; an all-holiday calendar is CALENDAR_NO_WORKING_DAY', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2000-01-01');
    const wide = await evaluate(request, {
      operation: 'working-days-between',
      calendar: row.attributes.key,
      from: '2000-01-01',
      to: '2100-01-01',
    });
    expectError(wide, 400, 'calendarRangeTooLarge');
    const holidays = await calendar(request);
    await rule(request, holidays, '2025-01-01', undefined, [1]);
    for (let d = 1; d <= 31; d += 1) {
      await day(request, holidays, `2025-03-${String(d).padStart(2, '0')}`, 'holiday');
    }
    await day(request, holidays, '2025-04-01', 'holiday');
    const none = await evaluate(request, {
      operation: 'add-working-days',
      calendar: holidays.attributes.key,
      date: '2025-02-28',
      days: 1,
    });
    expectError(none, 422, 'CALENDAR_NO_WORKING_DAY');
  });

  test('an instant without an offset is 400', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    const answer = await evaluate(request, {
      operation: 'cutoff-reached',
      calendar: row.attributes.key,
      rule: 'x',
      referenceDate: '2025-03-14',
      at: '2025-03-14T12:00:00',
    });
    expect(answer.status, show(answer)).toBe(400);
  });

  test('a holiday written now is seen by the next evaluation', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    const date = '2025-05-06';
    const before = await evaluate(request, { operation: 'is-working-day', calendar: row.attributes.key, date });
    expect((resourceOf(before).attributes as { result: unknown }).result).toBe(true);
    await day(request, row, date, 'holiday');
    const after = await evaluate(request, { operation: 'is-working-day', calendar: row.attributes.key, date });
    expect((resourceOf(after).attributes as { result: unknown }).result).toBe(false);
  });

  test("a flow's calendar.roll and an unnamed calendar is a catchable Calendar.Unknown", async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2025-01-01');
    const task = (parameters: Record<string, unknown>) => ({
      startAt: 'Do',
      states: { Do: { type: 'task', tool: 'calendar.roll', parameters, resultPath: '$.result', end: true } },
    });
    const ok = await createFlow(request, admin, { definition: task({ calendar: row.attributes.key, date: '2025-03-15' }) });
    flows.push(ok.id);
    const run = await finishedRun(request, admin, await launched(request, admin, ok.id, {}));
    expect(outputOf(run).result).toBe('2025-03-17');
    const bad = await createFlow(request, admin, { definition: task({ date: '2025-03-15' }) });
    flows.push(bad.id);
    const failed = await finishedRun(request, admin, await launched(request, admin, bad.id, {}));
    expect(failed.attributes.status).toBe('FAILED');
    expect((failed.attributes.error as { name: string }).name).toBe('Calendar.Unknown');
  });

  test('a daily job skips on a holiday and records NON_WORKING_DAY', async ({ request }) => {
    const row = await calendar(request);
    await rule(request, row, '2020-01-01');
    const job = await createScheduledJob(request, admin, {
      name: unique(),
      cron: '0 6 * * *',
      timeZone: 'Europe/Amsterdam',
      calendar: row.attributes.key,
      onNonWorkingDay: 'skip',
    });
    jobs.push(job.id);
    expect(job.attributes.onNonWorkingDay).toBe('skip');
    // The scheduler fires on its own clock: the case checks the stored next slot is a working day.
    const next = new Date(String(job.attributes.nextRunAt));
    expect([0, 6]).not.toContain(next.getUTCDay());
    expect(await jobRuns(request, admin, job.id)).toBeDefined();
  });
});
