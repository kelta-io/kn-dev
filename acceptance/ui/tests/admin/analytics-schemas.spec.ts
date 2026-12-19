/** P10.17 R43: the seeded analytics and platform grant setup views. */
import { forSlice } from '../../support/slices';
import { expect, tenantPath, test } from '../../support/ui';

test('R43 the analytics tabs and platform grants page render through the seeded routes', forSlice('p10/17'), async ({ page }) => {
  const columns = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/api/analytics-columns'));
  const changes = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/api/analytics-schema-changes'));
  await page.goto(tenantPath('/analytics'));
  await expect(page.getByRole('tab', { name: 'Declarations' })).toBeVisible();
  await page.getByRole('tab', { name: 'Columns' }).click();
  expect((await columns).status()).toBe(200);
  const table = page.getByRole('table', { name: 'Analytics columns' });
  await expect(table.getByRole('columnheader').filter({ hasText: 'Classification' })).toBeVisible();
  await expect(table.getByRole('columnheader').filter({ hasText: 'Redaction' })).toBeVisible();
  await page.getByRole('tab', { name: 'Schema changes' }).click();
  expect((await changes).status()).toBe(200);
  await expect(page.getByRole('table', { name: 'Analytics schema changes' })).toBeVisible();

  if (process.env.ANALYTICS_ACCEPTANCE_PLATFORM !== '1') return;
  const response = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/api/admin/analytics-grants'));
  await page.goto(tenantPath('/analytics/grants'));
  expect((await response).status()).toBe(200);
  await expect(page.getByTestId('analytics-grants')).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Analytics grants' })).toBeVisible();
  if (process.env.ANALYTICS_DASHBOARD_LIVE === '1') {
    const health = page.waitForResponse((reply) => new URL(reply.url()).pathname.endsWith('/modules/kn-observability/analytics/health'));
    await page.goto(tenantPath('/m/kn-observability/analytics'));
    expect((await health).status()).toBe(200);
    await expect(page.getByRole('heading', { name: 'Platform analytics health' })).toBeVisible();
    await expect(page.getByRole('table', { name: 'Analytics extraction metrics' })).toBeVisible();
    await expect(page.getByText('Replica replay lag', { exact: true })).toBeVisible();
    await expect(page.getByText('Unsafe role checks', { exact: true })).toBeVisible();
  }
});
