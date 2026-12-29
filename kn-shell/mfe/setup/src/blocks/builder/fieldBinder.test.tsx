// kn-dev spec p8/40 R30 in the builder: an annotated prop is picked from the page's collection, a
// data source's fields from its own, and `visibleWhen` has a control.
import type { ViewDefinition } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { Canvas } from './Canvas.tsx';
import { Inspector } from './Inspector.tsx';
import { recordAround } from './recordPage.ts';
import { ViewBuilder } from './ViewBuilder.tsx';

const component = (id: string, type: string, props: object, slots: object = {}, more: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots,
  events: {},
  ...more,
});
const PAGE = {
  schemaVersion: 1,
  state: {},
  sources: { lines: { kind: 'query', collection: 'lines', select: ['sku'], sort: ['-sku'], pageSize: 5 } },
  actions: {},
  nodes: [
    component(
      'record',
      'kn.record-detail',
      { collection: 'orders', id: { $route: 'id' } },
      { body: [component('facts', 'test.facts', { fields: ['subject'] })] },
    ),
    component('loose', 'test.facts', {}, {}, { visibleWhen: 'TRUE' }),
  ],
} as unknown as ViewDefinition;

const entry = (key: string, propsSchema: object, slots: string[] = []) => ({
  type: 'components',
  id: key,
  attributes: {
    key,
    displayName: key,
    category: 'data',
    version: '1.0.0',
    placements: ['view'],
    propsSchema,
    slots: slots.map((name) => ({ name, multiple: true, description: '' })),
    events: [],
  },
});
const definition = (name: string, fields: readonly object[]) => () =>
  jsonApi(200, {
    data: {
      type: 'collection-definitions',
      id: name,
      attributes: { name, displayName: name, displayField: 'subject', kind: 'data', tenancy: 'tenant', fields },
    },
  });
const field = (name: string, displayName: string, more: object = {}) => ({
  name,
  displayName,
  type: 'STRING',
  required: false,
  ...more,
});
const row = {
  type: 'ui-views',
  id: 'v1',
  attributes: { name: 'page', displayName: 'Page', area: 'app', published: false, definition: PAGE },
};

function renderBuilder(patches: unknown[]) {
  return renderBlock(
    ViewBuilder,
    { view: 'page', openRoute: 'core.app.views' },
    {
      system: { CUSTOMIZE_APPLICATION: true },
      api: {
        'GET /api/ui-views': () => list([row], '/api/ui-views'),
        'GET /api/ui-views/v1': () => jsonApi(200, { data: row }, { ETag: '"1"' }),
        'PATCH /api/ui-views/v1': (request) => {
          patches.push((request.body as { data: { attributes: unknown } }).data.attributes);
          return jsonApi(200, { data: row }, { ETag: '"2"' });
        },
        'GET /api/components': () =>
          list(
            [
              entry('kn.record-detail', { type: 'object', properties: {} }, ['body']),
              entry('test.facts', {
                type: 'object',
                properties: {
                  fields: {
                    type: 'array',
                    title: 'Facts',
                    items: { type: 'string', 'x-kn-field': { of: 'record', hops: 1 } },
                  },
                },
              }),
            ],
            '/api/components',
          ),
        'GET /api/ui/messages': () =>
          jsonApi(200, { data: { type: 'ui-messages', id: 'en', attributes: { locale: 'en', messages: {} } } }),
        'POST /api/ui-view-validations': () =>
          jsonApi(200, { data: { type: 'view-validations', attributes: { diagnostics: [] } } }),
        'GET /api/field-types': () => list([], '/api/field-types'),
        'GET /api/collections': () => list([], '/api/collections'),
        'GET /api/orders': () => list([], '/api/orders'),
        'GET /api/collection-definitions/orders': definition('orders', [
          field('subject', 'Subject'),
          field('account', 'Account', { reference: { target: 'accounts' }, isRelationship: true }),
        ]),
        'GET /api/collection-definitions/accounts': definition('accounts', [field('region', 'Region')]),
        'GET /api/collection-definitions/lines': definition('lines', [field('sku', 'Stock code')]),
      },
      slots: {
        children: (
          <>
            <Canvas />
            <Inspector />
          </>
        ),
      },
    },
  );
}

describe('field binder in the builder', () => {
  it('knows the record block around a node', () => {
    expect(recordAround(PAGE, 'facts')).toEqual({ collection: 'orders', block: 'kn.record-detail', own: false });
    expect(recordAround(PAGE, 'record')?.own).toBe(true);
    expect(recordAround(PAGE, 'loose')).toBeNull();
  });

  it("picks a related field of the page's collection and adds a visibleWhen formula", async () => {
    const { user } = renderBuilder([]);
    const outline = await screen.findByTestId('builder-outline');
    await user.click(within(outline).getAllByText('test.facts')[0] as HTMLElement);
    const inspector = screen.getByTestId('builder-inspector');
    await user.click(await within(inspector).findByTestId('field-binder-add'));
    await user.click(await screen.findByTestId('field-binder-toggle-account'));
    await user.click(await screen.findByTestId('field-binder-row-account.region'));
    await waitFor(() => expect(within(inspector).getByTestId('field-binder-chip-1')).toHaveTextContent('Region'));

    const when = within(inspector).getByTestId('builder-visible-when-facts');
    expect(within(when).queryByTestId('formula-expression')).toBeNull();
    await user.click(within(when).getByRole('button', { name: 'Add a condition' }));
    expect(await within(when).findByTestId('formula-insert-field')).toBeVisible();
    await user.click(within(when).getByRole('button', { name: 'Remove the condition' }));
    expect(within(when).getByRole('button', { name: 'Add a condition' })).toBeVisible();
  });

  it("picks a data source's fields, sort and filter from its own collection", async () => {
    const patches: { definition?: ViewDefinition }[] = [];
    const { user } = renderBuilder(patches);
    await screen.findByTestId('builder-outline');
    await user.click(screen.getByRole('button', { name: 'Page settings' }));
    const dialog = await screen.findByRole('dialog');
    // Labels, not stored names: the select's row, the sort key's field and its direction.
    await waitFor(() => expect(within(dialog).getAllByText('Stock code').length).toBeGreaterThanOrEqual(2));
    await user.click(within(dialog).getByTestId('filter-add'));
    await user.click(within(dialog).getByTestId('filter-field-0'));
    await user.click(await screen.findByTestId('field-binder-row-sku'));
    expect(within(dialog).getByTestId('filter-field-0')).toHaveTextContent('Stock code');
    expect(screen.queryByTestId('field-binder-row-subject')).toBeNull();
  });

  it('offers no condition outside a record block, and keeps a stored one until it is removed', async () => {
    const { user } = renderBuilder([]);
    const outline = await screen.findByTestId('builder-outline');
    await user.click(within(outline).getAllByText('test.facts')[1] as HTMLElement);
    const when = await screen.findByTestId('builder-visible-when-loose');
    expect(when).toHaveTextContent('TRUE');
    expect(within(when).queryByTestId('formula-insert-field')).toBeNull();
    await user.click(within(when).getByRole('button', { name: 'Remove the condition' }));
    await waitFor(() => expect(screen.queryByTestId('builder-visible-when-loose')).toBeNull());
  });
});
