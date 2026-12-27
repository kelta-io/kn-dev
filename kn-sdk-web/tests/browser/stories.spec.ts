import AxeBuilder from '@axe-core/playwright';
import { expect, type Page, test } from '@playwright/test';

/**
 * Every story of the catalog, through the built harness under the shell CSP (spec p1/11,
 * Catalog v0):
 * - no CSP or Trusted Types violation and no uncaught error;
 * - no serious or critical axe violation (WCAG 2.0, 2.1, 2.2 A and AA);
 * - visual snapshots, light and dark, for the stories listed in VISUAL.
 */

/** Story ids with a visual baseline: the token sheet and the five blocks (Q18 as amended). */
const VISUAL = new Set<string>([
  'ui-tokens--sheet',
  'blocks-record-list--default',
  'blocks-record-detail--default',
  'blocks-record-form--default',
  'blocks-field-value--every-type',
  'blocks-field-control--every-type',
]);

/** Rules about a whole page, which an isolated component cannot meet. */
const PAGE_RULES = ['region', 'landmark-one-main', 'page-has-heading-one', 'landmark-unique'];

/**
 * A frame that can run nothing (`sandbox=""`, kn.html-document's untrusted HTML): axe's run in it
 * never finishes, since no timer fires where scripting is off, so axe skips it. Its content is not
 * the story's markup; its one rule as an element, `frame-title`, is checked below instead.
 */
const NO_SCRIPT_FRAME = 'iframe[sandbox=""]';

/**
 * The one console error a no-script frame is expected to log: Playwright offers this harness's
 * init script to every frame, and the empty sandbox refuses it. Matched as this exact text, which
 * names `about:srcdoc`; any other error, in that frame or elsewhere, still fails the story.
 */
const SANDBOX_REFUSAL =
  "Blocked script execution in 'about:srcdoc' because the document's frame is sandboxed and the 'allow-scripts' permission is not set.";

async function storyIds(page: Page): Promise<string[]> {
  await page.goto('/');
  const text = await page.locator('#story-index').textContent();
  return JSON.parse(text ?? '[]') as string[];
}

async function open(page: Page, id: string, theme: 'light' | 'dark'): Promise<() => string[]> {
  const problems: string[] = [];
  page.on('pageerror', (error) => problems.push(`uncaught: ${error.message}`));
  page.on('console', (message) => {
    if (message.type() === 'error' && message.text() !== SANDBOX_REFUSAL) {
      problems.push(`console: ${message.text()}`);
    }
  });
  await page.addInitScript(() => {
    document.addEventListener('securitypolicyviolation', (event) => {
      console.error(`CSP violation: ${event.violatedDirective} ${event.blockedURI}`);
    });
  });
  await page.goto(`/?story=${encodeURIComponent(id)}&theme=${theme}`);
  await page.locator('#root > *').first().waitFor({ state: 'attached' });
  // Overlays and toasts settle after their first frame.
  await page.waitForTimeout(250);
  return () => problems;
}

test('the harness lists stories', async ({ page }) => {
  const ids = await storyIds(page);
  expect(ids.length).toBeGreaterThan(0);
  for (const id of VISUAL) {
    if (!ids.includes(id)) {
      test.info().annotations.push({ type: 'pending', description: `no story ${id} yet` });
    }
  }
});

test('no story violates the shell CSP or fails axe', async ({ page }) => {
  test.setTimeout(10 * 60_000);
  const ids = await storyIds(page);
  const failures: string[] = [];
  for (const id of ids) {
    const fresh = await page.context().newPage();
    const problems = await open(fresh, id, 'light');
    const axe = await new AxeBuilder({ page: fresh })
      .withTags(['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'])
      .disableRules(PAGE_RULES)
      .exclude(NO_SCRIPT_FRAME)
      .analyze();
    const serious = axe.violations.filter((v) => v.impact === 'serious' || v.impact === 'critical');
    for (const violation of serious) {
      failures.push(`${id}: axe ${violation.id} (${violation.impact}): ${violation.help}`);
    }
    for (const title of await fresh
      .locator(NO_SCRIPT_FRAME)
      .evaluateAll((frames) => frames.map((f) => (f as HTMLIFrameElement).title))) {
      if (title.trim() === '') {
        failures.push(`${id}: a no-script frame has no title`);
      }
    }
    for (const problem of problems()) {
      failures.push(`${id}: ${problem}`);
    }
    await fresh.close();
  }
  expect(failures, failures.join('\n')).toEqual([]);
});

for (const id of VISUAL) {
  for (const theme of ['light', 'dark'] as const) {
    test(`visual ${id} ${theme}`, async ({ page }) => {
      const ids = await storyIds(page);
      test.skip(!ids.includes(id), `no story ${id} yet`);
      await open(page, id, theme);
      // A story taller than the window would be shot with its sticky bar over the content.
      const height = await page.evaluate(() => document.documentElement.scrollHeight);
      await page.setViewportSize({ width: 1024, height: Math.max(768, height) });
      await expect(page.locator('#root')).toHaveScreenshot(`${id}-${theme}.png`);
    });
  }
}
