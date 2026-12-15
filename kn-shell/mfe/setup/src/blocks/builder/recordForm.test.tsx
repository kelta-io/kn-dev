// Spec p2/35 R16, "Forms work the same (`form.page`; start from the detail page)", and spec p2/34
// R11, Q1: a record form starts from the detail page, holds every field it must supply, places
// record controls, and is offered for the collection's `form.page` after publish.
import type { CollectionSchema, ViewDefinition } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { Canvas } from './Canvas.tsx';
import { Palette } from './Palette.tsx';
import { RecordPageStart } from './RecordPageStart.tsx';
import { formFromDetail, PAGE_KINDS, placedFields, recordPageName, recordPageOf } from './recordPage.ts';
import type { Descriptor } from './store.ts';
import { ViewBuilder } from './ViewBuilder.tsx';

const attributesOf = (request: { readonly body: unknown } | undefined): Record<string, unknown> =>
  ((request?.body as { data?: { attributes?: unknown } } | undefined)?.data?.attributes ?? {}) as Record<
    string,
    unknown
  >;

const node = (id: string, type: string, props: Record<string, unknown>, slots: Record<string, unknown[]> = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots,
  events: {},
});

const definitionOf = (nodes: unknown[]): ViewDefinition =>
  ({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes }) as unknown as ViewDefinition;

const field = (name: string, extra: Record<string, unknown> = {}) => ({
  name,
  displayName: name[0]?.toUpperCase() + name.slice(1),
  type: 'STRING',
  required: false,
  unique: false,
  immutable: false,
  isRelationship: false,
  description: null,
  systemMaintained: false,
  ...extra,
});

const SCHEMA = {
  name: 'orders',
  displayName: 'Orders',
  systemCollection: false,
  readOnly: false,
  displayField: 'subject',
  kind: 'data',
  tenancy: 'tenant',
  fields: [
    field('createdAt', { systemMaintained: true }),
    field('subject', { required: true }),
    field('amount'),
    field('code', { required: true }),
    field('status', { required: true, default: 'open' }),
    field('total', { computed: true }),
  ],
} as unknown as CollectionSchema;

const VERSIONS: Record<string, string> = {
  'kn.record-form': '1.2.0',
  'kn.record-control': '1.0.0',
  'kn.record-section': '1.0.0',
};
const versionOf = (key: string) => VERSIONS[key];

/** A detail page: a header, a section of three fields and a related list. */
const DETAIL = definitionOf([
  node(
    'record',
    'kn.record-detail',
    { collection: 'orders', id: { $route: 'id' } },
    {
      header: [node('header', 'kn.record-header', {})],
      body: [
        node(
          'main',
          'kn.record-section',
          { title: 'Main', columns: 3 },
          {
            children: [
              node('f-subject', 'kn.record-field', { field: 'subject', label: 'What', span: 2 }),
              node('f-created', 'kn.record-field', { field: 'createdAt' }),
              node('f-amount', 'kn.record-field', { field: 'amount', readOnly: true }),
              node('note', 'kn.text', { text: 'x' }),
            ],
          },
        ),
        node('related', 'kn.related-list', { collection: 'lines', field: 'order' }),
      ],
    },
  ),
]);

describe('a record form from the detail page', () => {
  it('keeps sections and fields as controls, drops what a form cannot hold, adds what it must supply', () => {
    const form = formFromDetail(DETAIL, SCHEMA, versionOf);
    expect(form.nodes).toEqual(
      [
        node(
          'form',
          'kn.record-form',
          { collection: 'orders', id: { $route: 'id' } },
          {
            sections: [
              node(
                'main',
                'kn.record-section',
                { title: 'Main', columns: 3 },
                {
                  children: [
                    node('f-subject', 'kn.record-control', { field: 'subject', label: 'What', span: 2 }),
                    node('f-amount', 'kn.record-control', { field: 'amount', readOnly: true }),
                    node('control-code', 'kn.record-control', { field: 'code' }),
                  ],
                },
              ),
            ],
          },
        ),
      ].map((root) => ({ ...root, componentVersion: '1.2.0' })),
    );
    expect(recordPageOf(form)).toEqual({ collection: 'orders', kind: PAGE_KINDS['form.page'] });
  });

  it('makes one section of the required fields when the page has none', () => {
    const bare = definitionOf([node('record', 'kn.record-detail', { collection: 'orders', id: { $route: 'id' } })]);
    const form = formFromDetail(bare, SCHEMA, versionOf);
    expect([...placedFields(form, PAGE_KINDS['form.page'])]).toEqual(['subject', 'code']);
  });

  it('names a form apart from the page', () => {
    expect(recordPageName('orders', 'form.page')).toBe('tenant.record-form.orders');
    expect(recordPageName('orders')).toBe('tenant.record-page.orders');
  });
});

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';

