/**
 * P8.14: icons, value formats and display rules on the default record page and list
 * (specs/p8/14-icons-value-display.md R10, R11, R20–R24). The icon cases (PR 1) wait for
 * `forSlice('p8/14')`, the format and display cases (PR 2) for `forSlice('p8/14b')` (spec §9). The
 * admin's locale is the stack's `users.locale.default` (`en_US`), so the texts are en-US.
 */
import type { Locator, Page } from '@playwright/test';
import { api, expect, test } from '../../support/ui';
import { RecordDetailPage, RecordListPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };
const COUNTRIES = [
  { value: 'DE', label: 'Germany', icon: 'flag:de' },
  { value: 'FR', label: 'France', icon: 'flag:fr' },
];
const FIELDS = [
  { name: 'title', displayName: 'Title', type: 'STRING', required: true },
  {
    name: 'amount',
    displayName: 'Amount',
    type: 'MONEY',
    display: {
      format: { kind: 'currency', accounting: true },
      rules: [{ when: 'AMOUNT(amount) < 0', icon: 'arrow-down', tone: 'danger' }],
    },
  },
  { name: 'country', displayName: 'Country', type: 'PICKLIST', picklist: { values: COUNTRIES } },
  { name: 'origin', displayName: 'Origin', type: 'STRING', display: { valueIcon: 'flag' } },
];

/** PR 1's fields: no `display` member (PR 2's). */
const ICON_FIELDS = [
  { name: 'title', displayName: 'Title', type: 'STRING', required: true },
  { name: 'country', displayName: 'Country', type: 'PICKLIST', picklist: { values: COUNTRIES } },
];

/** The value beside a label in the default page's Details list (`field-values`, a `dl`). */
function valueOf(page: Page, label: string): Locator {
  return page.getByTestId('field-values').locator('dt', { hasText: new RegExp(`^${label}$`) }).locator('xpath=following-sibling::dd[1]');
}

test.describe('P8.14 icons', forSlice('p8/14'), () => {
  test('a country picklist shows flags', async ({ page, data }) => {
    // R7, R11: a picklist value's flag, from the shell's own origin.
    const collection = await data.defineCollection({ displayField: 'title', fields: ICON_FIELDS }, ACCESS);
    const id = await data.createRecord(collection, { title: 'Order', country: 'DE' });
    await new RecordDetailPage(page).goto(collection.name, id);
    const country = valueOf(page, 'Country');
    await expect(country).toContainText('Germany');
    const flag = country.locator('img[data-icon="flag:de"]');
    await expect(flag).toBeVisible();
    expect(new URL(String(await flag.getAttribute('src')), page.url()).origin).toBe(new URL(page.url()).origin);
  });

  test('the record header shows the collection icon', async ({ page, data }) => {
    // R10
    const collection = await data.defineCollection({ displayField: 'title', icon: 'briefcase', fields: ICON_FIELDS }, ACCESS);
    const id = await data.createRecord(collection, { title: 'Order' });
    await new RecordDetailPage(page).goto(collection.name, id);
    await expect(page.getByTestId('record-header').locator('[data-icon="briefcase"]')).toBeVisible();
  });
});

test.describe('P8.14 value formats and display', forSlice('p8/14b'), () => {
  test('a money field shows its format', async ({ page, data }) => {
    // R20 and P10/03 R34: use the record currency and render a negative in parentheses.
    const collection = await data.defineCollection({ displayField: 'title', fields: FIELDS }, ACCESS);
    const id = await data.createRecord(collection, { title: 'Refund', amount: { amount: '-1234.50', currency: 'EUR' } });
    await new RecordDetailPage(page).goto(collection.name, id);
    await expect(valueOf(page, 'Amount')).toContainText('(€1,234.50)');
  });

  test('a rule gives a negative amount its icon and tone', async ({ page, data }) => {
    // R22, R23: the first true rule's icon and tone, drawn as a tone badge with the text.
    const collection = await data.defineCollection({ displayField: 'title', fields: FIELDS }, ACCESS);
    const negative = await data.createRecord(collection, { title: 'Refund', amount: { amount: '-10.00', currency: 'EUR' } });
    const positive = await data.createRecord(collection, { title: 'Sale', amount: { amount: '10.00', currency: 'EUR' } });
    const detail = new RecordDetailPage(page);

    await detail.goto(collection.name, negative);
    const amount = valueOf(page, 'Amount');
    await expect(amount.locator('[data-tone="danger"]')).toBeVisible();
    await expect(amount.locator('[data-icon="arrow-down"]')).toBeVisible();
    await expect(amount).toContainText('(€10.00)');

    await detail.goto(collection.name, positive);
    await expect(valueOf(page, 'Amount').locator('[data-tone]')).toHaveCount(0);
    // The cell's own edit button draws a pencil; the value itself has no icon.
    await expect(valueOf(page, 'Amount').locator('[data-icon]:not([data-icon="pencil"])')).toHaveCount(0);
  });

  test('a string bound to its flag shows it', async ({ page, data }) => {
    // R21: `valueIcon: flag` reads the value as a country code.
    const collection = await data.defineCollection({ displayField: 'title', fields: FIELDS }, ACCESS);
    const id = await data.createRecord(collection, { title: 'Order', origin: 'fr' });
    await new RecordDetailPage(page).goto(collection.name, id);
    await expect(valueOf(page, 'Origin').locator('img[data-icon="flag:fr"]')).toBeVisible();
  });

  test('a list column\'s display overrides the field\'s', async ({ page, request, data }) => {
    // R24: the default list view's column display replaces the field's format, member by member.
    const collection = await data.defineCollection({ displayField: 'title', fields: FIELDS }, ACCESS);
    await data.createRecord(collection, { title: 'Big deal', amount: { amount: '1234567.00', currency: 'EUR' } });
    const view = await api(request, 'POST', '/api/list-views', {
      data: {
        type: 'list-views',
        attributes: {
          name: `acc-p814-${Date.now()}`,
          displayName: 'Compact',
          isDefault: true,
          columns: ['title', 'amount'],
          columnDisplay: { amount: { format: { kind: 'currency', notation: 'compact' } } },
        },
        relationships: { collectionId: { data: { type: 'collections', id: collection.id } } },
      },
    });
    expect(view.status, view.text.slice(0, 300)).toBe(201);
    try {
      const list = RecordListPage.app(page, collection.name);
      await list.goto();
      await expect(list.rows.filter({ hasText: 'Big deal' })).toContainText('€1.2M');
    } finally {
      await api(request, 'DELETE', `/api/list-views/${String((view.body.data as { id: string }).id)}`);
    }
  });
});
