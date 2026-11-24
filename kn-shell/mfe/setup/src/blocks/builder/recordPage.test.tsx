// Spec p2/35 R16 in the builder: a record page's fields in the palette and on the canvas, a record
// to preview, and the assignment offered after publish, written after the view.
import type { ViewDefinition } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { Canvas } from './Canvas.tsx';
import { Palette } from './Palette.tsx';
import { placedFields, recordPageCollection, recordPageName } from './recordPage.ts';
import type { Descriptor } from './store.ts';
import { ViewBuilder } from './ViewBuilder.tsx';

/** The attributes a recorded write sent. */
const attributesOf = (request: { readonly body: unknown } | undefined): unknown =>
  (request?.body as { data?: { attributes?: unknown } } | undefined)?.data?.attributes;

const component = (
  id: string,
  type: string,
  props: Record<string, unknown>,
  slots: Record<string, unknown[]> = {},
) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots,
  events: {},
});

const PAGE = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    component(
      'record',
      'kn.record-detail',
      { collection: 'orders', id: { $route: 'id' } },
      {
        body: [
          component(
            'fields',
            'kn.record-section',
            {},
            { children: [component('f1', 'kn.record-field', { field: 'subject' })] },
          ),
        ],
      },
    ),
  ],
} as unknown as ViewDefinition;

const descriptor = (key: string, displayName: string, category: string, slots: string[] = []): Descriptor => ({
  key,
  displayName,
  category,
  version: '1.0.0',
  placements: ['view'],
  propsSchema: { type: 'object', properties: {} },
  slots: slots.map((name) => ({ name, multiple: true, description: '' })),
  events: [],
});

const CATALOG = [
  descriptor('kn.record-detail', 'Record detail', 'data', ['body', 'header']),
  descriptor('kn.record-section', 'Record section', 'data', ['children']),
  descriptor('kn.record-field', 'Record field', 'data'),
];

const SCHEMA = {
  name: 'orders',
  displayName: 'Orders',
  systemCollection: false,
  readOnly: false,
  displayField: 'subject',
  kind: 'data',
  tenancy: 'tenant',
  fields: [
    { name: 'subject', displayName: 'Subject', type: 'STRING', required: true },
    { name: 'amount', displayName: 'Amount', type: 'DOUBLE', required: false },
  ],
};

