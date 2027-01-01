import AxeBuilder from '@axe-core/playwright';
import { expect, type Page, test } from '@playwright/test';

/** The schedule screens by keyboard, and on a phone (kn-dev spec p11/06 R27–R30). */
const open = async (page: Page, story: string): Promise<void> => {
  await page.goto(`/?story=${encodeURIComponent(`blocks-report-schedule--${story}`)}&theme=light`);
};
const id = (part: string): string => `kn-report-schedule-${part}`;

/** Tabs until `testId` has the focus, as a person would. */
async function tabTo(page: Page, testId: string): Promise<void> {
  for (let n = 0; n < 80; n += 1) {
    const at = await page.evaluate(() => document.activeElement?.getAttribute('data-testid'));
    if (at === testId) return;
    await page.keyboard.press('Tab');
  }
  throw new Error(`${testId} is not in the tab order`);
}

test('a schedule is made by keyboard alone', async ({ page }) => {
  await open(page, 'new');
  await expect(page.getByTestId(id('next')).getByRole('listitem')).toHaveCount(3);
  await tabTo(page, id('every'));
  await page.keyboard.type('Every month');
  await expect(page.getByTestId(id('day'))).toBeVisible();
  await tabTo(page, id('add'));
  await page.keyboard.type('cleo');
  await expect(page.getByRole('option', { name: /Cleo/ })).toBeVisible();
  await page.keyboard.press('ArrowDown');
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(id('cannot-open'))).toContainText('Cleo Nkemelu');
  await tabTo(page, id('leave-out'));
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(id('recipient'))).toHaveCount(1);
  // The focus went to the list, not to the top of the page.
  await expect(page.getByTestId(id('recipients'))).toBeFocused();
  await tabTo(page, 'kn-report-schedule-data-own');
  await page.keyboard.press('ArrowDown');
  await expect(page.getByTestId('kn-report-schedule-data-copy')).toBeChecked();
  await tabTo(page, id('start'));
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(id('confirm'))).toBeVisible();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId(id('confirm'))).toBeHidden();
  await expect(page.getByTestId(id('start'))).toBeFocused();
});

test('a run opens and closes by keyboard', async ({ page }) => {
  await open(page, 'runs');
  const run = page.getByTestId(id('run')).first().getByRole('button');
  await run.focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(id('delivery'))).toHaveCount(2);
  await page.keyboard.press('Enter');
  await expect(page.getByTestId(id('delivery'))).toHaveCount(0);
});

for (const story of ['new', 'full', 'runs', 'scheduled', 'workspace']) {
  test(`${story} fits a phone`, async ({ page }) => {
    await page.setViewportSize({ width: 375, height: 812 });
    await open(page, story);
    if (story === 'new' || story === 'full') {
      await expect(page.getByTestId(id('picture')).locator('[data-component="kn.chart"]')).toBeVisible();
    } else {
      await page.getByRole('button').first().waitFor();
    }
    const wide = await page.evaluate(() => {
      const { scrollWidth, clientWidth } = document.documentElement;
      if (scrollWidth <= clientWidth) return [];
      return [...document.querySelectorAll<HTMLElement>('[data-testid]')]
        .filter((element) => element.getBoundingClientRect().right > clientWidth + 1)
        .map((element) => element.dataset.testid);
    });
    expect(wide).toEqual([]);
    // The stories are looked at in a wide window elsewhere; the phone's layout is its own.
    const axe = await new AxeBuilder({ page })
      .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
      .analyze();
    expect(axe.violations.filter(({ impact }) => impact === 'serious' || impact === 'critical')).toEqual([]);
  });
}
