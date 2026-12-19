/** P10.17 R34 through a real standby and the platform event API. */
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { expect, test } from '@playwright/test';

import { admin, call, need, platformAdmin, resourceOf, resourcesOf, show } from '../support/api';
import { forSlice } from '../support/slices';
import { setPlatformSetting } from '../support/platform-settings';
import { finishedJobRun, runNow } from '../support/flows';

const exec = promisify(execFile);
const project = process.env.ANALYTICS_REPLICA_COMPOSE_PROJECT;
const eventsPath = '/api/admin/audit-events?filter[eventType][eq]=analytics.replica-lag';

async function onReplica(sql: string): Promise<string> {
  const { stdout } = await exec('docker', [
    'exec', `${project}-postgres-analytics-replica-1`, 'psql', '-X', '-U', 'postgres', '-d', 'postgres',
    '-v', 'ON_ERROR_STOP=1', '-Atqc', sql,
  ]);
  return stdout.trim();
}

test.describe('P10.17 analytics streaming replica', forSlice('p10/17'), () => {
  test('R34 a streaming standby reports lag when WAL replay is paused and catches up when resumed', async ({ request }) => {
    test.skip(!project, 'needs the analytics replica overlay and ANALYTICS_REPLICA_COMPOSE_PROJECT');
    expect(project).toMatch(/^[a-z0-9][a-z0-9_-]*$/);
    test.setTimeout(150_000);
    const operator = need(platformAdmin, 'needs an authenticated platform admin session');
    expect(await onReplica('SELECT pg_is_in_recovery()')).toBe('t');
    await expect.poll(() => onReplica('SELECT status FROM pg_stat_wal_receiver')).toBe('streaming');
    const { stdout: monitor } = await exec('docker', [
      'exec', '-e', 'PGPASSWORD=analytics-test-monitor', `${project}-postgres-analytics-replica-1`,
      'psql', '-X', '-h', '127.0.0.1', '-U', 'kn_test_analytics_monitor', '-d', 'kelta_next', '-Atqc',
      "SELECT pg_is_in_recovery(), has_table_privilege(current_user, 'public.tenant', 'select')",
    ]);
    expect(monitor.trim()).toBe('t|f');


    const undo: (() => Promise<void>)[] = [];
    try {
      undo.push(await setPlatformSetting(request, operator, 'analytics.enabled', true));
      undo.push(await setPlatformSetting(request, operator, 'analytics.replica.max-lag-seconds', 1));
      undo.push(await setPlatformSetting(request, operator, 'analytics.health.interval-seconds', 10));
      const listed = await call(request, admin, 'GET', '/api/scheduled-jobs?filter[jobType]=core.analytics.health');
      expect(listed.status, show(listed)).toBe(200);
      const [job] = resourcesOf(listed);
      expect(job).toBeDefined();
      async function sampled() {
        const queued = await runNow(request, admin, job.id);
        expect(queued.status, show(queued)).toBe(201);
        const result = await finishedJobRun(request, admin, resourceOf(queued).id);
        expect(result.attributes.status).toBe('SUCCEEDED');
        return result.attributes.dryRun !== true;
      }
      // Reset any earlier alarm by observing a real healthy sample before simulating lag.
      await expect.poll(sampled, { timeout: 30000, intervals: [2000] }).toBe(true);
      const before = await call(request, operator, 'GET', eventsPath);
      expect(before.status, show(before)).toBe(200);
      const oldIds = new Set(resourcesOf(before).map(({ id }) => id));
      await onReplica('SELECT pg_wal_replay_pause()');
      await expect.poll(() => onReplica('SELECT pg_get_wal_replay_pause_state()')).toBe('paused');

      // A health job's own queue and run record create WAL while replay is paused.
      await sampled();
      await expect.poll(() => onReplica('SELECT pg_last_wal_receive_lsn() > pg_last_wal_replay_lsn()')).toBe('t');
      await expect.poll(sampled, { timeout: 30000, intervals: [2000] }).toBe(true);
      let details: Record<string, unknown> | undefined;
      await expect.poll(async () => {
        const result = await call(request, operator, 'GET', eventsPath);
        expect(result.status, show(result)).toBe(200);
        details = resourcesOf(result).find(({ id }) => !oldIds.has(id))?.attributes.details as Record<string, unknown> | undefined;
        return details;
      }, { timeout: 30000, intervals: [1000, 2000, 3000] }).toEqual({
        maxSeconds: 1, lagSeconds: expect.any(Number),
      });
      expect(Number(details?.lagSeconds)).toBeGreaterThanOrEqual(1);
    } finally {
      await onReplica('SELECT pg_wal_replay_resume()');
      for (const restore of undo.reverse()) await restore();
    }
    await expect.poll(
      () => onReplica('SELECT pg_last_wal_receive_lsn() = pg_last_wal_replay_lsn()'),
      { timeout: 10_000 },
    ).toBe('t');
  });
});