function startApi(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    [`GET /api/collections/${ID}`]: () =>
      jsonApi(200, { data: { type: 'collections', id: ID, attributes: { name: 'orders', displayName: 'Orders' } } }),
    'GET /api/ui-slot-assignments': () => list([], '/api/ui-slot-assignments'),
    'GET /api/ui-views': () => list([], '/api/ui-views'),
    'GET /api/collection-definitions/orders': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'orders', attributes: SCHEMA } }),
    'POST /api/ui-views': (request) =>
      jsonApi(201, { data: { ...(request.body as { data: object }).data, id: 'v-new' } }),
    ...overrides,
  };
}

describe('kn.record-page-start for a form', () => {
  it('starts the form from the assigned detail page', async () => {
    const { router, requests } = renderBlock(
      RecordPageStart,
      { collection: ID, editRoute: 'core.views.edit', slot: 'form.page' },
      {
        api: startApi({
          'GET /api/ui-slot-assignments': (request) =>
            list(
              request.query.get('filter[slot][eq]') === 'detail.page'
                ? [
                    {
                      type: 'ui-slot-assignments',
                      id: 'a1',
                      attributes: {
                        name: 'tenant.orders',
                        slot: 'detail.page',
                        collection: 'orders',
                        profile: null,
                        active: true,
                        target: { kind: 'view', ref: 'tenant.orders-page' },
                      },
                    },
                  ]
                : [],
              '/api/ui-slot-assignments',
            ),
          'GET /api/ui-views': (request) =>
            list(
              request.query.get('filter[name][eq]') === 'tenant.orders-page'
                ? [{ type: 'ui-views', id: 'v0', attributes: { name: 'tenant.orders-page', definition: DETAIL } }]
                : [],
              '/api/ui-views',
            ),
        }),
      },
    );
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.record-form.orders/edit'));
    const created = requests.filter((request) => request.method === 'POST' && request.path === '/api/ui-views');
    expect(created).toHaveLength(1);
    const attributes = attributesOf(created[0]);
    expect(attributes).toMatchObject({
      name: 'tenant.record-form.orders',
      displayName: 'Orders form',
      published: false,
      area: 'app',
    });
    const form = attributes.definition as ViewDefinition;
    expect(recordPageOf(form)?.kind.slot).toBe('form.page');
    // The assigned page's own label came along.
    expect(JSON.stringify(form)).toContain('"label":"What"');
  });

  it('opens the assigned form', async () => {
    const { router, requests } = renderBlock(
      RecordPageStart,
      { collection: ID, editRoute: 'core.views.edit', slot: 'form.page' },
      {
        api: startApi({
          'GET /api/ui-slot-assignments': (request) =>
            list(
              request.query.get('filter[slot][eq]') === 'form.page'
                ? [
                    {
                      type: 'ui-slot-assignments',
                      id: 'a2',
                      attributes: {
                        name: 'tenant.orders-form',
                        slot: 'form.page',
                        collection: 'orders',
                        profile: null,
                        active: true,
                        target: { kind: 'view', ref: 'tenant.orders-form' },
                      },
                    },
                  ]
                : [],
              '/api/ui-slot-assignments',
            ),
        }),
      },
    );
    await waitFor(() => expect(router.state.location.pathname).toBe('/views/tenant.orders-form/edit'));
    expect(requests.some((request) => request.method === 'POST')).toBe(false);
  });
});

const descriptor = (key: string, displayName: string, slots: string[] = []): Descriptor => ({
  key,
  displayName,
  category: 'data',
  version: VERSIONS[key] ?? '1.0.0',
  placements: ['view'],
  propsSchema: { type: 'object', properties: {} },
  slots: slots.map((name) => ({ name, multiple: true, description: '' })),
  events: [],
});

const CATALOG = [
  descriptor('kn.record-form', 'Record form', ['sections']),
  descriptor('kn.record-section', 'Record section', ['children']),
  descriptor('kn.record-control', 'Record control'),
];

const FORM = definitionOf([
  node(
    'form',
    'kn.record-form',
    { collection: 'orders', id: { $route: 'id' } },
    {
      sections: [
        node(
          'main',
          'kn.record-section',
          { title: 'Fill in' },
          { children: [node('c1', 'kn.record-control', { field: 'subject' })] },
        ),
      ],
    },
  ),
]);

