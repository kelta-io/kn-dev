/**
 * P8.44d: every clean-up says whether it is on and what would go (spec
 * specs/p8/44-data-safety.md, R28, R29). Read-only. Status: written with the spec, not yet run.
 */
import { expect, test } from '@playwright/test';

import { tenantA } from '../support/collections';
import { forSlice } from '../support/slices';
import { call, member, resourcesOf } from '../support/tenancy';

const PATH = '/api/admin/clean-ups';

test.describe('P8.44d clean-ups', forSlice('p8/44d'), () => {
  test('every clean-up is listed with its switch and its last count', async ({ request }) => {
    const listed = await call(request, tenantA, 'GET', `${PATH}?page[size]=200`);
    expect(listed.status, JSON.stringify(listed.body)).toBe(200);
    const rows = resourcesOf(listed);
    const byJob = new Map(rows.map((row) => [row.id, row.attributes]));
    for (const job of ['core.flow-runs.retention', 'core.audit.retention', 'core.documents.retention', 'kn-notify.email-log.retention', 'kn-identity.authorization.retention']) {
      const row = byJob.get(job);
      expect(row, job).toBeDefined();
      expect(typeof row?.armed, job).toBe('boolean');
      expect(typeof row?.guarded, job).toBe('boolean');
      expect(String(row?.deletes), job).not.toBe('');
      expect(row, job).toHaveProperty('windowSetting');
      expect(row, job).toHaveProperty('lastRun');
    }
    // Every switch a reader can see belongs to exactly one clean-up.
    const switches = rows.map((row) => String(row.attributes.switchSetting));
    expect(new Set(switches).size).toBe(switches.length);
    for (const row of rows) {
      const setting = await call(request, tenantA, 'GET', `/api/admin/settings/${String(row.attributes.switchSetting)}`);
      if (setting.status === 404) continue;
      expect((setting.body.data as { attributes: { value: unknown } }).attributes.value, row.id).toBe(!row.attributes.armed);
    }
  });

  test('a reader without setup access is refused', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const refused = await call(request, member ?? tenantA, 'GET', PATH);
    expect(refused.status, JSON.stringify(refused.body)).toBe(403);
  });
});
