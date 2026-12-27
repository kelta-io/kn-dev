/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 Accessibility, R32). Needs
 * `@axe-core/playwright` as a dev dependency of this suite.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import AxeBuilder from '@axe-core/playwright';
import { forSlice } from '../../support/slices';
import { expect, requireSlices, tenantPath, test } from '../../support/ui';
import { openAppNav } from '../../support/pages';
import { addLine, cell, dropLineGrid, lineGrid, openGrid } from '../../support/line-grid';

test.describe('Accessibility', () => {
  requireSlices('07');

  test('core pages have no serious or critical axe violations', async ({ page, data }) => {
    test.setTimeout(180_000);
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const record = await data.createRecord(collection, { title: 'Axe check' });
    const paths = [
      '/app/home',
      `/app/o/${collection.name}`,
      `/app/o/${collection.name}/new`,
      `/app/o/${collection.name}/${record}`,
      '/setup',
      '/collections',
      '/collections/new',
      `/collections/${collection.id}`,
      '/resources',
      '/users',
      '/unauthorized',
    ];
    for (const path of paths) {
      await page.goto(tenantPath(path));
      await expect(page.getByRole('heading', { level: 1 }), path).toBeVisible();
      await expect(page.locator('[aria-busy="true"]'), path).toHaveCount(0);
      const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze();
      const blocking = results.violations
        .filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')
        .map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(', ')}`);
      expect(blocking, path).toEqual([]);
    }
  });

  test('the skip link moves focus to main', async ({ page }) => {
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();

    await page.keyboard.press('Tab');
    const skip = page.getByRole('link', { name: 'Skip to content' });
    await expect(skip).toBeFocused();
    await page.keyboard.press('Enter');

    const insideMain = await page.evaluate(() => document.getElementById('main')?.contains(document.activeElement) ?? false);
    expect(insideMain).toBe(true);
  });

  test('a route change moves focus to the heading', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true});
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();

    await (await openAppNav(page)).getByRole('link', { name: collection.displayName }).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}$`));

    const heading = page.getByRole('heading', { level: 1 });
    await expect(heading).toBeFocused();
    // document.title is "<route title> · <workspace name>" (spec Router).
    expect(await page.title()).toContain(' · ');
  });

  test('a crowded menu keeps every link clear of the controls beside it', forSlice('p2/22'), async ({ page, data }) => {
    // Gate p2-b10: with many collections the app bar's links ran under the search button and the
    // user menu (axe target-size, "partially obscured"). The links are in the sidebar's own
    // scroller (spec p8/36 R2): the sidebar passes target-size, and every link there is clear.
    test.setTimeout(300_000);
    const collections = [];
    for (let index = 0; index < 20; index += 1) {
      collections.push(await data.titledCollection({ canRead: true }));
    }
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
    await expect(page.locator('[aria-busy="true"]')).toHaveCount(0);
    const results = await new AxeBuilder({ page }).include('header').withRules(['target-size']).analyze();
    expect(results.violations.flatMap((violation) => violation.nodes.map((node) => node.target.join(' ')))).toEqual([]);
    const nav = await openAppNav(page);
    await expect(nav.getByRole('link', { name: collections[19]!.displayName })).toBeAttached();

    // The menu scrolls and the shared gate tenant holds every suite's collections, so a link below
    // the fold is clipped, not covered (gate pair 45286621949, 55 of 57 links). Each link is scrolled
    // into view inside the menu before the check.
    const obscured = await nav.locator('a[data-testid^="nav-item-"]').evaluateAll((links) =>
      links
        .map((link) => {
          link.scrollIntoView({ block: 'nearest', inline: 'nearest' });
          const box = link.getBoundingClientRect();
          const points: [number, number][] = [
            [box.left + box.width / 2, box.top + box.height / 2],
            [box.left + 4, box.top + box.height / 2],
            [box.right - 4, box.top + box.height / 2],
          ];
          const clear = points.every(([x, y]) => link.contains(document.elementFromPoint(x, y)));
          return clear ? null : (link.getAttribute('data-testid') ?? link.outerHTML.slice(0, 80));
        })
        .filter((testId) => testId !== null),
    );
    expect(obscured, 'menu links another element covers').toEqual([]);
  });

  test('the frame has no violations: sidebar, rail and panel, light and dark', forSlice('p8/36'), async ({ page }) => {
    test.setTimeout(180_000);
    for (const colorScheme of ['light', 'dark'] as const) {
      await page.emulateMedia({ colorScheme });
      for (const path of ['/app/home', '/setup']) {
        await page.setViewportSize({ width: 1280, height: 800 });
        await page.goto(tenantPath(path));
        await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
        await expect(page.locator('[aria-busy="true"]')).toHaveCount(0);
        const scan = async (what: string) => {
          const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze();
          const blocking = results.violations
            .filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')
            .map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(', ')}`);
          expect(blocking, `${path} ${colorScheme} ${what}`).toEqual([]);
        };
        await scan('sidebar');
        await page.getByTestId('nav-collapse').click();
        await scan('rail');
        await page.getByTestId('nav-collapse').click();
        await expect(page.locator('[data-nav="sidebar"]')).toBeVisible();
        await page.setViewportSize({ width: 800, height: 900 });
        await page.getByTestId('nav-menu-button').click();
        await expect(page.getByTestId('nav-panel')).toBeVisible();
        await scan('panel');
      }
    }
  });

  test('the line grid has no violations', forSlice('p8/15'), async ({ page, request, data }) => {
    // Kn-dev spec p8/15 R24: the treegrid, closed and with a row open, then with the delete confirmation.
    const grid = await lineGrid(request, data, { parentField: 'parent', totals: [{ measure: 'count' }] });
    try {
      const bundle = await addLine(request, grid, { name: 'Bundle', quantity: 1, position: 1024 });
      await addLine(request, grid, { name: 'Part', quantity: 2, position: 1024 }, bundle);
      await openGrid(page, grid);
      const scan = async (what: string) => {
        await expect(page.locator('[aria-busy="true"]'), what).toHaveCount(0);
        const results = await new AxeBuilder({ page }).withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa']).analyze();
        const blocking = results.violations
          .filter((violation) => violation.impact === 'serious' || violation.impact === 'critical')
          .map((violation) => `${violation.id}: ${violation.nodes.map((node) => node.target.join(' ')).join(', ')}`);
        expect(blocking, what).toEqual([]);
      };
      await scan('closed');
      await cell(page, 0, 'name').click();
      await expect(page.getByTestId('field-name')).toBeFocused();
      await scan('a row open');
      await page.getByTestId('field-name').press('Escape');
      await page.keyboard.press('Escape');
      await page.getByTestId('related-row-menu-1').click();
      await page.getByRole('menuitem', { name: 'Delete' }).click();
      await expect(page.getByTestId('related-delete-confirm')).toBeVisible();
      await scan('the delete confirmation');
    } finally {
      await dropLineGrid(request, grid);
    }
  });
});