const formRow = (published: boolean, definition: ViewDefinition = FORM) => ({
  type: 'ui-views',
  id: 'v1',
  attributes: { name: 'tenant.record-form.orders', displayName: 'Orders form', area: 'app', published, definition },
});

function builderApi(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    'GET /api/ui-views': (request) =>
      list(
        request.query.get('filter[name][eq]') === 'tenant.record-form.orders' ? [formRow(false)] : [],
        '/api/ui-views',
      ),
    'GET /api/ui-views/v1': () => jsonApi(200, { data: formRow(false) }, { ETag: '"1"' }),
    'PATCH /api/ui-views/v1': (request) => {
      const attributes = attributesOf(request);
      return jsonApi(
        200,
        {
          data: {
            ...formRow(attributes.published === true),
            attributes: { ...formRow(false).attributes, ...attributes },
          },
        },
        { ETag: '"2"' },
      );
    },
    'GET /api/components': () =>
      list(
        CATALOG.map((entry) => ({ type: 'components', id: entry.key, attributes: entry })),
        '/api/components',
      ),
    'GET /api/ui/messages': () =>
      jsonApi(200, { data: { type: 'ui-messages', id: 'en', attributes: { messages: {} } } }),
    'POST /api/ui-view-validations': () =>
      jsonApi(200, { data: { type: 'view-validations', attributes: { diagnostics: [] } } }),
    'GET /api/collection-definitions/orders': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'orders', attributes: SCHEMA } }),
    'GET /api/ui-slot-assignments': () => list([], '/api/ui-slot-assignments'),
    'POST /api/ui-slot-assignments': (request) =>
      jsonApi(201, { data: { ...(request.body as { data: object }).data, id: 'a1' } }),
    ...overrides,
  };
}

const renderFormBuilder = (overrides: Record<string, ApiHandler> = {}) =>
  renderBlock(
    ViewBuilder,
    { view: 'tenant.record-form.orders' },
    {
      api: builderApi(overrides),
      slots: {
        children: (
          <>
            <Palette />
            <Canvas />
          </>
        ),
      },
    },
  );

describe('the builder on a record form', () => {
  it('offers only fields a form can hold, as record controls', async () => {
    const { user } = renderFormBuilder();
    const fields = await screen.findByTestId('builder-fields');
    expect(within(fields).queryByRole('button', { name: /Created/ })).toBeNull();
    expect(within(fields).queryByRole('button', { name: /Total/ })).toBeNull();
    expect(within(fields).getByRole('button', { name: /Subject/ })).toBeDisabled();
    await user.click(within(fields).getByRole('button', { name: 'Amount' }));
    await waitFor(() => expect(screen.getByTestId('builder-outline')).toHaveTextContent('Amount'));
    expect(within(fields).getByRole('button', { name: /Amount/ })).toBeDisabled();
  });

  it('starts from the detail page as one undoable edit', async () => {
    const { user } = renderFormBuilder();
    await screen.findByTestId('builder-fields');
    await user.click(screen.getByRole('button', { name: 'Start from the detail page' }));
    // The generated page holds every field; the form keeps those it can hold.
    await waitFor(() => expect(screen.getByTestId('builder-outline')).toHaveTextContent('Code'));
    expect(screen.getByTestId('builder-outline')).toHaveTextContent('Amount');
    expect(screen.getByTestId('builder-outline')).not.toHaveTextContent('Fill in');
    await user.click(screen.getByRole('button', { name: 'Undo' }));
    await waitFor(() => expect(screen.getByTestId('builder-outline')).not.toHaveTextContent('Code'));
  });

  it('offers the form for the collection after publish', async () => {
    const { user, requests } = renderFormBuilder();
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    expect(await screen.findByText('Use this form for every record of Orders?')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Assign' }));
    await waitFor(() =>
      expect(requests.some((request) => request.method === 'POST' && request.path === '/api/ui-slot-assignments')).toBe(
        true,
      ),
    );
    const post = requests.find((request) => request.method === 'POST' && request.path === '/api/ui-slot-assignments');
    expect(attributesOf(post)).toEqual({
      name: 'tenant.record-form.orders',
      slot: 'form.page',
      area: 'app',
      collection: 'orders',
      target: { kind: 'view', ref: 'tenant.record-form.orders' },
      active: true,
    });
    const read = requests.find((request) => request.path === '/api/ui-slot-assignments' && request.method === 'GET');
    expect(read?.query.get('filter[slot][eq]')).toBe('form.page');
  });
});
