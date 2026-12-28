// Kn-dev spec p8/38 R2-R8: a collection's assignments, listed as they resolve and changed in place.
import { screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { type ApiHandler, type ApiRequest, apiError, jsonApi, list } from '../../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../../testing.tsx';
import { CollectionPages } from './CollectionPages.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const PATH = '/api/ui-slot-assignments';
const PROPS = { id: ID, viewRoute: 'core.views.edit' };
const STAMP = '2026-03-01T10:00:00Z';
/** The `If-Match` of a row read at `STAMP`: `"` + base64url of `updatedAt` + `"`. */
const ETAG = `"${btoa(STAMP).replace(/=+$/, '')}"`;

interface Row {
  readonly type: string;
  readonly id: string;
  attributes: Record<string, unknown>;
}

const assignment = (id: string, extra: Record<string, unknown> = {}): Row => ({
  type: 'ui-slot-assignments',
  id,
  attributes: {
    name: `tenant.${id}`,
    slot: 'detail.page',
    area: 'app',
    collection: 'orders',
    profile: null,
    active: true,
    title: null,
    sortOrder: 0,
    target: { kind: 'view', ref: 'tenant.orders-page' },
    updatedAt: STAMP,
    ...extra,
  },
});

const page = (block: string, collection: string) => ({
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    {
      kind: 'component',
      id: 'record',
      type: block,
      componentVersion: '1.0.0',
      props: { collection, id: { $route: 'id' } },
      slots: {},
      events: {},
    },
  ],
});

const view = (name: string, displayName: string, definition: unknown, area = 'app') => ({
  type: 'ui-views',
  id: name,
  attributes: { name, displayName, area, published: true, active: true, definition },
});

const VIEWS = [
  view('tenant.orders-page', 'Orders page', page('kn.record-detail', 'orders')),
  view('tenant.sales-page', 'Sales page', page('kn.record-detail', 'orders')),
  view('tenant.orders-form', 'Orders form', page('kn.record-form', 'orders')),
  view('tenant.people-page', 'People page', page('kn.record-detail', 'people')),
  view('tenant.notes', 'Notes', { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] }),
];

const component = (key: string, displayName: string, placements: string[], surface = 'runtime') => ({
  type: 'components',
  id: key,
  attributes: {
    key,
    displayName,
    placements,
    surface,
    propsSchema: { type: 'object', properties: { label: { type: 'string', title: 'Label' } } },
  },
});

const COMPONENTS = [
  component('kn.action-button', 'Action button', ['view', 'slot']),
  component('kn.setup-button', 'Setup button', ['slot'], 'authoring'),
  component('kn.stack', 'Stack', ['view']),
];

const SLOTS = [
  'detail.page',
  'form.page',
  'detail.tab',
  'detail.rail',
  'detail.actions',
  'list.toolbar',
  'form.section',
  'detail.banner',
  'shell.header',
];

let rows: Row[] = [];
beforeEach(() => {
  rows = [];
});

