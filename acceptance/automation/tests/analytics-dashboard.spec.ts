/** P10.17 R37: fixed platform analytics indicators, isolated from tenant telemetry. */
import { expect, test } from '@playwright/test';
import { call, need, platformAdmin, resourcesOf, resourceOf, show, tenantB } from '../support/api';
import { forSlice } from '../support/slices';
import { setPlatformSetting } from '../support/platform-settings';
import { finishedJobRun, runNow } from '../support/flows';

const PATH = '/modules/kn-observability/analytics/health';
const indicators = ['replica-lag', 'freshness', 'healthy', 'missing-view', 'definition-changed', 'orphan-object', 'blocked-column', 'applied', 'apply-errors', 'tombstones', 'role-ok', 'role-unsafe', 'role-absent'];

test.describe('P10.17 platform analytics dashboard', forSlice('p10/17'), () => {
  test('R37 only the platform grant reads the fixed platform analytics metrics', async ({ request }) => {
    test.skip(!process.env.ANALYTICS_DASHBOARD_LIVE, 'needs the configured observability metrics backend');
    const operator = need(platformAdmin, 'needs a platform administrator');
    test.setTimeout(210_000);
    const restore = await setPlatformSetting(request, operator, 'analytics.enabled', true);
    let rows: ReturnType<typeof resourcesOf> = [];
    try {
      const listed = await call(request, operator, 'GET', '/api/scheduled-jobs?filter[jobType]=core.analytics.health');
      expect(listed.status, show(listed)).toBe(200);
      const job = resourcesOf(listed)[0];
      expect(job).toBeDefined();
      const ran = await runNow(request, operator, job.id);
      expect(ran.status, show(ran)).toBe(201);
      expect((await finishedJobRun(request, operator, resourceOf(ran).id)).attributes.status).toBe('SUCCEEDED');
      await expect.poll(async () => {
        const result = await call(request, operator, 'GET', PATH);
        expect(result.status, show(result)).toBe(200);
        rows = resourcesOf(result);
        return rows.find(row => row.id === 'healthy')?.attributes.value;
      }, { timeout: 110_000, intervals: [1000, 3000, 5000] }).toEqual(expect.any(Number));
    } finally {
      await restore();
    }
    expect(rows.map(row => row.id)).toEqual(indicators);
    expect(rows.every(row => row.type === 'analytics-health' && (row.attributes.value === null || typeof row.attributes.value === 'number'))).toBe(true);
    expect(rows.every(row => Object.keys(row.attributes).sort().join(',') === 'label,unit,value,window')).toBe(true);
    const invalid = await call(request, operator, 'GET', `${PATH}?filter[tenant]=other`);
    expect(invalid.status, show(invalid)).toBe(400);
    const route = await call(request, operator, 'GET', '/api/ui-routes?filter[name][eq]=kn-observability.analytics');
    expect(route.status, show(route)).toBe(200);
    expect(resourcesOf(route)[0]?.attributes.permissions).toEqual(['MANAGE_TENANTS']);
    const ordinary = need(tenantB, 'needs an ordinary tenant administrator to prove the platform grant boundary');
    // A newly provisioned tenant may take a short time to reach the edge tenant cache.
    let ordinaryRoutes: ReturnType<typeof resourcesOf> = [];
    await expect.poll(async () => {
      const result = await call(request, ordinary, 'GET', '/api/ui-routes?filter[name][eq]=kn-observability.analytics');
      if (result.status === 200) ordinaryRoutes = resourcesOf(result);
      return result.status;
    }, { timeout: 60_000, intervals: [1000, 3000, 5000] }).toBe(200);
    // The route metadata may be visible to a tenant's setup admin, but the resource still requires the platform grant.
    expect(ordinaryRoutes.every(row => Array.isArray(row.attributes.permissions) && row.attributes.permissions.includes('MANAGE_TENANTS'))).toBe(true);
    const denied = await call(request, ordinary, 'GET', PATH);
    expect(denied.status, show(denied)).toBe(403);
  });
});
