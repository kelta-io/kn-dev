/** P8.16 the `saved` event of `kn.record-form` (specs/p8/16-reactive-record-forms.md R21–R23, R26). */
import { api, expect, tenantUrlPattern, test } from '../../support/ui';
import { forSlice } from '../../support/slices';
import { dropView, viewPath, type TreeView } from '../../support/tree';

const ACCESS = { recordAccess: { canRead: true, canCreate: true, canEdit: true } };

test.describe('P8.16 the saved event', forSlice('p8/16'), () => {
  test('a create form returns to its parent', async ({ page, data }) => {
    const quotes = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING', required: true },
    ] }, ACCESS);
    const lines = await data.defineCollection({ displayField: 'name', fields: [
      { name: 'name', displayName: 'Name', type: 'STRING', required: true },
      { name: 'quote', displayName: 'Quote', type: 'LOOKUP', referenceTarget: quotes.name },
    ] }, ACCESS);
    const quote = await data.createRecord(quotes, { name: 'Q-1' });
    let view: TreeView | null = null;
    try {
      const name = `acc.new-line-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
      const made = await api(page.request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
        name, displayName: 'New line', active: true, published: true, requiredPermission: null,
        definition: {
          schemaVersion: 1,
          state: {
            quote: { schema: { type: ['string', 'null'], maxLength: 64 }, default: quote },
            newLine: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null },
          },
          sources: {},
          actions: {
            backToQuote: { kind: 'navigate', routeId: 'core.app.record', params: { collection: quotes.name, id: { $state: 'quote' } } },
          },
          nodes: [{
            kind: 'component', id: 'newLine', type: 'kn.record-form', componentVersion: '1.4.0',
            props: {
              collection: lines.name,
              routes: { list: 'core.app.records', detail: 'core.app.record' },
              // R26: the parent is preset from a binding.
              fieldControls: { quote: { value: { $state: 'quote' } } },
              savedState: 'newLine',
            },
            slots: {},
            // R21, R23: the wired action replaces the navigation to `routes.detail`.
            events: { saved: ['backToQuote'] },
          }],
        },
      } } });
      expect(made.status, `new line view: ${made.text.slice(0, 300)}`).toBe(201);
      view = { id: String((made.body.data as { id: unknown }).id), name };

      await page.goto(viewPath(view));
      await page.getByTestId('field-name').fill('Line one');
      const answered = page.waitForResponse((r) => r.request().method() === 'POST' && new URL(r.url()).pathname.endsWith(`/api/${lines.name}`));
      await page.getByTestId('save-button').click();
      const response = await answered;
      expect(response.status()).toBe(201);
      const created = (await response.json()) as { data: { id: string; relationships?: Record<string, { data?: { id?: string } | null }> } };
      expect(created.data.relationships?.quote?.data?.id).toBe(quote);
      await expect(page).toHaveURL(tenantUrlPattern(`/app/o/${quotes.name}/${quote}`));
    } finally {
      await dropView(page.request, view);
    }
  });
});
