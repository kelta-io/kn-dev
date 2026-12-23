import { useBlocks } from '@kn/blocks';
import { useT } from '@kn/ui';
import { screen, waitFor, within } from '@testing-library/react';
import { matchRoutes, Outlet, type RouteObject } from 'react-router';
import { describe, expect, it, vi } from 'vitest';
import type { ExposeKind } from '../boot/bundles.ts';
import type { UiRouteRow } from '../boot/loads.ts';
import { SLUG } from '../testing/fakes.ts';
import { list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { type BundleKeys, buildRoutes, bundleKeysOf, chromeOf, NO_BUNDLES, type PageRegistry } from './build.tsx';
import { PAGE_REGISTRY } from './registry.ts';
import { SHELL_RECORD_ACTIONS } from './shellActions.ts';
import { createRouteTable } from './table.ts';

/** A fake of the bundle loader: `values` by key, each load recorded; a key in `failing` fails. */
function fakeBundles(
  kinds: Readonly<Record<string, ExposeKind>>,
  values: Readonly<Record<string, unknown>> = {},
  failing: Set<string> = new Set(),
) {
  const load = vi.fn(async (key: string) => {
    if (failing.has(key)) {
      throw new Error(`${key} failed`);
    }
    return values[key];
  });
  const bundles: BundleKeys = { kindOf: (key) => kinds[key], load };
  return { bundles, load, failing };
}

/** The setup bundle's keys, as the seed's setup rows name them. */
const SETUP_KINDS: Readonly<Record<string, ExposeKind>> = {
  setup: 'chrome',
  'core.setup-hub': 'page',
  'core.collection-wizard': 'page',
  'core.collection-detail': 'page',
  'core.resource-browser': 'page',
  'core.users.sign-in-link': 'action',
};

const UUID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';

function tree(rows: readonly UiRouteRow[] = SEED_ROUTES): RouteObject[] {
  return buildRoutes(createRouteTable(rows), {
    registry: PAGE_REGISTRY,
    bundles: fakeBundles(SETUP_KINDS).bundles,
    layouts: { app: null, none: null },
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

function Opened2() {
  return (
    <div data-testid="bundle-chrome">
      <Outlet />
    </div>
  );
}

function Echo(props: Readonly<Record<string, unknown>>) {
  return <h1>{String(props.id)}</h1>;
}

const TEST_REGISTRY: PageRegistry = { ...PAGE_REGISTRY, 'test.page': () => Promise.resolve(Opened) };

const NoDialog = () => null;

/** Shows the map style the blocks read from the client settings. */
function SettingsPage() {
  const { settings } = useBlocks();
  return <h1>{String(settings['ui.map.style'])}</h1>;
}

/** Links one record of `x` through the blocks' `recordRoute`, as a reference cell does. */
function RecordLinkPage() {
  const { navigation } = useBlocks();
  const target = navigation.recordRoute?.('x', UUID) ?? null;
  return target === null ? null : <a href={navigation.href(target.route, target.params)}>record</a>;
}

/** Lists the labels of the record actions in reach, past the shell's own. */
function ActionsPage() {
  const t = useT();
  const { recordActions } = useBlocks();
  return (
    <h1>
      {Object.values(recordActions)
        .filter((a) => !Object.hasOwn(SHELL_RECORD_ACTIONS, a.key))
        .map((a) => t(a.labelKey))}
    </h1>
  );
}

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

  // Kn-dev spec p8/35 R2, R3: one home for the workspace root, the brand and the not-found page.
  describe('the home links', () => {
    const page = (name: string, path: string, extra: Partial<UiRouteRow> = {}) =>
      row({ name, path, target: { kind: 'component', ref: 'test.page' }, ...extra });
    const root = row({ name: 'core.root', path: '/', target: { kind: 'redirect', ref: 'core.app.home' } });
    const rows = [root, page('core.app.home', '/app/home'), page('x.desk', '/desk')];

    it('the workspace root opens the manifest home', async () => {
      const { router } = renderShell('/', { rows, home: 'x.desk', registry: TEST_REGISTRY });
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(router.state.location.pathname).toBe('/acme-co/desk');
    });

    it('the workspace root follows its row when home is null', async () => {
      const { router } = renderShell('/', { rows, home: null, registry: TEST_REGISTRY });
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(router.state.location.pathname).toBe('/acme-co/app/home');
    });

    it('a home that is the root row, or a redirect to it, does not loop', async () => {
      const looped = [...rows, row({ name: 'x.back', path: '/back', target: { kind: 'redirect', ref: 'core.root' } })];
      for (const home of ['core.root', 'x.back']) {
        const { router, unmount } = renderShell('/', { rows: looped, home, registry: TEST_REGISTRY });
        expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
        expect(router.state.location.pathname).toBe('/acme-co/app/home');
        unmount();
      }
    });

    it('a page a tenant put at the root is drawn there', async () => {
      const own = [page('x.front', '/'), page('x.desk', '/desk')];
      const { router } = renderShell('/', { rows: own, home: 'x.desk', registry: TEST_REGISTRY });
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(router.state.location.pathname).toMatch(/^\/acme-co\/?$/);
    });

    it('a table without a root row opens the home there, and is not-found without one', async () => {
      const portal = [page('core.portal.home', '/portal/home', { area: 'portal' })];
      const first = renderShell('/', { rows: portal, home: 'core.portal.home', registry: TEST_REGISTRY });
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(first.router.state.location.pathname).toBe('/acme-co/portal/home');
      first.unmount();
      renderShell('/', { rows: portal, home: null, registry: TEST_REGISTRY });
      expect(await screen.findByTestId('not-found-page')).toBeVisible();
    });

    it('the brand and the not-found page link to it, else to the app home, else nowhere', async () => {
      const cases: Array<[readonly UiRouteRow[], string | null, string | null]> = [
        [rows, 'x.desk', '/acme-co/desk'],
        [rows, null, '/acme-co/app/home'],
        // A redirect is followed: `core.app`, the default home, is one.
        [
          [...rows, row({ name: 'core.app', path: '/app', target: { kind: 'redirect', ref: 'x.desk' } })],
          'core.app',
          '/acme-co/desk',
        ],
        [[page('x.desk', '/desk')], null, null],
      ];
      for (const [table, home, href] of cases) {
        const { unmount } = renderShell('/no/such/page', { rows: table, home, registry: TEST_REGISTRY });
        const notFound = await screen.findByTestId('not-found-page');
        const link = within(notFound).queryByRole('link', { name: 'Go to the home page' });
        const brand = screen.getByTestId('brand-mark').closest('a');
        expect(link?.getAttribute('href') ?? null).toBe(href);
        expect(brand?.getAttribute('href') ?? null).toBe(href);
        unmount();
      }
    });
  });

  it('redirect_to_absent_route_is_not_found', async () => {
    renderShell('/gone', {
      rows: [row({ name: 'x.gone', path: '/gone', target: { kind: 'redirect', ref: 'x.private' } })],
    });
    expect(await screen.findByTestId('not-found-page')).toBeVisible();
    expect(screen.queryByText(/x\.private/)).toBeNull();
  });

  it('an external route replaces the entry and leaves the app', async () => {
    const { navigation } = renderShell('/docs', {
      rows: [row({ name: 'x.docs', path: '/docs', target: { kind: 'external', url: 'https://example.com/docs' } })],
    });
    await waitFor(() => expect(navigation.moves).toContainEqual(['replace', 'https://example.com/docs']));
  });

  it('a bad external url shows the placeholder and never navigates', async () => {
    const { navigation } = renderShell('/docs', {
      rows: [row({ name: 'x.docs', path: '/docs', target: { kind: 'external', url: 'javascript:alert(1)' } })],
    });
    expect(await screen.findByTestId('unknown-component')).toBeVisible();
    expect(navigation.moves).toEqual([]);
  });

  it('the seeded root redirects to the app home', async () => {
    const { router } = renderShell('/', { api: { 'GET /api/collections': () => list([]) } });
    expect(await screen.findByTestId('app-home-page')).toBeVisible();
    expect(router.state.location.pathname).toBe('/acme-co/app/home');
  });

  it('a row the caller may not open (a stale table) renders not-found in place', async () => {
    const { router } = renderShell('/x', {
      rows: [row({ name: 'x.page', path: '/x', permissions: ['A'], target: { kind: 'component', ref: 'test.page' } })],
      registry: TEST_REGISTRY,
      system: { A: false },
    });
    // spec p2/09a C3: the same page as a path the table does not have, with the new description.
    expect(await screen.findByTestId('not-found-page')).toHaveTextContent(
      'The address is wrong, or you do not have access to this page.',
    );
    expect(screen.queryByRole('heading', { name: 'Opened' })).toBeNull();
    expect(router.state.location.pathname).toBe('/acme-co/x');
  });

  it('a seeded setup page the caller may not open is not-found and loads no page of the bundle', async () => {
    const fake = fakeBundles(SETUP_KINDS, { setup: Opened2 });
    renderShell('/collections/new', { system: { VIEW_SETUP: true }, bundles: fake.bundles });
    expect(await screen.findByTestId('not-found-page')).toBeVisible();
    expect(fake.load).not.toHaveBeenCalledWith('core.collection-wizard');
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

  it('the blocks read the client settings the shell loaded (spec p2/05 → Map settings)', async () => {
    renderShell('/x', {
      rows: [row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'test.settings' } })],
      registry: { ...PAGE_REGISTRY, 'test.settings': () => Promise.resolve(SettingsPage) },
      settings: { 'ui.map.style': 'streets' },
    });
    expect(await screen.findByRole('heading', { name: 'streets' })).toBeVisible();
  });

  it("the blocks' record route carries the record's id, so a reference link resolves", async () => {
    renderShell('/x', {
      rows: [
        ...SEED_ROUTES,
        row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'test.record-link' } }),
      ],
      registry: { ...PAGE_REGISTRY, 'test.record-link': () => Promise.resolve(RecordLinkPage) },
    });
    expect(await screen.findByRole('link', { name: 'record' })).toHaveAttribute('href', `/${SLUG}/app/o/x/${UUID}`);
  });

  it('a view route naming the collection is its record route, before the generic record page', async () => {
    renderShell('/x', {
      rows: [
        ...SEED_ROUTES,
        row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'test.record-link' } }),
        row({
          name: 'x.thing',
          path: '/m/x/things/:id',
          target: { kind: 'view', ref: 'x.thing', params: { collection: 'x' } },
        }),
        row({
          name: 'x.things',
          path: '/m/x/things',
          target: { kind: 'view', ref: 'x.things', params: { collection: 'x' } },
        }),
      ],
      registry: { ...PAGE_REGISTRY, 'test.record-link': () => Promise.resolve(RecordLinkPage) },
    });
    expect(await screen.findByRole('link', { name: 'record' })).toHaveAttribute('href', `/${SLUG}/m/x/things/${UUID}`);
  });

  it('a view route the caller may not open is not the record route', async () => {
    renderShell('/x', {
      rows: [
        ...SEED_ROUTES,
        row({ name: 'x.page', path: '/x', target: { kind: 'component', ref: 'test.record-link' } }),
        row({
          name: 'x.thing',
          path: '/m/x/things/:id',
          permissions: ['NOT_HELD'],
          target: { kind: 'view', ref: 'x.thing', params: { collection: 'x' } },
        }),
      ],
      registry: { ...PAGE_REGISTRY, 'test.record-link': () => Promise.resolve(RecordLinkPage) },
    });
    expect(await screen.findByRole('link', { name: 'record' })).toHaveAttribute('href', `/${SLUG}/app/o/x/${UUID}`);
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

  describe('bundles (spec p2/09a → Router integration)', () => {
    const kinds: Readonly<Record<string, ExposeKind>> = {
      'b.chrome': 'chrome',
      'b.page': 'page',
      'b.action': 'action',
    };

    it('a route needs a bundle for its chrome, its target.ref and a key nested in params', () => {
      const { bundles } = fakeBundles(kinds);
      expect(
        bundleKeysOf(
          row({
            name: 'x',
            path: '/x',
            area: 'setup',
            chrome: 'b.chrome',
            target: { kind: 'component', ref: 'b.page', params: { deep: [{ actions: ['b.action', 'other'] }] } },
          }),
          bundles,
        ),
      ).toEqual(['b.chrome', 'b.page', 'b.action']);
    });

    // kn-dev spec p2/41 → How admin code stays out of a non-admin browser, item 5.
    it('bundle_keys_empty_outside_setup', async () => {
      const fake = fakeBundles(kinds, { 'b.chrome': Opened2, 'b.page': Opened });
      const appRow = row({
        name: 'x',
        path: '/x',
        area: 'app',
        chrome: 'b.chrome',
        target: { kind: 'component', ref: 'b.page', params: { actions: ['b.action'] } },
      });
      expect(bundleKeysOf(appRow, fake.bundles)).toEqual([]);
      expect(bundleKeysOf({ ...appRow, area: null }, fake.bundles)).toEqual([]);
      expect(chromeOf(appRow, fake.bundles)).toBe('app');
      expect(chromeOf({ ...appRow, area: 'setup' }, fake.bundles)).toBe('b.chrome');
      renderShell('/x', { rows: [appRow], bundles: fake.bundles });
      expect(await screen.findByTestId('unknown-component')).toHaveTextContent('b.page');
      expect(screen.queryByTestId('bundle-chrome')).toBeNull();
      expect(fake.load).not.toHaveBeenCalled();
    });

    it('an end-user route needs no bundle', () => {
      const { bundles } = fakeBundles(SETUP_KINDS);
      const home = SEED_ROUTES.find((r) => r.name === 'core.app.home');
      const records = SEED_ROUTES.find((r) => r.name === 'core.app.records');
      expect(home && bundleKeysOf(home, bundles)).toEqual([]);
      expect(records && bundleKeysOf(records, bundles)).toEqual([]);
      // Every seeded setup route needs the setup chrome.
      for (const setup of SEED_ROUTES.filter((r) => r.chrome === 'setup')) {
        expect(bundleKeysOf(setup, bundles), setup.name).toContain('setup');
      }
    });

    it('an end-user page loads nothing from a bundle', async () => {
      const fake = fakeBundles(SETUP_KINDS);
      renderShell('/app/home', { api: { 'GET /api/collections': () => list([]) }, bundles: fake.bundles });
      expect(await screen.findByTestId('app-home-page')).toBeVisible();
      expect(fake.load).not.toHaveBeenCalled();
    });

    it("a bundle's chrome and page render the route", async () => {
      const fake = fakeBundles(kinds, { 'b.chrome': Opened2, 'b.page': Opened });
      renderShell('/x', {
        rows: [
          row({
            name: 'x',
            path: '/x',
            area: 'setup',
            chrome: 'b.chrome',
            target: { kind: 'component', ref: 'b.page' },
          }),
        ],
        bundles: fake.bundles,
      });
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(screen.getByTestId('bundle-chrome')).toBeVisible();
    });

    it('an unknown key is still the unknown-component placeholder', async () => {
      renderShell('/x', {
        rows: [row({ name: 'x', path: '/x', target: { kind: 'component', ref: 'b.other' } })],
        bundles: fakeBundles(kinds).bundles,
      });
      expect(await screen.findByTestId('unknown-component')).toHaveTextContent('b.other');
    });

    it('a failed page load shows bundle-unavailable in the route chrome; Retry loads again', async () => {
      const fake = fakeBundles(kinds, { 'b.page': Opened }, new Set(['b.page']));
      const { user } = renderShell('/x', {
        rows: [
          row({ name: 'core.app.home', path: '/app/home', target: { kind: 'component', ref: 'test.page' } }),
          row({ name: 'x', path: '/x', area: 'setup', target: { kind: 'component', ref: 'b.page' } }),
        ],
        registry: TEST_REGISTRY,
        bundles: fake.bundles,
      });
      const notice = await screen.findByTestId('bundle-unavailable');
      expect(notice).toHaveAttribute('role', 'alert');
      expect(notice).toHaveTextContent('This part of Kelta could not be loaded.');
      await waitFor(() => expect(screen.getByRole('heading', { level: 1 })).toHaveFocus());
      // The app chrome stays: only the route's place shows the notice.
      expect(screen.getByTestId('user-menu-button')).toBeVisible();
      expect(screen.getByTestId('bundle-home')).toBeVisible();

      fake.failing.clear();
      await user.click(screen.getByTestId('bundle-retry'));
      expect(await screen.findByRole('heading', { name: 'Opened' })).toBeVisible();
      expect(screen.queryByTestId('bundle-unavailable')).toBeNull();
      expect(fake.load).toHaveBeenCalledTimes(2);
    });

    it('a failed chrome load shows the notice in the none chrome, without a home link it lacks', async () => {
      const fake = fakeBundles(kinds, {}, new Set(['b.chrome']));
      renderShell('/x', {
        rows: [
          row({
            name: 'x',
            path: '/x',
            area: 'setup',
            chrome: 'b.chrome',
            target: { kind: 'component', ref: 'test.page' },
          }),
        ],
        registry: TEST_REGISTRY,
        bundles: fake.bundles,
      });
      expect(await screen.findByTestId('bundle-unavailable')).toBeVisible();
      expect(screen.queryByTestId('user-menu-button')).toBeNull();
      expect(screen.queryByTestId('bundle-home')).toBeNull();
      expect(screen.queryByRole('heading', { name: 'Opened' })).toBeNull();
    });

    it("a bundle's record action joins the record page's actions, with its messages", async () => {
      const action = {
        key: 'b.action',
        labelKey: 'b.action.label',
        Dialog: NoDialog,
        messages: { 'b.action.label': 'Do the thing' },
      };
      const fake = fakeBundles(kinds, { 'b.action': action });
      renderShell('/x', {
        rows: [
          row({
            name: 'x',
            path: '/x',
            area: 'setup',
            target: { kind: 'component', ref: 'test.actions', params: { actions: ['b.action'] } },
          }),
        ],
        registry: { 'test.actions': () => Promise.resolve(ActionsPage) },
        bundles: fake.bundles,
      });
      expect(await screen.findByRole('heading', { name: 'Do the thing' })).toBeVisible();
      expect(fake.load).toHaveBeenCalledWith('b.action');
    });

    it('NO_BUNDLES exposes nothing', async () => {
      expect(NO_BUNDLES.kindOf('setup')).toBeUndefined();
      await expect(NO_BUNDLES.load('setup')).rejects.toThrow('no bundle exposes setup');
    });
  });
});
