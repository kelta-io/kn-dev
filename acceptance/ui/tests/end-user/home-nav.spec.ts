/**
 * Kelta Next suite for `acceptance/ui/end-user/` (spec 11 R28). Ports kn-acceptance
 * `ui/tests/end-user/home.spec.ts` and `navigation.spec.ts` (inventory row
 * `shell.end-user-shell`), without "shows favorites section" and the menu-group case (Phase 2,
 * spec §4). The reference's navigation case hardcodes a slug; this one uses the configured one.
 * Since p8/27 (C1) the default home is the seeded view `core.home`: Waiting on me, Notifications,
 * Recently opened and Favorites. Its Quick Actions are gone (the New menu replaces them), and
 * recents are the caller's own setting `ui.recent`, written by the core when a record page is read.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';
import { openAppNav } from '../../support/pages';
import type { Page } from '@playwright/test';

async function gotoHome(page: Page): Promise<void> {
  await page.goto(tenantPath('/app/home'));
  await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
}

test.describe('End-user home', () => {
  requireSlices('07');

  test('displays end-user home page', async ({ page }) => {
    await gotoHome(page);
    await expect(page).toHaveURL(/\/app\/home/);
    await expect(page.locator('main')).toBeVisible();
  });

  test('draws the seeded sections and no quick actions', async ({ page }) => {
    await gotoHome(page);

    for (const section of ['Waiting on me', 'Notifications', 'Recently opened', 'Favorites']) {
      await expect(page.getByRole('heading', { name: section })).toBeVisible();
    }
    await expect(page.getByText('Quick Actions')).toHaveCount(0);
  });

  test('shows recent records in the Recently opened section', async ({ page, data, request }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const id = await data.createRecord(collection, { title: 'Recently Opened' });

    await page.goto(tenantPath(`/app/o/${collection.name}/${id}`));
    await expect(page.getByTestId('field-values')).toBeVisible();

    // P8/27 R6–R7: the record render starts an asynchronous own-setting write. Wait for the
    // exact entry to be committed before a full page navigation can cancel the in-flight PATCH.
    await expect.poll(async () => {
      const reply = await api(request, 'GET', '/api/me/setting-values?filter[key]=ui.recent');
      expect(reply.status).toBe(200);
      const rows = Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
      const row = rows.find((item) => isRecord(item.attributes) && item.attributes.key === 'ui.recent');
      const value = row && isRecord(row.attributes) ? row.attributes.value : null;
      return Array.isArray(value) ? value : [];
    }, { timeout: 15_000 }).toContainEqual({ collection: collection.name, id });

    await page.goto(tenantPath('/app/home'));
    await expect(page.getByRole('link', { name: /Recently Opened/ })).toBeVisible();
  });
});

test.describe('End-user navigation', () => {
  requireSlices('07');

  test('shows top navigation bar', async ({ page }) => {
    await gotoHome(page);
    await expect(page.locator('header').first()).toBeVisible();
    await expect(page.getByRole('navigation', { name: 'Object navigation' })).toBeVisible();
  });

  test('shows user menu or avatar button', async ({ page }) => {
    await gotoHome(page);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
  });

  test('navigates between collections', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});

    await page.goto(tenantPath(`/app/o/${collection.name}`));
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}`));

    await gotoHome(page);
    await expect(page).toHaveURL(/\/app\/home/);
  });

  test('shows collection tabs in nav', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});
    await gotoHome(page);

    await expect(page.locator('#main-navigation')).toBeVisible();
    await (await openAppNav(page)).getByRole('link', { name: collection.displayName }).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}$`));
  });
});