/** Whether `attributes` pass the request's `eq` and `in` filters, as the server reads them. */
const passes = (request: ApiRequest, attributes: Readonly<Record<string, unknown>>): boolean =>
  [...request.query].every(([key, wanted]) => {
    const [, field, op] = /^filter\[(\w+)\]\[(eq|in)\]$/.exec(key) ?? [];
    return field === undefined || (op === 'in' ? wanted.split(',') : [wanted]).includes(String(attributes[field]));
  });

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  const attributesOf = (request: ApiRequest) => (request.body as { data: { attributes: object } }).data.attributes;
  return {
    [`GET /api/collections/${ID}`]: () =>
      jsonApi(200, { data: { type: 'collections', id: ID, attributes: { name: 'orders', displayName: 'Orders' } } }),
    'GET /api/collection-definitions/ui-slot-assignments': () =>
      jsonApi(200, {
        data: {
          type: 'collection-definitions',
          id: 'ui-slot-assignments',
          attributes: {
            name: 'ui-slot-assignments',
            fields: [
              { name: 'slot', type: 'STRING', enum: SLOTS },
              { name: 'area', type: 'STRING', enum: ['app', 'setup'] },
            ],
          },
        },
      }),
    [`GET ${PATH}`]: (request) =>
      list(
        rows.filter((row) => passes(request, row.attributes)),
        PATH,
      ),
    [`POST ${PATH}`]: (request) => {
      const row = { type: 'ui-slot-assignments', id: `new-${rows.length}`, attributes: { ...attributesOf(request) } };
      rows.push(row);
      return jsonApi(201, { data: row });
    },
    ...Object.fromEntries(
      rows.flatMap((row) => [
        [
          `PATCH ${PATH}/${row.id}`,
          (request: ApiRequest) => {
            row.attributes = { ...row.attributes, ...attributesOf(request) };
            return jsonApi(200, { data: row });
          },
        ],
        [
          `DELETE ${PATH}/${row.id}`,
          () => {
            rows = rows.filter((item) => item !== row);
            return jsonApi(204);
          },
        ],
      ]),
    ),
    'GET /api/ui-views': (request) =>
      list(
        VIEWS.filter((item) => passes(request, item.attributes)),
        '/api/ui-views',
      ),
    'GET /api/components': () => list(COMPONENTS, '/api/components'),
    'GET /api/profiles': () =>
      list(
        [
          { type: 'profiles', id: 'p1', attributes: { name: 'Sales' } },
          { type: 'profiles', id: 'p2', attributes: { name: 'Support' } },
          { type: 'profiles', id: 'p3', attributes: { name: 'module-x', servicePrincipal: true } },
        ],
        '/api/profiles',
      ),
    'GET /api/admin/config/types/ui-slot-assignments/items': () => list([], '/api/admin/config/types'),
    ...overrides,
  };
}

const render = (overrides: Record<string, ApiHandler> = {}) =>
  renderBlock(CollectionPages, PROPS, { api: api(overrides) });

const names = (group: HTMLElement): string[] =>
  within(group)
    .getAllByTestId(/^assignment-tenant\./)
    .map((row) => (row.getAttribute('data-testid') ?? '').replace('assignment-tenant.', ''));

const options = (select: HTMLElement): string[] =>
  within(select)
    .getAllByRole('option')
    .map((option) => option.textContent ?? '');

