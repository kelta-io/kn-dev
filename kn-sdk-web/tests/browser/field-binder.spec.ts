import AxeBuilder from '@axe-core/playwright';
import { expect, test } from '@playwright/test';

/**
 * The field binder in a real browser (kn-dev spec p8/40 R37, R38): its code loads when it is first
 * opened, axe passes with the tree and the editor open, and the keyboard alone chooses a field. The
 * closed stories are checked with every other one in `stories.spec.ts`.
 */
const PAGE_RULES = ['region', 'landmark-one-main', 'page-has-heading-one', 'landmark-unique'];
const story = (name: string) => `/?story=blocks-field-binder--${name}`;

test('loads on first open', async ({ page }) => {
  // By its chunk's name: an icon of a row is a chunk too, and loads when it is drawn.
  const pickers: string[] = [];
  page.on('request', (request) => {
    if (/\/FieldPicker-[^/]+\.js$/.test(new URL(request.url()).pathname)) pickers.push(request.url());
  });
  await page.goto(story('single'));
  await expect(page.getByTestId('field-binder-chip')).toBeVisible();
  await page.waitForLoadState('networkidle');
  expect(pickers).toEqual([]);
  await page.getByTestId('field-binder-chip').click();
  await expect(page.getByTestId('field-binder-tree')).toBeVisible();
  await expect.poll(() => pickers.length).toBe(1);
  await page.keyboard.press('Escape');
  await page.getByTestId('field-binder-chip').click();
  await expect(page.getByTestId('field-binder-tree')).toBeVisible();
  expect(pickers).toHaveLength(1);
});

for (const theme of ['light', 'dark']) {
  test(`axe passes with the tree and the editor open, ${theme}`, async ({ page }) => {
    const serious = async () => {
      const result = await new AxeBuilder({ page }).disableRules(PAGE_RULES).analyze();
      return result.violations
        .filter((item) => item.impact === 'serious' || item.impact === 'critical')
        .map((item) => `${item.id}: ${item.nodes.map((node) => node.html).join(' ')}`);
    };
    await page.goto(`${story('single')}&theme=${theme}`);
    await page.getByTestId('field-binder-chip').click();
    await page.getByTestId('field-binder-toggle-owner').click();
    await expect(page.getByTestId('field-binder-row-owner.email')).toBeVisible();
    // The popover's fade would be read as low contrast.
    await page.waitForTimeout(250);
    expect(await serious()).toEqual([]);

    await page.goto(`${story('values')}&theme=${theme}`);
    await page.getByTestId('field-binder-chip-1').click();
    await expect(page.getByTestId('formula-expression')).toBeVisible();
    await page.waitForTimeout(250);
    expect(await serious()).toEqual([]);
  });
}

test('the keyboard alone opens a relationship and chooses its field', async ({ page }) => {
  await page.goto(story('single'));
  await page.getByTestId('field-binder-chip').focus();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('field-binder-search')).toBeFocused();
  await page.keyboard.type('owner.email');
  await expect(page.getByTestId('field-binder-row-owner.email')).toBeVisible();
  await page.keyboard.press('Enter');
  await expect(page.getByTestId('story-value')).toHaveText('"owner.email"');
  await expect(page.getByTestId('field-binder-chip')).toBeFocused();
});
