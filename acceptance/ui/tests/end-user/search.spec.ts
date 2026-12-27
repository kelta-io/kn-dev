/**
 * P2.32 — search in the end-user app (kn-dev spec specs/p2/32-search.md → §9.10; R15, R16, C13).
 * Draft contract: not implemented, not runtime evidence. The palette case assumes slice 22's
 * palette takes a record result group (spec A11).
 *
 * Environment: see ../../support/ui.ts.
 */
import { api, eventually, expect, isRecord, requireSlices, tenantPath, test, uniqueName, waitForContentReady } from '../../support/ui';
import { forSlice } from '../../support/slices';

/** Waits until the API finds `term`, so a browser case tests the page and not index lag. */
async function indexed(request: Parameters<typeof api>[0], term: string, count: number): Promise<void> {
  await eventually(`"${term}" is indexed`, async () => {
    const reply = await api(request, 'GET', `/api/_search?filter[text]=${term}&page[size]=100`);
    return isRecord(reply.body) && Array.isArray(reply.body.data) && reply.body.data.length === count;
  });
}

function word(): string {
  return uniqueName('w').replace(/[^a-z0-9]/gi, '').toLowerCase();
}

test.describe('Search', forSlice('p2/32'), () => {
  requireSlices('07');

  test('the palette finds a record and opens it', async ({ page, request, data }) => {
    const collection = await data.titledCollection({ canRead: true, canCreate: true });
    const term = word();
    const id = await data.createRecord(collection, { title: `Palette ${term}` });
    await indexed(request, term, 1);

    let searches = 0;
    page.on('request', (sent) => {
      if (sent.url().includes('/api/_search')) searches += 1;
    });
    await page.clock.install();
    await page.goto(tenantPath('/app'));
    // The palette's button and its shortcut mount together: wait for the shell before the key.
    await expect(page.getByRole('banner').getByRole('button', { name: 'Search pages' })).toBeVisible();
    await page.keyboard.press('ControlOrMeta+k');
    const input = page.getByRole('combobox');
    await expect(input).toBeFocused();
    // Exercise native input changes with the browser clock paused, so emulated keyboard timing
    // cannot turn the 300 ms debounce window into a race. The requests still reach the real API.
    const pauseAt = await page.evaluate(() => Date.now() + 1_000);
    await page.clock.pauseAt(pauseAt);
    try {
      await input.fill(term.slice(0, 5));
      await expect(input).toHaveValue(term.slice(0, 5));
      await page.clock.runFor(200);
      expect(searches, 'the first edit has not settled').toBe(0);
      await input.fill(term);
      await expect(input).toHaveValue(term);
      await page.clock.runFor(299);
      expect(searches, 'the second edit resets the 300 ms debounce').toBe(0);
    } finally {
      await page.clock.resume();
    }
    await expect(page.getByRole('group', { name: collection.displayName }).getByRole('option', { name: new RegExp(term) })).toBeVisible();
    expect(searches, 'both edits are debounced to one search').toBe(1);
    await expect(page.getByRole('link', { name: /all results/i })).toHaveAttribute('href', new RegExp(`/app/search\\?q=${term}`));
    await page.getByRole('option', { name: new RegExp(term) }).click();

    await expect(page).toHaveURL(new RegExp(`/app/o/${collection.name}/${id}`));
  });

  test('the results page groups hits by collection', async ({ page, request, data }) => {
    const [first, second] = [
      await data.titledCollection({ canRead: true, canCreate: true }),
      await data.titledCollection({ canRead: true, canCreate: true }),
    ];
    const term = word();
    await data.createRecord(first, { title: `One ${term}` });
    await data.createRecord(second, { title: `Two ${term}` });
    await indexed(request, term, 2);

    await page.goto(tenantPath(`/app/search?q=${term}`));
    const groups = page.getByRole('region');
    await waitForContentReady(page, groups.first());

    await expect(page.getByRole('region', { name: first.displayName }).getByRole('link', { name: new RegExp(`One ${term}`) })).toBeVisible();
    await expect(page.getByRole('region', { name: second.displayName }).getByRole('link', { name: new RegExp(`Two ${term}`) })).toBeVisible();

    await page.getByRole('searchbox').fill(`${word()}`);
    await expect(page.getByRole('link', { name: new RegExp(`One ${term}`) })).toHaveCount(0);
  });

  test('a failed search says so', async ({ page }) => {
    await page.route('**/api/_search?**', (route) => route.fulfill({
      status: 503,
      contentType: 'application/vnd.api+json',
      body: JSON.stringify({ errors: [{ status: '503', code: 'DATABASE_BUSY', title: 'Busy' }] }),
    }));

    await page.goto(tenantPath(`/app/search?q=${word()}`));

    await expect(page.getByRole('alert')).toBeVisible();
    await expect(page.getByText(/no results/i)).toHaveCount(0);

    await page.keyboard.press('ControlOrMeta+k');
    await page.getByRole('combobox').fill(word());
    await expect(page.getByRole('dialog').getByRole('alert')).toBeVisible();
    await expect(page.getByRole('dialog').getByText(/no results/i)).toHaveCount(0);
  });
});
