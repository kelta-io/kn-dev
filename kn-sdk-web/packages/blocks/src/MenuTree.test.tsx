import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { MenuTreeNode } from './MenuTree.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import { errorResponse, type FakeRequest, jsonResponse } from './testing/fakeServer.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { createViewRegistry } from './view-runtime/registry.tsx';

const ID = '019a3d6e-1111-7c3a-9b1e-4d2f8a6c0301';
const ITEMS = [
  { key: 'crm', label: 'CRM', children: [{ key: 'home', route: 'core.app.home' }] },
  { key: 'tail', route: 'core.app.home' },
];

function menus(refusal?: Response) {
  return (request: FakeRequest): Response | undefined => {
    if (request.path.includes(`/api/ui-menus/${ID}`)) {
      if (request.method === 'PATCH') {
        return refusal ?? jsonResponse(200, { data: { type: 'ui-menus', id: ID, attributes: { items: [] } } });
      }
      return jsonResponse(200, { data: { type: 'ui-menus', id: ID, attributes: { items: ITEMS } } }, { ETag: '"1"' });
    }
    if (/\/api\/(ui-routes|collections)/.test(request.path)) {
      return jsonResponse(200, { data: [] });
    }
    return undefined;
  };
}

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.menu-tree');
  if (entry === undefined) throw new Error('kn.menu-tree is not compiled');
  return new Map([...base, ['kn.menu-tree', { ...entry, Component: MenuTreeNode as never }]]);
}

const ROUTES = [
  { type: 'ui-routes', id: 'r1', attributes: { name: 'core.app.records', title: 'Records', path: '/r/:collection' } },
];

function coreMenus(refusal?: Response) {
  return (request: FakeRequest): Response | undefined => {
    if (request.path === '/api/ui-routes') return jsonResponse(200, { data: ROUTES });
    if (request.path === '/api/collections') {
      return jsonResponse(200, {
        data: [{ type: 'collections', id: 'c1', attributes: { name: 'accounts', displayName: 'Accounts' } }],
      });
    }
    return menus(refusal)(request);
  };
}

async function renderMenu(refusal?: Response) {
  return renderCoreView({
    definition: { nodes: [component('menu', 'kn.menu-tree', { id: ID })] },
    server: { collections: [], fieldTypes: [], intercept: coreMenus(refusal) },
    registry: registry(),
  });
}

describe('kn.menu-tree', () => {
  it('draws the core rows nested and saves an indent with If-Match', async () => {
    const user = userEvent.setup();
    const harness = await renderMenu();
    const group = await screen.findByTestId('menu-tree-item-crm');
    expect(group.querySelector('[role="group"] [data-testid="menu-tree-item-home"]')).not.toBeNull();
    expect(screen.getByTestId('menu-tree-item-home')).toHaveAttribute('aria-level', '2');
    expect(screen.getByTestId('menu-tree-save')).toBeDisabled();
    await user.click(screen.getByTestId('menu-tree-item-tail-indent'));
    await user.click(screen.getByTestId('menu-tree-save'));
    await harness.settle();
    const patch = harness.server.requests.find((r) => r.method === 'PATCH');
    expect(patch?.headers.get('If-Match')).toBe('"1"');
    expect(patch?.body).toMatchObject({
      data: { attributes: { items: [{ key: 'crm', children: [{ key: 'home' }, { key: 'tail' }] }] } },
    });
  });

  it('offers the parameters of a route with the collections', async () => {
    const user = userEvent.setup();
    await renderMenu();
    const route = await screen.findByTestId('menu-tree-item-tail-route');
    await user.clear(route);
    await user.type(route, 'core.app.records');
    expect(await screen.findByTestId('menu-tree-item-tail-param-collection')).toHaveValue('');
    expect(document.getElementById('menu-tree-item-tail-collections')?.textContent).toContain('Accounts');
  });

  it('shows a refusal at its item', async () => {
    const user = userEvent.setup();
    const refusal = jsonResponse(400, {
      errors: [
        {
          status: '400',
          code: 'INVALID',
          detail: 'No such route',
          source: { pointer: '/data/attributes/items/1/route' },
        },
      ],
    });
    const harness = await renderMenu(refusal);
    await user.click(await screen.findByTestId('menu-tree-add'));
    await user.click(screen.getByTestId('menu-tree-save'));
    await harness.settle();
    expect(await screen.findByTestId('menu-tree-item-tail-error')).toHaveTextContent('No such route');
  });

  it('draws a failed row read as a block error does, with Retry only when it may help', async () => {
    const user = userEvent.setup();
    let status = 500;
    const intercept = (request: FakeRequest): Response | undefined =>
      request.method === 'GET' && request.path === `/api/ui-menus/${ID}`
        ? errorResponse(status, status === 404 ? 'NOT_FOUND' : 'INTERNAL_ERROR', 'The menu could not be read')
        : coreMenus()(request);
    const harness = await renderCoreView({
      definition: { nodes: [component('menu', 'kn.menu-tree', { id: ID })] },
      server: { collections: [], fieldTypes: [], intercept },
      registry: registry(),
      wrap: (children) => <FakeBlocks server={sampleServer()}>{children}</FakeBlocks>,
    });
    expect(await screen.findByText('The menu could not be read')).toBeInTheDocument();
    status = 404;
    const reads = () => harness.server.requests.filter((r) => r.method === 'GET' && r.path === `/api/ui-menus/${ID}`);
    const before = reads().length;
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await harness.settle();
    expect(reads().length).toBe(before + 1);
    expect(await screen.findByTestId('fallback-not-found-record')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
  });
});
