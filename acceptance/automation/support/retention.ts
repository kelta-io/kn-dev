/**
 * Helpers for the retention spec (spec p3/04). Not a test file.
 *
 * Every retention type is a job type with no parameters; its window and dry-run are settings
 * (`GET /api/admin/settings/{key}` reads the effective value, `/api/admin/setting-values` stores a
 * tenant value, spec p2/40 → Settings). Each tenant has one seeded `scheduled-jobs` row per type.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, resourceOf, resourcesOf, show, type ApiResult, type Client, type Resource } from './api';
import { sliceBuilt } from './slices';

interface RetentionType {
  readonly type: string;
  readonly row: string;
  readonly dryRun: string;
  /** The slice that builds the type's log, when it is not p3/04 itself. */
  readonly needs?: string;
}

/**
 * Each retention type, its seeded row and its dry-run setting (spec p3/04 §1, C16). A type whose
 * log a later slice builds joins once the stack has built that slice: `core.flow-runs.retention`
 * sweeps slice p3/03's run tables (spec p3/04 → Build notes, B9).
 */
export const RETENTION: readonly RetentionType[] = (
  [
    { type: 'core.job-runs.retention', row: 'job-runs-retention', dryRun: 'jobs.log-retention.dry-run' },
    {
      type: 'core.flow-runs.retention',
      row: 'flow-runs-retention',
      dryRun: 'flows.log-retention.dry-run',
      needs: 'p3/03',
    },
    { type: 'core.history.retention', row: 'history-retention', dryRun: 'history.retention.dry-run' },
    { type: 'core.audit.retention', row: 'audit-retention', dryRun: 'audit.retention.dry-run' },
    { type: 'core.pats.retention', row: 'pats-retention', dryRun: 'pat.retention.dry-run' },
    { type: 'core.quota-usage.retention', row: 'quota-usage-retention', dryRun: 'quota.retention.dry-run' },
    {
      // Spec p4/07 C21: the job type is in kn-notify's namespace once the stack has built p4/07.
      type: sliceBuilt('p4/07') ? 'kn-notify.email-log.retention' : 'notify.email-log.retention',
      row: 'email-log-retention',
      dryRun: 'notify.log-retention.dry-run',
    },
    {
      // Spec p5/08 C24: kn-identity's expired-grant sweep, a native job of the kn-identity module.
      type: 'kn-identity.authorization.retention',
      row: 'authorization-retention',
      dryRun: 'identity.grant-retention.dry-run',
      needs: 'p5/08',
    },
    {
      // Kn-dev spec p6/09 C15: ends orphaned bulk jobs, then sweeps final ones with their results.
      type: 'core.bulk-jobs.retention',
      row: 'bulk-jobs-retention',
      dryRun: 'bulk.retention.dry-run',
      needs: 'p6/09',
    },
  ] satisfies RetentionType[]
).filter((entry: RetentionType) => entry.needs === undefined || sliceBuilt(entry.needs));

/** The members of the shared retention output (spec p3/04 C3). */
export const RETENTION_OUTPUT = ['dryRun', 'cutoff', 'matched', 'deleted', 'remaining'] as const;

/** The tenant's seeded retention row of `row` (asserts it exists). */
export async function seededRow(request: APIRequestContext, client: Client, row: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `/api/scheduled-jobs?filter[name]=${row}`);
  expect(result.status, show(result)).toBe(200);
  const [found] = resourcesOf(result);
  expect(found, `${row} in ${show(result)}`).toBeDefined();
  return found;
}

/** The effective value of a setting for the client's tenant. */
export async function effectiveSetting(request: APIRequestContext, client: Client, key: string): Promise<unknown> {
  const result = await call(request, client, 'GET', `/api/admin/settings/${key}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result).attributes.value;
}

/** The tenant-scope value stored for `key`: its id, or null. */
async function storedTenantValue(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key && item.attributes.scope === 'tenant');
  return row === undefined ? null : row.id;
}

/**
 * Stores `value` for `key` at tenant scope as `client`: PATCH by id (200), else POST (201). The
 * stored value is looked up as `reader` (default `client`): a member may not list setting values.
 */
export async function writeTenantSetting(
  request: APIRequestContext,
  client: Client,
  key: string,
  value: unknown,
  reader: Client = client,
): Promise<ApiResult> {
  const id = await storedTenantValue(request, reader, key);
  if (id !== null) {
    return call(request, client, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(id)}`, {
      data: { type: 'setting-values', id, attributes: { value } },
    });
  }
  return call(request, client, 'POST', '/api/admin/setting-values', {
    data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
  });
}

/** Removes the tenant-scope value of `key`, if one is stored; asserts 204. */
export async function removeTenantSetting(request: APIRequestContext, client: Client, key: string): Promise<void> {
  const id = await storedTenantValue(request, client, key);
  if (id === null) return;
  const removed = await call(request, client, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
  expect(removed.status, show(removed)).toBe(204);
}