describe('kn.collection-pages', () => {
  it('orders rows as they resolve', async () => {
    rows = [
      assignment('everyone'),
      assignment('support', { profile: 'Support' }),
      assignment('setup', { area: 'setup' }),
      assignment('sales', { profile: 'Sales', target: { kind: 'view', ref: 'tenant.sales-page' } }),
      assignment('rail', { slot: 'detail.rail' }),
      assignment('tab-late', { slot: 'detail.tab', title: 'Late', sortOrder: 5 }),
      assignment('tab-b', { slot: 'detail.tab', title: 'B' }),
      assignment('tab-a', { slot: 'detail.tab', title: 'A' }),
    ];
    render();
    const pages = await screen.findByTestId('assignments-page');
    expect(names(pages)).toEqual(['sales', 'support', 'everyone', 'setup']);
    await waitFor(() =>
      expect(names(screen.getByTestId('assignments-parts'))).toEqual(['tab-a', 'tab-b', 'tab-late', 'rail']),
    );
    const sales = screen.getByTestId('assignment-tenant.sales');
    await waitFor(() => expect(sales).toHaveTextContent('Sales page'));
    expect(within(sales).getByRole('link', { name: 'Open' })).toBeVisible();
    expect(screen.getByTestId('assignment-tenant.setup')).toHaveTextContent('Setup');
  });

  it('says who gets the generated page', async () => {
    rows = [
      assignment('sales', { profile: 'Sales' }),
      assignment('off', { active: false }),
      assignment('s', { area: 'setup' }),
    ];
    render();
    expect(await screen.findByTestId('assignments-page-generated')).toHaveTextContent(
      'Everyone else gets the generated page.',
    );
    expect(screen.getByTestId('assignment-tenant.off')).toHaveTextContent('Inactive');
    expect(screen.getByTestId('assignments-form-generated')).toHaveTextContent('Everyone gets the generated form.');
  });

  it('an unknown slot shows its name', async () => {
    rows = [assignment('banner', { slot: 'detail.banner' })];
    const { user, requests } = render();
    const row = await screen.findByTestId('assignment-tenant.banner');
    expect(row).toHaveTextContent('detail.banner');
    await waitFor(() => expect(within(row).getByRole('button', { name: 'Change' })).toBeEnabled());
    await user.click(within(row).getByRole('button', { name: 'Change' }));
    const dialog = await screen.findByTestId('assignment-dialog');
    expect(within(dialog).getByLabelText('Place')).toBeDisabled();
    const order = await within(dialog).findByLabelText('Order');
    await user.clear(order);
    await user.type(order, '3');
    await within(dialog).findByRole('option', { name: 'Notes' });
    await user.click(within(dialog).getByTestId('assignment-save'));
    await waitFor(() => expect(screen.queryByTestId('assignment-dialog')).toBeNull());
    const patch = requests.find((request) => request.method === 'PATCH');
    expect(patch?.ifMatch).toBe(ETAG);
    expect(patch?.body).toMatchObject({
      data: { attributes: { sortOrder: 3, target: { kind: 'view', ref: 'tenant.orders-page' } } },
    });
  });

  it('a stale write reloads', async () => {
    rows = [assignment('everyone')];
    const { user, requests } = render({
      [`PATCH ${PATH}/everyone`]: (request) => {
        expect(request.ifMatch).toBe(ETAG);
        // Someone else turned it off first.
        rows = [assignment('everyone', { active: false })];
        return apiError(409, 'STALE_WRITE');
      },
    });
    const row = await screen.findByTestId('assignment-tenant.everyone');
    await user.click(within(row).getByRole('button', { name: 'Turn off' }));
    expect(await screen.findByTestId('assignments-stale')).toBeVisible();
    await waitFor(() =>
      expect(screen.getByTestId('assignment-tenant.everyone')).toHaveAttribute('data-active', 'false'),
    );
    expect(requests.filter((request) => request.method === 'PATCH')).toHaveLength(1);
  });

  it('a refusal keeps the stored row', async () => {
    rows = [assignment('everyone', { active: false })];
    const { user } = render({
      [`PATCH ${PATH}/everyone`]: () =>
        apiError(422, 'VALIDATION_FAILED', 'The view is not published', '/data/attributes/target'),
    });
    const row = await screen.findByTestId('assignment-tenant.everyone');
    await user.click(within(row).getByRole('button', { name: 'Turn on' }));
    expect(await within(row).findByRole('alert')).toHaveTextContent('The view is not published');
    expect(row).toHaveAttribute('data-active', 'false');
    expect(within(row).getByRole('button', { name: 'Turn on' })).toBeEnabled();
  });

  it('names what a removal changes, then removes the row', async () => {
    rows = [
      assignment('everyone'),
      assignment('sales', { profile: 'Sales', target: { kind: 'view', ref: 'tenant.sales-page' } }),
    ];
    const { user, requests } = render();
    const row = await screen.findByTestId('assignment-tenant.sales');
    await screen.findByText('Orders page');
    await user.click(within(row).getByRole('button', { name: 'Remove' }));
    expect(await screen.findByTestId('confirm-dialog-target')).toHaveTextContent('Orders · Record page · Sales');
    expect(screen.getByRole('alertdialog')).toHaveTextContent('Sales then gets what everyone gets: Orders page.');
    await user.click(screen.getByTestId('confirm-dialog-confirm'));
    await waitFor(() => expect(screen.queryByTestId('assignment-tenant.sales')).toBeNull());
    expect(requests.find((request) => request.method === 'DELETE')?.ifMatch).toBe(ETAG);
  });

  it('offers only what the slot takes', async () => {
    const { user, requests } = render();
    const add = await screen.findByTestId('assignments-page-add');
    await waitFor(() => expect(add).toBeEnabled());
    await user.click(add);
    const dialog = await screen.findByTestId('assignment-dialog');
    // The server's slots, without the shell's; a page slot takes this collection's record pages.
    expect(options(within(dialog).getByLabelText('Place'))).toEqual([
      'Record page',
      'Record form',
      'Tab',
      'Side panel',
      'Record actions',
      'List toolbar',
      'Form section',
      'detail.banner',
    ]);
    expect(options(await within(dialog).findByLabelText(/^Shows/))).toEqual(['Choose…', 'Orders page', 'Sales page']);
    expect(within(dialog).queryByLabelText('Order')).toBeNull();
    await waitFor(() =>
      expect(options(within(dialog).getByLabelText('For'))).toEqual(['Everyone', 'Sales', 'Support']),
    );

    await user.selectOptions(within(dialog).getByLabelText('Place'), 'form.page');
    await waitFor(() => expect(options(within(dialog).getByLabelText(/^Shows/))).toEqual(['Choose…', 'Orders form']));
    await user.selectOptions(within(dialog).getByLabelText('Place'), 'detail.actions');
    await waitFor(() => expect(options(within(dialog).getByLabelText(/^Shows/))).toEqual(['Choose…', 'Action button']));
    expect(within(dialog).queryByLabelText(/^Tab title/)).toBeNull();
    await user.selectOptions(within(dialog).getByLabelText('Place'), 'detail.tab');
    await waitFor(() => expect(options(within(dialog).getByLabelText(/^Shows/))).toContain('Notes'));
    expect(options(within(dialog).getByLabelText(/^Shows/))).not.toContain('Setup button');
    await user.type(within(dialog).getByLabelText(/^Tab title/), 'Do it');
    await user.selectOptions(within(dialog).getByLabelText(/^Shows/), 'component:kn.action-button');
    await user.type(await within(dialog).findByLabelText('Label'), 'Ship');
    await user.click(within(dialog).getByTestId('assignment-save'));
    await waitFor(() => expect(screen.queryByTestId('assignment-dialog')).toBeNull());
    expect(requests.find((request) => request.method === 'POST')?.body).toMatchObject({
      data: {
        attributes: {
          name: 'tenant.detail-tab.orders',
          slot: 'detail.tab',
          area: 'app',
          collection: 'orders',
          profile: null,
          title: 'Do it',
          sortOrder: 0,
          active: true,
          target: { kind: 'component', ref: 'kn.action-button', params: { label: 'Ship' } },
        },
      },
    });
    expect(await screen.findByTestId('assignment-tenant.detail-tab.orders')).toHaveTextContent('Do it · Action button');
  });

  it('adding a page for a key with a row changes that row', async () => {
    rows = [assignment('everyone')];
    const { user, requests } = render();
    const add = await screen.findByTestId('assignments-page-add');
    await waitFor(() => expect(add).toBeEnabled());
    await user.click(add);
    const target = await screen.findByLabelText(/^Shows/);
    expect(await screen.findByText('Replaces Orders page.')).toBeVisible();
    await user.selectOptions(target, 'view:tenant.sales-page');
    await user.click(screen.getByTestId('assignment-save'));
    await waitFor(() => expect(screen.queryByTestId('assignment-dialog')).toBeNull());
    const writes = requests.filter((request) => request.method !== 'GET');
    expect(writes.map((request) => `${request.method} ${request.path}`)).toEqual([`PATCH ${PATH}/everyone`]);
  });

  it('shows the server refusal at the field and keeps the form', async () => {
    const { user } = render({
      [`POST ${PATH}`]: () => apiError(422, 'VALIDATION_FAILED', 'A tab needs a title', '/data/attributes/title'),
    });
    const add = await screen.findByTestId('assignments-parts-add');
    await waitFor(() => expect(add).toBeEnabled());
    await user.click(add);
    await user.selectOptions(await screen.findByLabelText(/^Shows/), 'view:tenant.notes');
    await user.click(screen.getByTestId('assignment-save'));
    expect(await screen.findByText('A tab needs a title')).toBeVisible();
    expect(screen.getByLabelText(/^Tab title/)).toBeInvalid();
  });

  it('a package row shows its provenance', async () => {
    rows = [assignment('a0', { name: 'sample.orders' }), assignment('sales', { profile: 'Sales' })];
    render({
      'GET /api/admin/config/types/ui-slot-assignments/items': () =>
        list(
          [
            {
              type: 'config-items',
              id: 'i0',
              attributes: { recordId: 'a0', provenance: 'module:sample', modified: true },
            },
            {
              type: 'config-items',
              id: 'i1',
              attributes: { recordId: 'sales', provenance: 'tenant', modified: false },
            },
          ],
          '/api/admin/config/types',
        ),
    });
    const row = await screen.findByTestId('assignment-sample.orders');
    expect(await within(row).findByTestId('config-provenance')).toHaveAttribute('data-provenance', 'module:sample');
    expect(within(row).getByTestId('config-modified')).toBeVisible();
    expect(within(screen.getByTestId('assignment-tenant.sales')).queryByTestId('config-provenance')).toBeNull();
  });
});
