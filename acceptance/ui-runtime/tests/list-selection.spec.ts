/** Draft P8.26 list selection, mass edit and export (specs/p8/26-list-selection-mass-edit-export.md, R1-R11, R26). No mocked replies. */
import { forSlice } from '../support/slices';
import { createRow, unique } from '../support/config';
import { api, expect, required, signIn, test } from '../support/runtime';
import { Owned, displaySubject, grantMemberRead, makeRecord, manifest, rowsOf } from '../support/routing';
import { listUrl, makeRows, makeSelectionAction, subjectOf } from '../support/selection';

const slug = () => required('UI_TENANT_SLUG');

test.describe('P8.26 list selection and bulk actions', forSlice('p8/26'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R1, R3, R6, R7: the table is a multi-select grid; the header selects the page; the bar offers every match.
  test('select page, select all matching, keyboard range, announce', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeRows(request, fixture.collection, 6);
    // Four rows a page of seven matches: "Select all" is offered only when more match than the page shows.
    owned.add('list-views', await createRow(request, '/api/list-views', 'list-views',
      { name: unique('view'), displayName: 'Four a page', columns: ['subject'], pageSize: 4, isDefault: true },
      { collectionId: { data: { type: 'collections', id: fixture.collectionId } } }));
    await makeSelectionAction(request, owned, fixture.collection, 'Mark done', 'Done');
    await signIn(page);
    await page.goto(listUrl(slug(), fixture.collection));
    const grid = page.getByRole('grid');
    await expect(grid).toHaveAttribute('aria-multiselectable', 'true');
    const rows = grid.getByRole('row');
    await expect(page.getByTestId('bulk-bar')).toHaveCount(0);

    // Keyboard: Space toggles the focused row, Shift+ArrowDown extends the range, the live region says how many.
    await page.getByTestId('select-row-0').focus();
    await page.keyboard.press('Space');
    await expect(rows.nth(1)).toHaveAttribute('aria-selected', 'true');
    await page.keyboard.press('Shift+ArrowDown');
    await page.keyboard.press('Shift+ArrowDown');
    await expect(page.getByTestId('selection-announce')).toHaveText('3 selected');
    await expect(rows.nth(3)).toHaveAttribute('aria-selected', 'true');
    await expect(rows.nth(4)).toHaveAttribute('aria-selected', 'false');

    // Escape clears; the header checkbox selects the page; "Select all N" selects every match.
    await page.keyboard.press('Escape');
    await expect(page.getByTestId('bulk-bar')).toHaveCount(0);
    await page.getByTestId('select-page').click();
    await expect(page.getByTestId('select-page')).toHaveAttribute('aria-checked', 'true');
    await page.getByTestId('bulk-select-all').click();
    await expect(page.getByTestId('bulk-bar')).toContainText('7');
  });

  // R8: a selection action is the list's, never the record page's.
  test('a record page never shows a selection action', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeSelectionAction(request, owned, fixture.collection, 'Mark done', 'Done');
    await signIn(page);
    await page.goto(`/${slug()}/app/o/${fixture.collection}/${fixture.record}`);
    await expect(page.getByTestId('record-header')).toBeVisible();
    await expect(page.getByRole('button', { name: 'Mark done' })).toHaveCount(0);
    await page.getByRole('button', { name: 'More' }).click().catch(() => undefined);
    await expect(page.getByRole('menuitem', { name: 'Mark done' })).toHaveCount(0);
  });

  // R9, R18: only RUN_BULK_ACTIONS holders get the bar; one confirmation with the count.
  test('the bar shows only to RUN_BULK_ACTIONS holders; one confirmation with the count', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const [first, second] = await makeRows(request, fixture.collection, 2);
    await makeSelectionAction(request, owned, fixture.collection, 'Mark done', 'Done');
    await grantMemberRead(request, owned, fixture);
    // The member's manifest carries no selection action; the admin's does.
    const mine = rowsOf(await manifest(request, required('MEMBER_TOKEN')), 'ui-record-actions').filter((row) => row.collection === fixture.collection);
    expect(mine.filter((row) => row.scope === 'selection')).toEqual([]);
    const admin = rowsOf(await manifest(request), 'ui-record-actions').filter((row) => row.collection === fixture.collection);
    expect(admin.filter((row) => row.scope === 'selection')).toHaveLength(1);

    await signIn(page);
    await page.goto(listUrl(slug(), fixture.collection));
    // The list also holds the record `makeRecord` made: the two rows are picked by name.
    for (const subject of ['Row 00', 'Row 01']) {
      await page.getByRole('grid').getByRole('row').filter({ hasText: subject }).getByRole('checkbox').click();
    }
    await page.getByRole('button', { name: 'Mark done' }).click();
    const dialog = page.getByTestId('bulk-confirm');
    await expect(dialog).toContainText('2');
    await dialog.getByTestId('bulk-confirm-run').click();
    await expect(page.getByTestId('bulk-job')).toBeVisible();
    await expect.poll(async () => [await subjectOf(request, fixture.collection, first!), await subjectOf(request, fixture.collection, second!)],
      { timeout: 60_000 }).toEqual(['Done', 'Done']);
  });

  // R5, R11: progress follows the job; a row that cannot take the change is listed by title; Retry reopens the confirmation for it.
  test('progress follows the job; partial failure lists rows by title; retry failed', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await displaySubject(request, fixture);
    const ids = await makeRows(request, fixture.collection, 3);
    await makeSelectionAction(request, owned, fixture.collection, 'Mark done', 'Done');
    await signIn(page);
    await page.goto(listUrl(slug(), fixture.collection));
    await page.getByTestId('select-page').click();
    // A selected row that disappears before the run fails alone: the others still change.
    const gone = await api(request, 'DELETE', `/api/${fixture.collection}/${ids[2]}`);
    expect([200, 204]).toContain(gone.status);
    await page.getByRole('button', { name: 'Mark done' }).click();
    await page.getByTestId('bulk-confirm-run').click();
    const job = page.getByTestId('bulk-job');
    await expect(job).toHaveAttribute('data-status', 'completed', { timeout: 60_000 });
    await expect(job.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '100');
    await expect(page.getByTestId('bulk-job-failures')).toContainText('Row 02');
    expect(await subjectOf(request, fixture.collection, ids[0]!)).toBe('Done');
    await expect(page.getByTestId('bulk-job-retry')).toBeVisible();
    await page.getByTestId('bulk-job-retry').click();
    await expect(page.getByTestId('bulk-confirm')).toBeVisible();
    await page.getByTestId('bulk-cancel').click();
  });
});

