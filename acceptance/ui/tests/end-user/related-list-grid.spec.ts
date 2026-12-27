/**
 * P8.15 — the editable line grid of `kn.related-list` (kn-dev spec specs/p8/15-line-grid.md R6,
 * R12, R14, R16, R18, R21; inventory row `shell.related-list-editing`).
 *
 * Kelta Next suite. Each case makes a quote, its lines and a published view of the quote's
 * `kn.record-detail` with one `kn.related-list` over the lines, then drives the grid as a person
 * does. The core's own rules (positions, renumbering, checks, the draft) are kn-ui-core's tests and
 * render fixtures; these prove the writes the server takes. Skipped until the stack builds p8/15.
 *
 * Environment: see ../../support/ui.ts.
 */
import { addLine, cell, dropLineGrid, type LineGrid, lineGrid, openGrid } from '../../support/line-grid';
import { forSlice } from '../../support/slices';
import { api, expect, test } from '../../support/ui';

type Resource = { id: string; attributes: Record<string, unknown>; relationships?: Record<string, { data: unknown }> };

test.describe('P8.15 related list line grid', forSlice('p8/15'), () => {
  let grid: LineGrid | null = null;
  test.afterEach(async ({ request }) => {
    await dropLineGrid(request, grid);
    grid = null;
  });

  test('a line edits in place and saves as one write', async ({ page, request, data }) => {
    grid = await lineGrid(request, data);
    const id = await addLine(request, grid, { name: 'Widget', quantity: 2, position: 1024 });
    await openGrid(page, grid);

    await cell(page, 0, 'name').click();
    await page.getByTestId('field-name').fill('Widget A');
    await page.getByTestId('field-name').press('Tab');
    await page.getByTestId('field-quantity').fill('5');
    // Enter on the row's last editable cell saves both cells in one PATCH.
    const writes: string[] = [];
    page.on('request', (r) => {
      if (r.method() !== 'GET' && new URL(r.url()).pathname.includes(`/api/${grid?.lines.name}`)) writes.push(r.method());
    });
    const saved = page.waitForResponse(
      (r) => r.request().method() === 'PATCH' && new URL(r.url()).pathname.endsWith(`/api/${grid?.lines.name}/${id}`),
    );
    await page.getByTestId('field-quantity').press('Enter');
    const response = await saved;
    expect(response.status()).toBe(200);
    const body = response.request().postDataJSON() as { data: { attributes: Record<string, unknown> } };
    expect(body.data.attributes).toEqual({ name: 'Widget A', quantity: 5 });
    expect(response.request().headers()['if-match']).toBeTruthy();
    await expect(cell(page, 0, 'name')).toContainText('Widget A');
    expect(writes).toEqual(['PATCH']);
  });

  test('a stale line shows a conflict and reloads', async ({ page, request, data }) => {
    grid = await lineGrid(request, data);
    const id = await addLine(request, grid, { name: 'Widget', quantity: 2, position: 1024 });
    await openGrid(page, grid);

    await cell(page, 0, 'quantity').click();
    await page.getByTestId('field-quantity').fill('9');
    // Someone else changes the line meanwhile.
    const other = await api(request, 'PATCH', `/api/${grid.lines.name}/${id}`, {
      data: { type: grid.lines.name, id, attributes: { quantity: 7 } },
    });
    expect(other.status).toBe(200);
    const stale = page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(id));
    await page.getByTestId('field-quantity').press('Enter');
    expect((await stale).status()).toBe(409);
    const dialog = page.getByTestId('record-conflict-dialog');
    await expect(dialog).toBeVisible();
    await dialog.getByRole('button', { name: /reload/i }).click();
    await expect(dialog).toBeHidden();
    await expect(cell(page, 0, 'quantity')).toContainText('7');
  });

  test('a new line is added under the record', async ({ page, request, data }) => {
    grid = await lineGrid(request, data);
    await addLine(request, grid, { name: 'First', quantity: 1, position: 1024 });
    await openGrid(page, grid);

    await page.getByTestId('related-add').click();
    await page.getByTestId('field-name').fill('Second');
    await page.getByTestId('field-name').press('Tab');
    await page.getByTestId('field-quantity').fill('3');
    const created = page.waitForResponse(
      (r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${grid?.lines.name}`),
    );
    await page.getByTestId('field-quantity').press('Enter');
    const response = await created;
    expect(response.status()).toBe(201);
    const sent = response.request().postDataJSON() as { data: Resource };
    // The new line references the record and goes after the last line.
    expect(sent.data.relationships?.quote?.data).toEqual({ type: grid.quotes.name, id: grid.quote });
    expect(sent.data.attributes).toMatchObject({ name: 'Second', quantity: 3 });
    expect(Number(sent.data.attributes.position)).toBeGreaterThan(1024);
    await expect(cell(page, 1, 'name')).toContainText('Second');
  });

  test('a line is added under a bundle', async ({ page, request, data }) => {
    grid = await lineGrid(request, data, { parentField: 'parent', maxDepth: 2 });
    const bundle = await addLine(request, grid, { name: 'Bundle', quantity: 1, position: 1024 });
    await addLine(request, grid, { name: 'Part', quantity: 1, position: 1024 }, bundle);
    await openGrid(page, grid);
    const tree = page.getByRole('treegrid');
    await expect(tree.locator('[aria-level="2"]')).toHaveCount(1);

    await page.getByTestId('related-row-menu-0').click();
    await page.getByRole('menuitem', { name: 'Add under this row' }).click();
    await page.getByTestId('field-name').fill('Second part');
    await page.getByTestId('field-name').press('Tab');
    const created = page.waitForResponse(
      (r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${grid?.lines.name}`),
    );
    // R24: Enter saves from the row's last editable cell.
    await page.getByTestId('field-quantity').press('Enter');
    const response = await created;
    expect(response.status()).toBe(201);
    const sent = response.request().postDataJSON() as { data: Resource };
    expect(sent.data.relationships?.parent?.data).toEqual({ type: grid.lines.name, id: bundle });
    expect(sent.data.relationships?.quote?.data).toEqual({ type: grid.quotes.name, id: grid.quote });
    await expect(tree.locator('[aria-level="2"]')).toHaveCount(2);
  });

  test('a line is deleted after a confirmation', async ({ page, request, data }) => {
    grid = await lineGrid(request, data);
    const id = await addLine(request, grid, { name: 'Gone', quantity: 1, position: 1024 });
    await addLine(request, grid, { name: 'Kept', quantity: 1, position: 2048 });
    await openGrid(page, grid);

    await page.getByTestId('related-row-menu-0').click();
    await page.getByRole('menuitem', { name: 'Delete' }).click();
    const deleted = page.waitForResponse((r) => r.request().method() === 'DELETE' && r.url().includes(id));
    await page.getByTestId('related-delete-confirm').click();
    expect((await deleted).status()).toBe(204);
    await expect(cell(page, 0, 'name')).toContainText('Kept');
    expect((await api(request, 'GET', `/api/${grid.lines.name}/${id}`)).status).toBe(404);
  });

  test('lines reorder by keyboard', async ({ page, request, data }) => {
    grid = await lineGrid(request, data);
    const first = await addLine(request, grid, { name: 'One', quantity: 1, position: 1024 });
    const second = await addLine(request, grid, { name: 'Two', quantity: 1, position: 2048 });
    await openGrid(page, grid);

    // The row menu is a button: Enter opens it, the arrows choose Move down, Enter runs it.
    await page.getByTestId('related-row-menu-0').focus();
    await page.keyboard.press('Enter');
    await expect(page.getByRole('menuitem', { name: 'Move down' })).toBeVisible();
    await page.getByRole('menuitem', { name: 'Move down' }).focus();
    const moved = page.waitForResponse((r) => r.request().method() === 'PATCH' && r.url().includes(first));
    await page.keyboard.press('Enter');
    const response = await moved;
    expect(response.status()).toBe(200);
    const position = (response.request().postDataJSON() as { data: Resource }).data.attributes.position;
    expect(Number(position)).toBeGreaterThan(2048);
    await expect(cell(page, 0, 'name')).toContainText('Two');
    await expect(cell(page, 1, 'name')).toContainText('One');
    const stored = await api(request, 'GET', `/api/${grid.lines.name}?sort=position&filter[quote][eq]=${grid.quote}`);
    expect((stored.body.data as Resource[]).map((row) => row.id)).toEqual([second, first]);
  });

  test('totals count rows beyond the page', async ({ page, request, data }) => {
    grid = await lineGrid(request, data, {
      limit: 2,
      totals: [{ measure: 'sum', field: 'quantity' }, { measure: 'count' }],
    });
    for (const [index, quantity] of [2, 3, 5].entries()) {
      await addLine(request, grid, { name: `Line ${index + 1}`, quantity, position: 1024 * (index + 1) });
    }
    await openGrid(page, grid);
    await expect(page.getByTestId(/^related-row-\d+$/)).toHaveCount(2);
    // One `_aggregate` over every line, not the page shown.
    const totals = page.getByTestId('related-totals');
    await expect(totals).toContainText('3 rows');
    await expect(totals).toContainText('10');
  });
});
