/**
 * P3.04 — retention job types: one sweep per growing log, dry-run until armed
 * (spec: kn-dev/specs/p3/04-retention.md, §6).
 *
 * Kelta Next only. Black-box through `/api/job-types`, `/api/scheduled-jobs`, `/api/job-runs` and
 * the settings routes. Status (2026-11-09): slice p3/04 is built; every case passed twice on a local
 * all-in-one test stack (README → Status). Environment: support/api.ts.
 *
 * A black-box case cannot make a row old, so deletion by age is kn-core's and kn-notify's
 * integration tests. Only one case arms a sweep (the job log, at its default 60-day window, which a
 * test stack's rows never reach), and it removes the tenant value it wrote.
 */
import { expect, test } from '@playwright/test';

import { admin, call, expectError, isRecord, member, need, resourceOf, resourcesOf, show } from '../support/api';
import { createFlow, deleteFlow, finishedJobRun, postFlow, postScheduledJob, runNow } from '../support/flows';
import {
  RETENTION,
  RETENTION_OUTPUT,
  effectiveSetting,
  removeTenantSetting,
  seededRow,
  writeTenantSetting,
} from '../support/retention';
import { forSlice } from '../support/slices';

test.describe('P3.04 retention', forSlice('p3/04'), () => {
  test('the job-types catalog lists every retention type without parameters', async ({ request }) => {
    for (const { type } of RETENTION) {
      const result = await call(request, admin, 'GET', `/api/job-types?filter[key]=${type}`);
      expect(result.status, show(result)).toBe(200);
      const [entry] = resourcesOf(result);
      expect(entry, `${type} in ${show(result)}`).toBeDefined();
      expect(entry.attributes).toMatchObject({
        key: type,
        runsAs: 'system',
        parametersSchema: { type: 'object', additionalProperties: false },
      });
      expect(isRecord(entry.attributes.outputSchema), type).toBe(true);
    }
  });

  test('every tenant has one active retention job per type at its own time', async ({ request }) => {
    const crons = new Set<unknown>();
    for (const { type, row } of RETENTION) {
      const job = await seededRow(request, admin, row);
      expect(job.attributes, row).toMatchObject({ jobType: type, active: true, parameters: {}, overlap: 'skip' });
      crons.add(job.attributes.cron);
    }
    expect(crons.size, 'each seeded row runs at its own time').toBe(RETENTION.length);
  });

  test('every retention type is dry-run by default', async ({ request }) => {
    for (const { dryRun } of RETENTION) {
      expect(await effectiveSetting(request, admin, dryRun), dryRun).toBe(true);
    }
  });

  test('a retention job refuses parameters', async ({ request }) => {
    const result = await postScheduledJob(request, admin, { jobType: RETENTION[0].type, parameters: { maxAgeDays: 5 } });
    expectError(result, 400, 'additionalProperties', '/data/attributes/parameters/maxAgeDays');
  });

  test('each retention type runs to SUCCEEDED in dry-run with the shared output', async ({ request }) => {
    for (const { row } of RETENTION) {
      const job = await seededRow(request, admin, row);
      const queued = await runNow(request, admin, job.id);
      expect(queued.status, `${row}: ${show(queued)}`).toBe(201);
      const done = await finishedJobRun(request, admin, resourceOf(queued).id);
      expect(done.attributes.status, `${row}: ${JSON.stringify(done.attributes)}`).toBe('SUCCEEDED');
      const output = done.attributes.output as Record<string, unknown>;
      expect(Object.keys(output).sort(), row).toEqual([...RETENTION_OUTPUT].sort());
      expect(output, row).toMatchObject({ dryRun: true, deleted: 0 });
      expect(typeof output.matched, row).toBe('number');
      expect(typeof output.remaining, row).toBe('boolean');
      expect(Number.isNaN(Date.parse(String(output.cutoff))), row).toBe(false);
    }
  });

  test('a dry-run run deletes nothing', async ({ request }) => {
    const job = await seededRow(request, admin, 'job-runs-retention');
    const first = await finishedJobRun(request, admin, resourceOf(await runNow(request, admin, job.id)).id);
    const second = await finishedJobRun(request, admin, resourceOf(await runNow(request, admin, job.id)).id);
    expect(second.attributes.output, JSON.stringify(second.attributes)).toMatchObject({ dryRun: true, deleted: 0 });
    const kept = await call(request, admin, 'GET', `/api/job-runs/${first.id}`);
    expect(kept.status, show(kept)).toBe(200);
  });

  test('an armed job-runs sweep keeps runs inside its window', async ({ request }) => {
    const key = 'jobs.log-retention.dry-run';
    const job = await seededRow(request, admin, 'job-runs-retention');
    const recent = await finishedJobRun(request, admin, resourceOf(await runNow(request, admin, job.id)).id);
    try {
      const armed = await writeTenantSetting(request, admin, key, false);
      expect([200, 201], show(armed)).toContain(armed.status);
      const run = await finishedJobRun(request, admin, resourceOf(await runNow(request, admin, job.id)).id);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(run.attributes.output, JSON.stringify(run.attributes)).toMatchObject({ dryRun: false });
      const kept = await call(request, admin, 'GET', `/api/job-runs/${recent.id}`);
      expect(kept.status, show(kept)).toBe(200);
    } finally {
      await removeTenantSetting(request, admin, key);
    }
  });

  test("a flow's retentionDays is bounded", async ({ request }) => {
    const low = await postFlow(request, admin, { retentionDays: 0 });
    expectError(low, 400, 'minValue', '/data/attributes/retentionDays');
    const high = await postFlow(request, admin, { retentionDays: 3651 });
    expectError(high, 400, 'maxValue', '/data/attributes/retentionDays');
    const flow = await createFlow(request, admin, { retentionDays: 7 });
    try {
      expect(flow.attributes.retentionDays).toBe(7);
    } finally {
      await deleteFlow(request, admin, flow.id);
    }
  });

  test('audit retention cannot go below 30 days', async ({ request }) => {
    const result = await writeTenantSetting(request, admin, 'audit.retention-days', 29);
    try {
      expectError(result, 400, 'minValue');
    } finally {
      if (result.status < 300) await removeTenantSetting(request, admin, 'audit.retention-days');
    }
  });

  test('a member cannot change retention settings or run a sweep', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const write = await writeTenantSetting(request, asMember, 'jobs.log-retention.dry-run', false, admin);
    expect(write.status, show(write)).toBe(403);
    const job = await seededRow(request, admin, 'job-runs-retention');
    const run = await runNow(request, asMember, job.id);
    expect(run.status, show(run)).toBe(403);
  });
});
