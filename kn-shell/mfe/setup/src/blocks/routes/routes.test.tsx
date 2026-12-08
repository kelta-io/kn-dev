// kn-dev spec p2/33 R32, R33: the routes screen is `kn.config-editor` over `ui-routes`. Its list
// and item show each row's provenance and the "Modified" mark (`config/provenance.tsx`, every
// config type's), and the form edits `target` with `kn.route-target` in place of the JSON control.
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { ConfigEditor } from '../config/ConfigEditor.tsx';
import { kindOf, targetOf, textOf, withExternal, withKind, withRef } from './target.ts';

const CORE_ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f01';
const TENANT_ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f02';
const MODULE_ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f03';
const SCHEMA = {
  name: 'ui-routes',
  displayName: 'Routes',
  systemCollection: true,
  readOnly: false,
  displayField: 'title',
  kind: 'config',
  tenancy: 'tenant',
  fields: [
    { name: 'name', displayName: 'Name', type: 'STRING', required: true },
    { name: 'path', displayName: 'Path', type: 'STRING', required: true },
    { name: 'title', displayName: 'Title', type: 'STRING', required: true },
    { name: 'target', displayName: 'Target', type: 'JSON', required: true },
  ],
};
const FIELD_TYPES = () =>
  list(
    [
      ['STRING', 'text', 'string'],
      ['JSON', 'json', 'json'],
    ].map(([key, renderer, storageType]) => ({
      type: 'field-types',
      id: key,
      attributes: { key, displayName: key, renderer, formatter: null, storageType, companions: [], active: true },
    })),
    '/api/field-types',
  );
const route = (id: string, name: string, title: string, target: unknown = { kind: 'view', ref: 'core.home' }) => ({
  type: 'ui-routes',
  id,
  attributes: { name, path: `/${name}`, title, target },
  links: { self: `/acme-co/api/ui-routes/${id}` },
  meta: { version: 2 },
});
const item = (recordId: string, key: string, provenance: string, modified: boolean) => ({
  type: 'config-items',
  id: `ui-routes:${key}`,
  attributes: { configType: 'ui-routes', key, recordId, provenance, modified, deleted: false, content: {} },
});
const ROUTES = [
  route(CORE_ID, 'core.app', 'App'),
  route(TENANT_ID, 'tenant.orders', 'Orders'),
  route(MODULE_ID, 'billing.invoices', 'Invoices'),
];
const ITEMS = [
  item(CORE_ID, 'core.app', 'core', true),
  item(TENANT_ID, 'tenant.orders', 'tenant', false),
  item(MODULE_ID, 'billing.invoices', 'module:billing', false),
  // A package row the tenant deleted has no record: it is not the list's.
  {
    ...item(CORE_ID, 'core.gone', 'core', true),
    attributes: { ...item(CORE_ID, 'core.gone', 'core', true).attributes, deleted: true },
  },
];
const BASE = {
  'GET /api/field-types': FIELD_TYPES,
  'GET /api/admin/config/types/ui-routes': () =>
    jsonApi(200, {
      data: { type: 'config-types', id: 'ui-routes', attributes: { name: 'ui-routes', displayName: 'Routes' } },
    }),
  'GET /api/collection-definitions/ui-routes': () =>
    jsonApi(200, { data: { type: 'collection-definitions', id: 'ui-routes', attributes: SCHEMA } }),
  'GET /api/ui-routes': () => list(ROUTES, '/api/ui-routes'),
  'GET /api/admin/config/types/ui-routes/items': () => list(ITEMS, '/api/admin/config/types/ui-routes/items'),
};
const PROPS = {
  configType: 'ui-routes',
  listRoute: 'core.routes',
  recordRoute: 'core.routes.edit',
  newRoute: 'core.routes.new',
  fieldEditors: { target: 'kn.route-target' },
};
const rowOf = (title: string): HTMLElement => {
  const row = screen.getByText(title).closest('tr');
  if (row === null) throw new Error(`no row for ${title}`);
  return row;
};

describe('the routes list (R32)', () => {
  it("shows each row's provenance, and the mark on a package row the tenant changed", async () => {
    const { requests } = renderBlock(ConfigEditor, PROPS, { api: BASE });
    expect(await screen.findByTestId('header-provenance')).toHaveTextContent('Provenance');
    await waitFor(() => expect(screen.getAllByTestId('config-provenance')).toHaveLength(3));
    const core = within(rowOf('App'));
    expect(core.getByTestId('config-provenance')).toHaveTextContent('Core');
    expect(core.getByTestId('config-modified')).toHaveTextContent('Modified');
    const tenant = within(rowOf('Orders'));
    expect(tenant.getByTestId('config-provenance')).toHaveTextContent('This workspace');
    expect(tenant.queryByTestId('config-modified')).toBeNull();
    expect(within(rowOf('Invoices')).getByTestId('config-provenance')).toHaveTextContent('Module billing');
    const read = requests.find((request) => request.path === '/api/admin/config/types/ui-routes/items');
    expect(read?.query.get('page[size]')).toBe('1000');
  });

  it('keeps the list when the provenance read is refused, its column empty', async () => {
    renderBlock(ConfigEditor, PROPS, {
      api: {
        ...BASE,
        'GET /api/admin/config/types/ui-routes/items': () =>
          jsonApi(403, { errors: [{ status: '403', code: 'FORBIDDEN', title: 'Forbidden' }] }),
      },
    });
    expect(await screen.findByText('Orders')).toBeVisible();
    expect(screen.getByTestId('header-provenance')).toBeVisible();
    expect(screen.queryByTestId('config-provenance')).toBeNull();
  });
});

