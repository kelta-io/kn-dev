import { screen } from '@testing-library/react';
import { matchRoutes, type RouteObject } from 'react-router';
import { describe, expect, it } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { buildRoutes, type PageRegistry } from './build.tsx';
import { PAGE_REGISTRY } from './registry.ts';
import { createRouteTable } from './table.ts';

const UUID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';

function tree(rows: readonly UiRouteRow[] = SEED_ROUTES): RouteObject[] {
  return buildRoutes(createRouteTable(rows), {
    registry: PAGE_REGISTRY,
    layouts: { app: null, setup: null, none: null },
    root: null,
    error: null,
    shellPath: null,
  });
}

/** The id of the deepest route `path` matches, as the router picks it. */
function matched(path: string, routes = tree()): string | undefined {
  return matchRoutes(routes, path)?.at(-1)?.route.id;
}

function row(overrides: Partial<UiRouteRow> & Pick<UiRouteRow, 'name' | 'path' | 'target'>): UiRouteRow {
  return {
    id: overrides.name,
    area: 'app',
    chrome: 'app',
    title: overrides.name,
    description: null,
    icon: null,
    permissions: [],
    setupCategory: null,
    enabled: true,
    sortOrder: 0,
    ...overrides,
  };
}

function Opened() {
  return <h1>{'Opened'}</h1>;
}

function Echo(props: Readonly<Record<string, unknown>>) {
  return <h1>{String(props.id)}</h1>;
}

const TEST_REGISTRY: PageRegistry = { ...PAGE_REGISTRY, 'test.page': () => Promise.resolve(Opened) };

describe('router/build', () => {
  it('the route-tree table: each path opens its seeded route', () => {
    const table: Array<[string, string]> = [
      ['/', 'core.root'],
      ['/app', 'core.app'],
      ['/app/home', 'core.app.home'],
      ['/app/o/x', 'core.app.records'],
      ['/app/o/x/new', 'core.app.record-new'],
      [`/app/o/x/${UUID}`, 'core.app.record'],
      [`/app/o/x/${UUID}/edit`, 'core.app.record-edit'],
      ['/unauthorized', 'core.unauthorized'],
      ['/account/password', 'core.account.password'],
      ['/setup', 'core.setup'],
      ['/collections', 'core.collections'],
      ['/collections/new', 'core.collections.new'],
      [`/collections/${UUID}`, 'core.collections.detail'],
      [`/collections/${UUID}/edit`, 'core.collections.edit'],
      ['/resources', 'core.resources'],
      ['/resources/x', 'core.resources.records'],
      ['/resources/x/new', 'core.resources.record-new'],
      [`/resources/x/${UUID}`, 'core.resources.record'],
      [`/resources/x/${UUID}/edit`, 'core.resources.record-edit'],
      ['/users', 'core.users'],
      ['/users/new', 'core.users.new'],
      [`/users/${UUID}`, 'core.users.detail'],
      ['/login', '#login'],
      ['/auth/callback', '#callback'],
      ['/no/such/page', '#not-found'],
    ];
    expect(table.map(([path]) => [path, matched(path)])).toEqual(table);
  });

  it('static segments rank above parameters', () => {
    expect(matched('/collections/new')).toBe('core.collections.new');
    expect(matched('/users/new')).toBe('core.users.new');
    expect(matched('/app/o/x/new')).toBe('core.app.record-new');
    // Whatever the rows' order: ranking, not position, decides.
    const reversed = [...SEED_ROUTES].reverse().map((r, i) => ({ ...r, sortOrder: i }));
    expect(matched('/collections/new', tree(reversed))).toBe('core.collections.new');
  });

  it('a disabled row is no route', () => {
    const rows = SEED_ROUTES.map((r) => (r.name === 'core.users.new' ? { ...r, enabled: false } : r));
    expect(matched('/users/new', tree(rows))).toBe('core.users.detail');
  });

  it('an unknown component renders the placeholder', async () => {
    renderShell('/x', {
      rows: [row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'x.no-such-page' } })],
    });
    expect(await screen.findByTestId('unknown-component')).toHaveTextContent('x.no-such-page');
  });

  it('a target of an unsupported kind renders the placeholder', async () => {
    renderShell('/x', { rows: [row({ name: 'x.page', path: '/x', target: { kind: 'iframe', ref: 'x' } })] });
    expect(await screen.findByTestId('unknown-component')).toBeVisible();
  });

  it('a redirect resolves by name', async () => {
    const { router } = renderShell('/', {
      rows: [
        row({ name: 'x.root', path: '/', target: { kind: 'redirect', ref: 'x.home' } }),
        row({ name: 'x.home', path: '/somewhere/home', target: { kind: 'component', ref: 'test.page' } }),
      ],
      registry: TEST_REGISTRY,
    });
    expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
    expect(router.state.location.pathname).toBe('/acme-co/somewhere/home');
  });

  it('the seeded root redirects to the app home', async () => {
    const { router } = renderShell('/', { api: { 'GET /api/collections': () => list([]) } });
    expect(await screen.findByTestId('app-home-page')).toBeVisible();
    expect(router.state.location.pathname).toBe('/acme-co/app/home');
  });

  it('a missing permission renders access denied', async () => {
    const { router } = renderShell('/x', {
      rows: [row({ name: 'x.page', path: '/x', permissions: ['A'], target: { kind: 'component', ref: 'test.page' } })],
      registry: TEST_REGISTRY,
      system: { A: false },
    });
    expect(await screen.findByTestId('unauthorized-page')).toBeVisible();
    expect(screen.queryByRole('heading', { name: 'Opened' })).toBeNull();
    // In place: the URL stays.
    expect(router.state.location.pathname).toBe('/acme-co/x');
  });

  it('a missing permission on a seeded setup page renders access denied', async () => {
    renderShell('/collections', { system: { VIEW_SETUP: true } });
    expect(await screen.findByTestId('unauthorized-page')).toBeVisible();
  });

  it('any listed permission opens the route', async () => {
    renderShell('/x', {
      rows: [
        row({
          name: 'x.page',
          path: '/x',
          permissions: ['A', 'B', 'C'],
          target: { kind: 'component', ref: 'test.page' },
        }),
      ],
      registry: TEST_REGISTRY,
      system: { A: false, C: true },
    });
    expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
  });

  it('a route with no permissions opens for anyone', async () => {
    renderShell('/x', {
      rows: [row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'test.page' } })],
      registry: TEST_REGISTRY,
      system: {},
    });
    expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
  });

  it('a path no row matches renders the not-found page', async () => {
    renderShell('/no/such/page', { api: { 'GET /api/collections': () => list([]) } });
    expect(await screen.findByTestId('not-found-page')).toBeVisible();
  });

  it('a page reads its bound parameters', async () => {
    renderShell(`/things/${UUID}`, {
      rows: [
        row({
          name: 'x.thing',
          path: '/things/:id',
          target: { kind: 'component', ref: 'test.echo', params: { id: { $route: 'id' } } },
        }),
      ],
      registry: { 'test.echo': () => Promise.resolve(Echo) },
    });
    expect(await screen.findByRole('heading', { name: UUID })).toBeVisible();
  });
});
