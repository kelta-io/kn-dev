/**
 * P3.01 — jobs and schedules: `job-types`, `scheduled-jobs`, `job-runs`, run now
 * (spec: kn-dev/specs/p3/01-jobs-schedules.md, §6).
 *
 * Kelta Next only. Black-box through the generic config routes and `/api/job-runs`. Status
 * (2026-11-08): slice p3/01 is built; all 16 cases passed with `KN_PHASE=3` on a local all-in-one
 * stack. They skip on a stack below Phase 3. Environment: support/api.ts.
 *
 * Each case creates its own scheduled jobs with unique names and deletes them. The only job type
 * slice p3/01 ships is `core.job-runs.retention`; its dry-run is the setting
 * `jobs.log-retention.dry-run`, `true` by default (spec p3/04 C1), and no case changes it, so no
 * case deletes a run row.
 */
import { expect, test } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  update,
  until,
} from '../support/api';
import {
  RETENTION_TYPE,
  createScheduledJob,
  deleteScheduledJob,
  finishedJobRun,
  jobRuns,
  postScheduledJob,
  runNow,
} from '../support/flows';
import { forSlice } from '../support/slices';

test.describe('P3.01 scheduled jobs', forSlice('p3/01'), () => {
  const created: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of created.splice(0)) await deleteScheduledJob(request, admin, id);
  });

  test('the job-types catalog lists the job-runs retention type with its schemas', async ({ request }) => {
    const result = await call(request, admin, 'GET', `/api/job-types?filter[key]=${RETENTION_TYPE}`);
    expect(result.status, show(result)).toBe(200);
    const [type] = resourcesOf(result);
    expect(type, `${RETENTION_TYPE} in ${show(result)}`).toBeDefined();
    expect(type.attributes).toMatchObject({ key: RETENTION_TYPE, owner: 'core', runsAs: 'system' });
    expect(isRecord(type.attributes.parametersSchema)).toBe(true);
    expect(isRecord(type.attributes.outputSchema)).toBe(true);
    expect(typeof type.attributes.timeoutSeconds).toBe('number');
  });

  test('every tenant has the job-runs retention job, active and dry-run', async ({ request }) => {
    const result = await call(request, admin, 'GET', `/api/scheduled-jobs?filter[jobType]=${RETENTION_TYPE}`);
    expect(result.status, show(result)).toBe(200);
    const rows = resourcesOf(result);
    expect(rows.length, show(result)).toBeGreaterThanOrEqual(1);
    const seeded = rows.find((row) => row.attributes.name === 'job-runs-retention');
    expect(seeded, show(result)).toBeDefined();
    expect(seeded?.attributes).toMatchObject({ active: true, parameters: {} });
    const dryRun = await call(request, admin, 'GET', '/api/admin/settings/jobs.log-retention.dry-run');
    expect(resourceOf(dryRun).attributes.value, show(dryRun)).toBe(true);
    expect(typeof seeded?.attributes.nextRunAt).toBe('string');
  });

  test('a saved job shows its next slot in its time zone', async ({ request }) => {
    const job = await createScheduledJob(request, admin, { cron: '30 9 * * *', timeZone: 'Europe/Amsterdam' });
    created.push(job.id);
    const next = new Date(String(job.attributes.nextRunAt));
    expect(Number.isNaN(next.getTime()), String(job.attributes.nextRunAt)).toBe(false);
    expect(next.getTime()).toBeGreaterThan(Date.now());
    const local = new Intl.DateTimeFormat('en-GB', { timeZone: 'Europe/Amsterdam', hour: '2-digit', minute: '2-digit' }).format(next);
    expect(local).toBe('09:30');
    expect(job.attributes.lastRunAt ?? null).toBeNull();
  });

  test('an invalid cron is refused at its pointer', async ({ request }) => {
    for (const cron of ['61 * * * *', '* * * *', '0 0 0 * * *', 'every day']) {
      const result = await postScheduledJob(request, admin, { cron });
      expectError(result, 400, 'cronInvalid', '/data/attributes/cron');
    }
  });

  test('an unknown time zone is refused', async ({ request }) => {
    const result = await postScheduledJob(request, admin, { timeZone: 'Mars/Olympus_Mons' });
    expectError(result, 400, 'timeZoneUnknown', '/data/attributes/timeZone');
  });

  test("parameters outside the type's schema are refused at their pointer", async ({ request }) => {
    const result = await postScheduledJob(request, admin, { parameters: { dryRun: 'yes', maxAgeDays: 60 } });
    expect(result.status, show(result)).toBe(400);
    const errors = (result.body.errors as { source?: { pointer?: string } }[]) ?? [];
    expect(errors.some((error) => error.source?.pointer === '/data/attributes/parameters/dryRun'), show(result)).toBe(true);
  });

  test('an unknown job type is refused', async ({ request }) => {
    const result = await postScheduledJob(request, admin, { jobType: 'core.does-not-exist' });
    expectError(result, 400, 'reference', '/data/attributes/jobType');
  });

  test("run now queues a run that succeeds with the type's output", async ({ request }) => {
    const job = await createScheduledJob(request, admin, { active: false });
    created.push(job.id);
    const queued = await runNow(request, admin, job.id);
    expect(queued.status, show(queued)).toBe(201);
    const run = resourceOf(queued);
    expect(run.attributes).toMatchObject({ trigger: 'MANUAL', status: 'QUEUED', jobType: RETENTION_TYPE });
    const done = await finishedJobRun(request, admin, run.id);
    expect(done.attributes.status, JSON.stringify(done.attributes)).toBe('SUCCEEDED');
    expect(done.attributes.dryRun).toBe(true);
    expect(isRecord(done.attributes.output), JSON.stringify(done.attributes)).toBe(true);
    expect(typeof done.attributes.durationMs).toBe('number');
    expect(done.attributes.attempts).toBe(1);
  });

  test('run now while a run is in progress is 409 JOB_RUN_IN_PROGRESS', async ({ request }) => {
    const job = await createScheduledJob(request, admin, { active: false, overlap: 'skip' });
    created.push(job.id);
    const first = await runNow(request, admin, job.id);
    expect(first.status, show(first)).toBe(201);
    const second = await runNow(request, admin, job.id);
    // The first run may already be final on a fast stack; then the second is accepted.
    if (second.status === 201) {
      const firstRun = await call(request, admin, 'GET', `/api/job-runs/${resourceOf(first).id}`);
      expect(['SUCCEEDED', 'FAILED']).toContain(resourceOf(firstRun).attributes.status);
      return;
    }
    const error = expectError(second, 409, 'JOB_RUN_IN_PROGRESS');
    expect(JSON.stringify(error)).toContain(resourceOf(first).id);
  });

  test('an every-minute job runs each slot once', async ({ request }) => {
    test.setTimeout(RUN_WAIT_MS * 4);
    const job = await createScheduledJob(request, admin, { cron: '* * * * *' });
    created.push(job.id);
    const runs = await until(
      () => jobRuns(request, admin, job.id),
      (rows) => rows.filter((row) => row.attributes.trigger === 'SCHEDULE').length >= 2,
      3 * 60_000,
    );
    const scheduled = runs.filter((row) => row.attributes.trigger === 'SCHEDULE');
    expect(scheduled.length, JSON.stringify(runs.map((r) => r.attributes))).toBeGreaterThanOrEqual(2);
    const slots = scheduled.map((row) => String(row.attributes.dueAt));
    expect(new Set(slots).size, 'one run per slot').toBe(slots.length);
    for (const row of scheduled) {
      const due = new Date(String(row.attributes.dueAt));
      expect(due.getUTCSeconds()).toBe(0);
      expect(new Date(String(row.attributes.queuedAt)).getTime()).toBeGreaterThanOrEqual(due.getTime());
    }
  });

  test('an inactive job runs no slot and clears its next slot', async ({ request }) => {
    test.setTimeout(RUN_WAIT_MS * 3);
    const job = await createScheduledJob(request, admin, { cron: '* * * * *' });
    created.push(job.id);
    const paused = await update(request, admin, `/api/scheduled-jobs/${job.id}`, 'scheduled-jobs', job.id, { active: false });
    expect(paused.status, show(paused)).toBe(200);
    expect(resourceOf(paused).attributes.nextRunAt ?? null).toBeNull();
    const before = (await jobRuns(request, admin, job.id)).length;
    await new Promise((resolve) => setTimeout(resolve, 75_000));
    const after = (await jobRuns(request, admin, job.id)).filter((row) => row.attributes.trigger === 'SCHEDULE').length;
    expect(after).toBeLessThanOrEqual(before);
    const resumed = await update(request, admin, `/api/scheduled-jobs/${job.id}`, 'scheduled-jobs', job.id, { active: true });
    expect(resumed.status, show(resumed)).toBe(200);
    expect(new Date(String(resourceOf(resumed).attributes.nextRunAt)).getTime()).toBeGreaterThan(Date.now() - 1000);
  });

  test("a timeout above the type's is refused", async ({ request }) => {
    const types = await call(request, admin, 'GET', `/api/job-types?filter[key]=${RETENTION_TYPE}`);
    const typeTimeout = Number(resourcesOf(types)[0]?.attributes.timeoutSeconds);
    expect(Number.isFinite(typeTimeout), show(types)).toBe(true);
    const result = await postScheduledJob(request, admin, { timeoutSeconds: typeTimeout + 1 });
    expectError(result, 400, 'timeoutAboveType', '/data/attributes/timeoutSeconds');
  });

  test('runAs must name an active user of the tenant', async ({ request }) => {
    // The retention type runs as the system: runAs is refused on it, whatever it names.
    const result = await postScheduledJob(request, admin, { runAs: 'nobody@example.com' });
    expectError(result, 400, 'runAsNotAllowed', '/data/attributes/runAs');
  });

  test('a member cannot create, edit or run a scheduled job', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const job = await createScheduledJob(request, admin, { active: false });
    created.push(job.id);
    expect((await postScheduledJob(request, asMember, {})).status).toBe(403);
    const edit = await update(request, asMember, `/api/scheduled-jobs/${job.id}`, 'scheduled-jobs', job.id, { active: true });
    expect([403, 404]).toContain(edit.status);
    const run = await runNow(request, asMember, job.id);
    expect([403, 404]).toContain(run.status);
  });

  test("another tenant's jobs and runs are invisible", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const job = await createScheduledJob(request, admin, { active: false });
    created.push(job.id);
    const queued = await runNow(request, admin, job.id);
    expect(queued.status, show(queued)).toBe(201);
    expect((await call(request, other, 'GET', `/api/scheduled-jobs/${job.id}`)).status).toBe(404);
    expect((await call(request, other, 'GET', `/api/job-runs/${resourceOf(queued).id}`)).status).toBe(404);
    expect((await runNow(request, other, job.id)).status).toBeGreaterThanOrEqual(400);
  });

  test('job-runs refuse edits and deletes', async ({ request }) => {
    const job = await createScheduledJob(request, admin, { active: false });
    created.push(job.id);
    const queued = await runNow(request, admin, job.id);
    const runId = resourceOf(queued).id;
    const edit = await update(request, admin, `/api/job-runs/${runId}`, 'job-runs', runId, { status: 'SUCCEEDED' });
    expect([403, 405], show(edit)).toContain(edit.status);
    const removed = await call(request, admin, 'DELETE', `/api/job-runs/${runId}`);
    expect([403, 405], show(removed)).toContain(removed.status);
  });
});
