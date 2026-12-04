import { expect, test } from '@playwright/test';

test('a long table scrolls from the keyboard and keeps its headers visible', async ({ page }) => {
  await page.goto('/?story=ui-table--scrollable&theme=light');
  const region = page.getByRole('region', { name: 'Collections' });
  // The built-in density is normal: 40 px rows (kn-dev spec ops/ui-ledger R20).
  await expect(page.getByRole('row').nth(1)).toHaveCSS('height', '40px');
  await region.focus();
  await region.press('PageDown');
  await expect.poll(() => region.evaluate((element) => element.scrollTop)).toBeGreaterThan(0);
  const top = await region.evaluate((element) => element.getBoundingClientRect().top);
  const header = await page.getByRole('columnheader', { name: 'Name', exact: true }).boundingBox();
  expect(header).not.toBeNull();
  expect(Math.abs((header?.y ?? 0) - top)).toBeLessThan(3);
});

test.describe('touch density', () => {
  test.use({ hasTouch: true });

  test('keeps larger row targets on a coarse pointer device', async ({ page }) => {
    await page.goto('/?story=ui-table--scrollable&theme=light');
    await expect(page.getByRole('row').nth(1)).toHaveCSS('height', '44px');
  });
});