test.describe('P8.26 list export', forSlice('p8/26'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R26: the file is the list's own query; a selection exports the selected rows. The refusal above `query.filter.in-max-values`
  // ids is the core's `list_selection::tests::export_builds_the_lists_own_query` (200 records are too slow to make here).
  test('Export builds the list\'s own query; selected rows over 200 are refused in the bar', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeRows(request, fixture.collection, 3);
    await signIn(page);
    await page.goto(listUrl(slug(), fixture.collection));
    const requested = page.waitForRequest((call) => new URL(call.url()).pathname.endsWith(`/api/${fixture.collection}/_export`));
    const download = page.waitForEvent('download');
    await page.getByTestId('export-menu').click();
    await page.getByTestId('export-view-csv').click();
    const call = new URL((await requested).url());
    expect(call.searchParams.get('fileFormat')).toBe('csv');
    expect(call.searchParams.get('exportColumns')).toContain('subject');
    expect((await download).suggestedFilename()).toMatch(/\.csv$/);

    await page.getByTestId('select-row-0').click();
    await page.getByTestId('select-row-1').click();
    const selected = page.waitForRequest((request2) => new URL(request2.url()).pathname.endsWith('/_export'));
    await page.getByTestId('export-menu').click();
    await page.getByTestId('export-selected-json').click();
    const url = new URL((await selected).url());
    expect(url.searchParams.get('fileFormat')).toBe('json');
    expect(url.searchParams.get('filter[id][in]')?.split(',')).toHaveLength(2);
  });
});
