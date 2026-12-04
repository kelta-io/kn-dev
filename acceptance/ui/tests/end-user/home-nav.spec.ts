/**
 * Kelta Next suite for `acceptance/ui/end-user/` (spec 11 R28). Ports kn-acceptance
 * `ui/tests/end-user/home.spec.ts` and `navigation.spec.ts` (inventory row
 * `shell.end-user-shell`), without "shows favorites section" and the menu-group case (Phase 2,
 * spec §4). The reference's navigation case hardcodes a slug; this one uses the configured one.
 * Since 2026-12-03 the default home draws nothing below the chrome (spec 11 → Home): its Quick
 * Actions are gone, and Recent Items is the view block `kn.recent-items`, placed here in a view.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import { api, expect, requireSlices, tenantPath, test } from '../../support/ui';
import { dropView, type TreeView, viewPath } from '../../support/tree';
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

  test('draws nothing below the chrome', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    await gotoHome(page);

    const home = page.getByTestId('app-home-page');
    await expect(home).toHaveText('Home');
    await expect(home.getByRole('link')).toHaveCount(0);
    await expect(page.getByText('Quick Actions')).toHaveCount(0);
    await expect(page.getByRole('link', { name: `New ${collection.displayName}` })).toHaveCount(0);
  });

  test('shows recent records in a kn.recent-items block', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const id = await data.createRecord(collection, { title: 'Recently Opened' });
    let view: TreeView | null = null;
    try {
      const name = `acc.recent-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
      const made = await api(page.request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
        name, displayName: 'Recent view', active: true, published: true, requiredPermission: null,
        definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [
          { kind: 'component', id: 'recent', type: 'kn.recent-items', componentVersion: '1.0.0', props: {}, slots: {}, events: {} },
        ] },
      } } });
      expect(made.status, `recent view: ${made.text.slice(0, 300)}`).toBe(201);
      view = { id: String((made.body.data as { id: unknown }).id), name };

      await page.goto(tenantPath(`/app/o/${collection.name}/${id}`));
      await expect(page.getByTestId('field-values')).toBeVisible();

      await page.goto(viewPath(view));
      const block = page.getByTestId('recent-items-block');
      await expect(block.getByText('Recent Items').first()).toBeVisible();
      await expect(block.getByRole('link', { name: /Recently Opened/ })).toBeVisible();
    } finally {
      await dropView(page.request, view);
    }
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