const row = (published: boolean) => ({
  type: 'ui-views',
  id: 'v1',
  attributes: {
    name: 'tenant.record-page.orders',
    displayName: 'Orders record page',
    area: 'app',
    published,
    definition: PAGE,
  },
});

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    'GET /api/ui-views': () => list([row(false)], '/api/ui-views'),
    'GET /api/ui-views/v1': () => jsonApi(200, { data: row(false) }, { ETag: '"1"' }),
    'PATCH /api/ui-views/v1': (request) => {
      const attributes = (request.body as { data: { attributes: Record<string, unknown> } }).data.attributes;
      return jsonApi(
        200,
        { data: { ...row(attributes.published === true), attributes: { ...row(false).attributes, ...attributes } } },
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

const renderBuilder = (overrides: Record<string, ApiHandler> = {}) =>
  renderBlock(
    ViewBuilder,
    { view: 'tenant.record-page.orders', openRoute: 'core.app.views' },
    {
      api: api(overrides),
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

describe('record page model', () => {
  it('reads a record page as the server does', () => {
    expect(recordPageCollection(PAGE)).toBe('orders');
    const unbound = JSON.parse(JSON.stringify(PAGE).replace('{"$route":"id"}', '"fixed"')) as ViewDefinition;
    expect(recordPageCollection(unbound)).toBeNull();
    expect(recordPageCollection({ ...PAGE, nodes: [] })).toBeNull();
    expect([...placedFields(PAGE)]).toEqual(['subject']);
  });

  it('names a record page in the config-item grammar', () => {
    expect(recordPageName('orders')).toBe('tenant.record-page.orders');
    expect(recordPageName('acc_ab12_cd')).toBe('tenant.record-page.acc-ab12-cd');
    expect(recordPageName('9lives')).toBe('tenant.record-page.lives');
    expect(recordPageName('x'.repeat(120)).length).toBeLessThanOrEqual(100);
  });
});

describe('the builder on a record page', () => {
  it("lists the collection's fields, marks a placed one and labels fields in the layout outline", async () => {
    const { user } = renderBuilder();
    const fields = await screen.findByTestId('builder-fields');
    expect(within(fields).getByText('Orders fields')).toBeVisible();
    expect(within(fields).getByRole('button', { name: /Subject/ })).toBeDisabled();
    expect(within(fields).getByRole('button', { name: /Subject/ })).toHaveTextContent('Placed');
    expect(screen.getByTestId('builder-outline')).toHaveTextContent('Subject');
    await user.click(within(fields).getByRole('button', { name: 'Amount' }));
    await waitFor(() => expect(screen.getByTestId('builder-outline')).toHaveTextContent('Amount'));
    expect(within(fields).getByRole('button', { name: /Amount/ })).toBeDisabled();
  });

  // Spec p2/35 R4 (Craig, 2026-11-24): a stage that cannot draw opens the outline by default.
  it('opens the outline while the collection has no record to show, until the author closes it', async () => {
    const { user } = renderBuilder({ 'GET /api/orders': () => list([], '/api/orders') });
    const outline = await screen.findByRole('button', { name: 'Outline' });
    await waitFor(() => expect(outline).toHaveAttribute('aria-expanded', 'true'));
    expect(outline.closest('[data-tool]')).toHaveAttribute('data-tool', 'outline');
    await user.click(outline);
    expect(outline).toHaveAttribute('aria-expanded', 'false');
    expect(outline.closest('[data-layout-editor]')).not.toHaveAttribute('data-tool');
  });

  it('keeps the outline closed when the stage shows a record', async () => {
    const { requests } = renderBuilder({
      'GET /api/orders': () => list([{ type: 'orders', id: 'o1', attributes: { subject: 'First' } }], '/api/orders'),
    });
    const outline = await screen.findByRole('button', { name: 'Outline' });
    await waitFor(() => expect(requests.some((request) => request.path.endsWith('/api/orders'))).toBe(true));
    await screen.findByTestId('builder-fields');
    expect(outline).toHaveAttribute('aria-expanded', 'false');
  });

  it('offers Assign after publish and writes the assignment after the view', async () => {
    const { user, requests } = renderBuilder();
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    expect(await screen.findByText('Record page assigned')).toBeVisible();
    const writes = requests.filter((request) => request.method !== 'GET' && !request.path.endsWith('validations'));
    expect(writes.map((request) => `${request.method} ${request.path}`)).toEqual([
      'PATCH /api/ui-views/v1',
      'POST /api/ui-slot-assignments',
    ]);
    expect(attributesOf(writes[1])).toEqual({
      name: 'tenant.record-page.orders',
      slot: 'detail.page',
      area: 'app',
      collection: 'orders',
      target: { kind: 'view', ref: 'tenant.record-page.orders' },
      active: true,
    });
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
  });

  it('points the existing general assignment at the view', async () => {
    const { user, requests } = renderBuilder({
      'GET /api/ui-slot-assignments': () =>
        list(
          [
            {
              type: 'ui-slot-assignments',
              id: 'a0',
              attributes: {
                name: 'tenant.orders',
                slot: 'detail.page',
                collection: 'orders',
                profile: null,
                active: true,
                target: { kind: 'view', ref: 'tenant.old' },
              },
            },
          ],
          '/api/ui-slot-assignments',
        ),
      'PATCH /api/ui-slot-assignments/a0': (request) =>
        jsonApi(200, { data: { ...(request.body as { data: object }).data } }),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull());
    const patch = requests.find(
      (request) => request.method === 'PATCH' && request.path === '/api/ui-slot-assignments/a0',
    );
    expect(attributesOf(patch)).toEqual({
      target: { kind: 'view', ref: 'tenant.record-page.orders' },
      active: true,
    });
  });

  it('says the page is published but not assigned when the assignment is refused', async () => {
    const { user } = renderBuilder({
      'POST /api/ui-slot-assignments': () =>
        apiError(422, 'VALIDATION_FAILED', 'slotDuplicate', '/data/attributes/collection'),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    expect(await screen.findByTestId('builder-assign')).toHaveTextContent(
      'The page is published, but it was not assigned to Orders',
    );
    expect(screen.getByRole('button', { name: 'Assign' })).toBeEnabled();
    expect(screen.getByTestId('builder-publish')).toHaveTextContent('Unpublish');
  });

  it('offers nothing when the view is already the collection page', async () => {
    const { user, requests } = renderBuilder({
      'GET /api/ui-slot-assignments': () =>
        list(
          [
            {
              type: 'ui-slot-assignments',
              id: 'a0',
              attributes: {
                name: 'tenant.orders',
                slot: 'detail.page',
                collection: 'orders',
                profile: null,
                active: true,
                target: { kind: 'view', ref: 'tenant.record-page.orders' },
              },
            },
          ],
          '/api/ui-slot-assignments',
        ),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await waitFor(() => expect(requests.some((request) => request.path === '/api/ui-slot-assignments')).toBe(true));
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
  });
});
