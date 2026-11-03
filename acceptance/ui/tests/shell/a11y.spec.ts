/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 Accessibility, R32). Needs
 * `@axe-core/playwright` as a dev dependency of this suite.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import AxeBuilder from '@axe-core/playwright';
import { expect, requireSlices, tenantPath, test } from '../../support/ui';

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

    await page.locator('#main-navigation').getByRole('link', { name: collection.displayName }).click();
    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}$`));

    const heading = page.getByRole('heading', { level: 1 });
    await expect(heading).toBeFocused();
    // document.title is "<route title> · <workspace name>" (spec Router).
    expect(await page.title()).toContain(' · ');
  });
});
