/**
 * Kelta Next suite for `acceptance/ui/end-user/` (spec 11 R28). Ports kn-acceptance
 * `ui/tests/end-user/home.spec.ts` and `navigation.spec.ts` (inventory row
 * `shell.end-user-shell`), without "shows favorites section" and the menu-group case (Phase 2,
 * spec §4). The reference's navigation case hardcodes a slug; this one uses the configured one.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { expect, requireSlices, tenantPath, test } from '../../support/ui';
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

  test('shows quick create section', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    await gotoHome(page);

    await expect(page.getByText('Quick Actions').first()).toBeVisible();
    await page.getByRole('link', { name: `New ${collection.displayName}` }).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}/new$`));
  });

  test('shows recent records section', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const id = await data.createRecord(collection, { title: 'Recently Opened' });
    await page.goto(tenantPath(`/app/o/${collection.name}/${id}`));
    await expect(page.getByTestId('field-values')).toBeVisible();

    await gotoHome(page);
    await expect(page.getByText('Recent Items').first()).toBeVisible();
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
