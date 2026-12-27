/** P8/36 cases (specs/p8/36-workbench.md → R1–R7): the app frame, its sidebar, rail and panel. */
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { createView, definition, dropView, expect, heading, object, path, signIn, test, type Json } from '../support/runtime';
import { createCollection, createRow, dropCollection, dropRow, memberToken, removeOwnSetting, tenantPath, unique } from '../support/config';

const menuBody = (items: Json[]): Json => ({ name: unique('frame-menu'), displayName: 'Acceptance frame', sortOrder: -1, items });
const box = async (page: Page, testId: string) => {
  const found = await page.getByTestId(testId).boundingBox();
  expect(found, testId).not.toBeNull();
  return found ?? { x: 0, y: 0, width: 0, height: 0 };
};

test.describe('P8.36 app frame', forSlice('p8/36'), () => {
  test.describe.configure({ mode: 'serial' });
  test.use({ viewport: { width: 1280, height: 800 } });

  test("the menu is on the page with each link's count, and there is no Views button", async ({ page, request }) => {
    const collection = await createCollection(request, [{ name: 'title', type: 'STRING' }], { canRead: true, canCreate: true }, { canRead: true });
    let menu: string | null = null;
    try {
      await createRow(request, `/api/${collection.name}`, collection.name, { title: 'waiting' });
      menu = await createRow(request, '/api/ui-menus', 'ui-menus', menuBody([
        { key: 'home', route: 'core.app.home' },
        { key: 'waiting', label: 'Waiting', route: 'core.app.records', params: { collection: collection.name },
          count: { collection: collection.name, filters: [{ field: 'title', op: 'eq', value: 'waiting' }] } },
      ]));
      await signIn(page, true);
      const sidebar = page.getByTestId('nav-sidebar');
      await expect(sidebar.getByTestId('nav-item-home')).toHaveAttribute('aria-current', 'page');
      await expect(sidebar.getByTestId('nav-count-waiting')).toHaveText('1', { timeout: 15_000 });
      await expect(page.getByRole('button', { name: 'Views', exact: true })).toHaveCount(0);
      expect((await box(page, 'nav-sidebar')).width).toBe(232);
      // The user menu is in view at the bottom, whatever the menu holds.
      await expect(sidebar.getByTestId('user-menu-button')).toBeInViewport();
    } finally {
      if (menu !== null) await dropRow(request, `/api/ui-menus/${menu}`);
      await dropCollection(request, collection);
    }
  });

  test('a collapsed sidebar follows the user to a new session', async ({ browser, request }) => {
    const first = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    const second = await browser.newContext({ viewport: { width: 1280, height: 800 } });
    try {
      const page = await first.newPage();
      await signIn(page, true);
      const saved = page.waitForResponse(reply => reply.url().includes('/api/me/setting-values') && ['POST', 'PATCH'].includes(reply.request().method()));
      await page.getByRole('button', { name: 'Collapse menu' }).click();
      expect((await saved).ok()).toBe(true);
      expect((await box(page, 'nav-sidebar')).width).toBe(56);
      const other = await second.newPage();
      await signIn(other, true);
      await expect(other.getByTestId('app-frame')).toHaveAttribute('data-nav', 'rail');
      // The rail names each item, in its link and in a tooltip.
      const link = other.locator('[data-testid^="nav-item-"]').first();
      await expect(link).toHaveAccessibleName(/\S/);
      await link.hover();
      await expect(other.getByRole('tooltip')).toBeVisible();
    } finally {
      await first.close();
      await second.close();
      await removeOwnSetting(request, 'ui.nav.collapsed', memberToken());
    }
  });

  test('at 800 px the menu opens as a panel, traps focus and returns it', async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 900 });
    await signIn(page, true);
    await expect(page.getByTestId('nav-sidebar')).toHaveCount(0);
    const button = page.getByRole('button', { name: 'Menu', exact: true });
    await button.click();
    const panel = page.getByRole('dialog', { name: 'Menu' });
    await expect(panel).toBeVisible();
    expect((await panel.boundingBox())?.x).toBe(0);
    for (let press = 0; press < 25; press += 1) {
      await page.keyboard.press('Tab');
      expect(await panel.evaluate(element => element.contains(document.activeElement)), `Tab ${press + 1}`).toBe(true);
    }
    await page.keyboard.press('Escape');
    await expect(panel).toHaveCount(0);
    await expect(button).toBeFocused();
    await button.click();
    await panel.locator('[data-testid^="nav-item-"]').first().click();
    await expect(panel).toHaveCount(0);
  });

  test('a portal page has the same frame', async ({ page }) => {
    // The stack seeds no portal user, so the browser gets the member's manifest with the home route
    // moved to the portal area; the shell must draw it in the same frame (R4).
    await page.route('**/api/ui/manifest*', async route => {
      const reply = await route.fetch();
      if (reply.status() !== 200) return route.fulfill({ response: reply });
      const body = (await reply.json()) as Json;
      for (const row of Array.isArray(body.included) ? body.included.filter(object) : []) {
        if (row.type === 'ui-routes' && object(row.attributes) && row.attributes.name === 'core.app.home') row.attributes.area = 'portal';
      }
      return route.fulfill({ response: reply, body: JSON.stringify(body) });
    });
    await signIn(page, true);
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByTestId('app-frame')).toHaveAttribute('data-nav', 'sidebar');
    await expect(page.getByTestId('nav-sidebar').getByTestId('user-menu-button')).toBeVisible();
    await expect(page.getByRole('main')).toHaveCount(1);
    await expect(page.locator('#main-navigation')).toHaveCount(1);
  });

  test('a sticky header sits at the top of the window', async ({ page, request }) => {
    const filler = Array.from({ length: 60 }, (_, index) => ({ ...heading(`Line ${index}`), id: `line-${index}` }));
    const view = await createView(request, definition(filler));
    try {
      await signIn(page);
      await page.goto(path(view.name));
      await expect(page.getByRole('heading', { name: 'Line 0', exact: true })).toBeVisible();
      await page.evaluate(() => window.scrollTo(0, 600));
      await expect.poll(() => page.evaluate(() => window.scrollY)).toBeGreaterThan(0);
      // No bar above the page: the frame's sticky line is the window's top, and the sidebar stays.
      expect((await box(page, 'nav-sidebar')).y).toBe(0);
      expect(await page.getByTestId('app-frame').evaluate(frame => getComputedStyle(frame).getPropertyValue('--kn-frame-top').trim())).toBe('0px');
      await page.setViewportSize({ width: 800, height: 900 });
      await expect(page.locator('.kn-frame-bar')).toHaveCSS('position', 'sticky');
      expect((await page.locator('.kn-frame-bar').boundingBox())?.y).toBe(0);
    } finally { await dropView(request, view.id); }
  });
});
