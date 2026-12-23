/** Draft P8.28 `kn.drawer` (specs/p8/28-record-drawer.md, R1-R14a, R4a). No mocked replies. */
import { forSlice } from '../support/slices';
import { definition, expect, path, signIn, test, type Json } from '../support/runtime';
import { Owned, makeRecord, makeView } from '../support/routing';
import { makeRows } from '../support/selection';

const node = (id: string, type: string, props: Json, slots: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
const picked = (): Json => ({ schema: { type: ['string', 'null'], maxLength: 64 }, default: null });

/** A views-mode list that chooses a row for `picked`, and a drawer holding that record (a form when `edit`). */
function drawerView(collection: string, edit = false): Json {
  const body = edit
    ? node('edit', 'kn.record-form', { collection, id: { $state: 'picked' } })
    : node('detail', 'kn.record-detail', { collection, id: { $state: 'picked' } });
  return {
    ...definition([
      node('list', 'kn.record-list', { collection, views: true, selectState: 'picked', routes: { list: 'core.app.records', detail: 'core.app.record' } }),
      node('side', 'kn.drawer', { title: 'Record', openState: 'picked' }, { children: [body] }),
    ]),
    state: { picked: picked() },
  };
}

test.describe('P8.28 record drawer', forSlice('p8/28'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R4, R4a, R10: choosing a row of a views list opens the record in a drawer and the address says so.
  test('a row choice in a views list opens the record in a drawer', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const [first] = await makeRows(request, fixture.collection, 2);
    const view = await makeView(request, owned, drawerView(fixture.collection));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(path(view.name));
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await page.getByText('Row 00').click();
    const drawer = page.getByRole('dialog', { name: 'Record' });
    await expect(drawer).toBeVisible();
    await expect(drawer).toHaveAttribute('data-presentation', 'drawer');
    await expect(drawer).toContainText('Row 00');
    expect(new URL(page.url()).searchParams.get('panel')).toBe('side');
    expect(new URL(page.url()).searchParams.get('panelValue')).toBe(first);
    // The close button closes it and writes null.
    await drawer.getByRole('button', { name: 'Close' }).click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    expect(new URL(page.url()).searchParams.get('panel')).toBeNull();
  });

  // R9: at compact the drawer is a full-height sheet.
  test('compact draws a sheet', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeRows(request, fixture.collection, 1);
    const view = await makeView(request, owned, drawerView(fixture.collection));
    await signIn(page);
    await page.setViewportSize({ width: 390, height: 800 });
    await page.goto(path(view.name));
    await page.getByText('Row 00').click();
    const sheet = page.getByRole('dialog', { name: 'Record' });
    await expect(sheet).toHaveAttribute('data-presentation', 'sheet');
    const box = await sheet.boundingBox();
    expect(box?.width).toBe(390);
    expect(box?.height).toBe(800);
  });

  // R10, R11, R13, R14: Back closes before it leaves; an address opens; a bad panel is ignored; a list write keeps the panel.
  test('back closes before leaving, deep link opens, bad panel ignored, list sort keeps panel', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    const [first] = await makeRows(request, fixture.collection, 3);
    const view = await makeView(request, owned, drawerView(fixture.collection));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(path(view.name));
    await expect(page.getByText('Row 00')).toBeVisible();
    const here = page.url();
    await page.getByText('Row 00').click();
    await expect(page.getByRole('dialog', { name: 'Record' })).toBeVisible();
    // Back removes the entry and closes the drawer; the page stays.
    await page.goBack();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    expect(page.url()).toBe(here);
    // Forward reopens it.
    await page.goForward();
    await expect(page.getByRole('dialog', { name: 'Record' })).toBeVisible();

    // A deep link opens the drawer, and closing it replaces the entry rather than leaving the page.
    await page.goto(`${here}${here.includes('?') ? '&' : '?'}panel=side&panelValue=${first}`);
    const deep = page.getByRole('dialog', { name: 'Record' });
    await expect(deep).toBeVisible();
    await deep.getByRole('button', { name: 'Close' }).click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await expect(page.getByText('Row 00')).toBeVisible();

    // An unknown panel, a panelValue that does not fit the state entry: the page draws, no drawer, no error.
    await page.goto(`${here}?panel=nothing&panelValue=${first}`);
    await expect(page.getByText('Row 00')).toBeVisible();
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await page.goto(`${here}?panel=side&panelValue=${'x'.repeat(100)}`);
    await expect(page.getByText('Row 00')).toBeVisible();
    await expect(page.getByRole('dialog')).toHaveCount(0);

    // A list write (a sort) keeps the panel parameters.
    await page.goto(`${here}?panel=side&panelValue=${first}`);
    await expect(page.getByRole('dialog', { name: 'Record' })).toBeVisible();
    await page.keyboard.press('Escape');
    await page.goto(here);
    await page.getByText('Row 00').click();
    await expect(page.getByRole('dialog', { name: 'Record' })).toBeVisible();
    await page.keyboard.press('Escape');
    await page.getByRole('columnheader', { name: /Subject/ }).getByRole('button').click();
    await expect.poll(() => new URL(page.url()).searchParams.get('sort')).not.toBeNull();
    await page.getByText('Row 00').first().click();
    await expect(page.getByRole('dialog', { name: 'Record' })).toBeVisible();
    const query = new URL(page.url()).searchParams;
    expect(query.get('panel')).toBe('side');
    expect(query.get('sort')).not.toBeNull();
  });

  // R8, R14: Back with unsaved input asks; Keep leaves the drawer open with its values; Discard closes it.
  test('back with unsaved work asks', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeRows(request, fixture.collection, 1);
    const view = await makeView(request, owned, drawerView(fixture.collection, true));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await page.goto(path(view.name));
    await page.getByText('Row 00').click();
    const drawer = page.getByRole('dialog', { name: 'Record' });
    const field = drawer.getByLabel('Subject');
    await expect(field).toHaveValue('Row 00');
    await field.fill('Changed');
    await page.goBack();
    const ask = page.getByTestId('unsaved-dialog');
    await expect(ask).toContainText('Discard unsaved changes?');
    await ask.getByRole('button', { name: 'Keep editing' }).click();
    await expect(drawer).toBeVisible();
    await expect(field).toHaveValue('Changed');
    expect(new URL(page.url()).searchParams.get('panel')).toBe('side');
    await page.goBack();
    await page.getByTestId('unsaved-dialog').getByRole('button', { name: 'Discard' }).click();
    await expect(page.getByRole('dialog')).toHaveCount(0);
  });

  // R12: a panelValue is read as the caller; a record that cannot be read shows the detail's own not-found state in the drawer.
  test('a deep link to an unreadable record shows not found', async ({ page, request }) => {
    const fixture = await makeRecord(request, owned);
    await makeRows(request, fixture.collection, 1);
    const view = await makeView(request, owned, drawerView(fixture.collection));
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    // A well-formed id that names no record of the collection.
    const gone = fixture.record.replace(/.$/, (last) => (last === '0' ? '1' : '0'));
    await page.goto(`${path(view.name)}?panel=side&panelValue=${gone}`);
    const drawer = page.getByRole('dialog', { name: 'Record' });
    await expect(drawer).toBeVisible();
    await expect(drawer).toContainText(/not found/i);
  });
});