describe('a route item (R33)', () => {
  const itemApi = {
    ...BASE,
    [`GET /api/ui-routes/${CORE_ID}`]: () => jsonApi(200, { data: route(CORE_ID, 'core.app', 'App') }),
    'GET /api/ui-views': () =>
      list(
        ['core.home', 'tenant.board'].map((name, n) => ({
          type: 'ui-views',
          id: `0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1${n}`,
          attributes: { name },
        })),
        '/api/ui-views',
      ),
  };

  it('shows where it came from and the mark above its form, and edits its target by kind', async () => {
    const { user, requests } = renderBlock(ConfigEditor, { ...PROPS, id: CORE_ID }, { api: itemApi });
    const line = await screen.findByTestId('config-item-provenance');
    expect(within(line).getByTestId('config-provenance')).toHaveTextContent('Core');
    expect(within(line).getByTestId('config-modified')).toBeVisible();
    expect(await screen.findByTestId('route-target')).toBeVisible();
    expect(screen.getByTestId('route-target-kind')).toHaveValue('view');
    const ref = screen.getByTestId('route-target-ref');
    await waitFor(() => expect(within(ref).getByRole('option', { name: 'tenant.board' })).toBeInTheDocument());
    await user.selectOptions(ref, 'tenant.board');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(requests.some((request) => request.method === 'PATCH')).toBe(true));
    const patch = requests.find((request) => request.method === 'PATCH');
    expect(
      (patch?.body as { data?: { attributes?: { target?: unknown } } } | undefined)?.data?.attributes?.target,
    ).toEqual({
      kind: 'view',
      ref: 'tenant.board',
    });
  });
});

describe('a new route (R33)', () => {
  const newApi = {
    ...BASE,
    'GET /api/components': () =>
      list(
        [
          { key: 'shell.view', placements: ['route'] },
          { key: 'kn.badge', placements: ['view'] },
        ].map((attributes, n) => ({
          type: 'components',
          id: `0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f2${n}`,
          attributes,
        })),
        '/api/components',
      ),
    'POST /api/ui-routes': () => jsonApi(201, { data: route(TENANT_ID, 'tenant.orders', 'Orders') }),
  };

  it("starts from the view's start values and offers only the components placed on routes", async () => {
    const { user, requests } = renderBlock(
      ConfigEditor,
      { ...PROPS, mode: 'new', startValues: { name: 'tenant.' } },
      { api: newApi },
    );
    const name = await screen.findByLabelText(/^Name/);
    expect(name).toHaveValue('tenant.');
    await user.type(name, 'orders');
    await user.type(screen.getByLabelText(/^Path/), '/orders');
    await user.type(screen.getByLabelText(/^Title/), 'Orders');
    await user.selectOptions(screen.getByTestId('route-target-kind'), 'component');
    const ref = screen.getByTestId('route-target-ref');
    await waitFor(() => expect(within(ref).getByRole('option', { name: 'shell.view' })).toBeInTheDocument());
    expect(within(ref).queryByRole('option', { name: 'kn.badge' })).toBeNull();
    await user.selectOptions(ref, 'shell.view');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(requests.some((request) => request.method === 'POST')).toBe(true));
    const post = requests.find((request) => request.method === 'POST');
    expect((post?.body as { data?: { attributes?: unknown } } | undefined)?.data?.attributes).toMatchObject({
      name: 'tenant.orders',
      path: '/orders',
      title: 'Orders',
      target: { kind: 'component', ref: 'shell.view' },
    });
  });

  it('edits an external target as a URL and whether it opens a new tab', async () => {
    const { user } = renderBlock(ConfigEditor, { ...PROPS, mode: 'new' }, { api: newApi });
    await user.selectOptions(await screen.findByTestId('route-target-kind'), 'external');
    expect(screen.queryByTestId('route-target-ref')).toBeNull();
    expect(screen.getByTestId('route-target-new-tab')).toBeChecked();
    await user.type(screen.getByTestId('route-target-url'), 'https://example.com/help');
    await user.click(screen.getByTestId('route-target-new-tab'));
    expect(screen.getByTestId('route-target-new-tab')).not.toBeChecked();
    expect(screen.getByTestId('route-target-url')).toHaveValue('https://example.com/help');
  });
});

describe('the target model', () => {
  it('reads the JSON text, and a blank or broken one as an empty view target', () => {
    expect(targetOf('{"kind":"redirect","ref":"core.app"}')).toEqual({ kind: 'redirect', ref: 'core.app' });
    expect(targetOf('')).toEqual({});
    expect(targetOf('[1]')).toEqual({});
    expect(targetOf('{oops')).toEqual({});
    expect(kindOf({})).toBe('view');
    expect(kindOf({ kind: 'nonsense' })).toBe('view');
    expect(JSON.parse(textOf({ kind: 'view', ref: 'a' }))).toEqual({ kind: 'view', ref: 'a' });
  });

  it('starts a new kind empty and keeps a picked view or component its params', () => {
    const view = { kind: 'view', ref: 'core.home', params: { collection: 'orders' } };
    expect(withKind(view, 'view')).toBe(view);
    expect(withKind(view, 'redirect')).toEqual({ kind: 'redirect', ref: '' });
    expect(withKind(view, 'external')).toEqual({ kind: 'external', url: '', newTab: true });
    expect(withRef(view, 'tenant.board')).toEqual({
      kind: 'view',
      ref: 'tenant.board',
      params: { collection: 'orders' },
    });
    expect(withRef({ kind: 'redirect', ref: 'a', params: { x: 1 } }, 'b')).toEqual({ kind: 'redirect', ref: 'b' });
    expect(withExternal({ kind: 'external', url: 'https://a.test', newTab: true }, { newTab: false })).toEqual({
      kind: 'external',
      url: 'https://a.test',
      newTab: false,
    });
  });
});
