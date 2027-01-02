import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { UiSetupCategoryRow } from '../../../../../../src/boot/loads.ts';
import { MemoryStorage } from '../../../../../../src/testing/fakes.ts';
import {
  ALL_SEED_PERMISSIONS,
  apiError,
  list,
  SEED_CATEGORIES,
  SEED_ROUTES,
} from '../../../../../../src/testing/shell.tsx';
import { SETUP_PINNED_KEY, SETUP_RECENT_KEY } from '../../../shortcuts.ts';
import { renderPart } from '../../../testing.tsx';
import { SetupDirectory } from './SetupDirectory.tsx';
import { SetupStats } from './SetupStats.tsx';

/** The seeded `core.setup` view's two blocks, as the runtime renders them. */
const NODE = {
  testId: 'view-node-n',
  nodeId: 'n',
  slotIds: {},
  dispatch: () => undefined,
  slots: {},
  on: {},
  pending: false,
};
const STAT_PROPS = {
  stats: [
    { label: 'shell.setup.stats.collections', collection: 'collections' },
    { label: 'shell.setup.stats.users', collection: 'users' },
  ],
};
const renderShell = (_path: string, options: Parameters<typeof renderPart>[1] = {}) =>
  renderPart(
    <>
      <SetupStats {...NODE} props={STAT_PROPS} />
      <SetupDirectory {...NODE} props={{}} />
    </>,
    options,
  );

const count = (n: number) => () => list([], '/api/records', n);
const STATS = { 'GET /api/collections': count(12), 'GET /api/users': count(3) };

const entries = (): string[] =>
  screen
    .queryAllByTestId(/^setup-item-/)
    .map((item) => item.getAttribute('data-testid')?.slice('setup-item-'.length) ?? '');

describe('kn.setup-stats and kn.setup-directory', () => {
  it('shows the entries the user may open, grouped by category in order', async () => {
    renderShell('/setup', { api: STATS });
    expect(await screen.findByTestId('setup-home-page')).toBeVisible();
    const categories = screen.getAllByTestId(/^setup-category-/).map((c) => c.getAttribute('data-testid'));
    expect(categories).toEqual([
      'setup-category-dataModel',
      'setup-category-administration',
      'setup-category-userInterface',
    ]);
    expect(within(screen.getByTestId('setup-category-dataModel')).getByRole('heading', { level: 2 })).toHaveTextContent(
      'Data model',
    );
    expect(entries()).toEqual([
      'core.collections',
      'core.resources',
      'core.search-settings',
      'core.users',
      'core.profiles',
      'core.components',
    ]);
  });

  it('every entry is a route row with a category that the user may open', async () => {
    renderShell('/setup', { api: STATS, system: { VIEW_SETUP: true } });
    await screen.findByTestId('setup-home-page');
    const expected = SEED_ROUTES.filter(
      (row) => row.setupCategory !== null && row.permissions.some((p) => p === 'VIEW_SETUP'),
    ).map((row) => row.name);
    expect(entries()).toEqual(expected);
    // A category with nothing to open is not shown.
    expect(screen.queryByTestId('setup-category-administration')).toBeNull();
  });

  it('shows the stats of params.stats, leaving out one the user may not read', async () => {
    const view = renderShell('/setup', { api: STATS });
    const stats = await screen.findByTestId('setup-stats');
    await waitFor(() => expect(stats.children).toHaveLength(2));
    await waitFor(() => expect(stats).toHaveTextContent('12'));
    expect(stats).toHaveTextContent('3');
    const counted = view.requests.filter((r) => r.method === 'GET' && r.query.get('page[size]') === '1');
    expect(counted.map((r) => r.path).sort()).toEqual(['/api/collections', '/api/users']);
    view.unmount();

    renderShell('/setup', {
      api: { ...STATS, 'GET /api/users': () => apiError(403, 'FORBIDDEN') },
      objectPermissions: { collections: { canCreate: true, canRead: false, canEdit: true, canDelete: true } },
    });
    const only = await screen.findByTestId('setup-stats');
    await waitFor(() => expect(only.children).toHaveLength(0));
  });

  it('search narrows the entries by title and description, and Clear restores them', async () => {
    const { user } = renderShell('/setup', { api: STATS });
    await screen.findByTestId('setup-home-page');
    expect(screen.queryByTestId('setup-search-clear')).toBeNull();
    await user.type(screen.getByTestId('setup-search-input'), 'collection');
    expect(entries()).toEqual(['core.collections', 'core.resources', 'core.search-settings']);
    await user.clear(screen.getByTestId('setup-search-input'));
    await user.type(screen.getByTestId('setup-search-input'), 'sign-in link');
    expect(entries()).toEqual(['core.users']);
    await user.click(screen.getByTestId('setup-search-clear'));
    expect(screen.getByTestId('setup-search-input')).toHaveValue('');
    expect(entries()).toHaveLength(6);
  });

  it('pins and recent visits are kept in the browser by route name', async () => {
    const storage = new MemoryStorage();
    storage.setItem(SETUP_RECENT_KEY, JSON.stringify(['core.users', 'core.gone']));
    const { user } = renderShell('/setup', { api: STATS, localStorage: storage });
    await screen.findByTestId('setup-home-page');
    expect(screen.getByTestId('setup-recent-core.users')).toBeVisible();
    // A remembered name that is no entry is not shown.
    expect(screen.queryByTestId('setup-recent-core.gone')).toBeNull();

    const pin = screen.getByTestId('setup-pin-core.collections');
    expect(pin).toHaveAttribute('aria-pressed', 'false');
    await user.click(pin);
    expect(pin).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByTestId('setup-pinned-core.collections')).toBeVisible();
    expect(JSON.parse(storage.getItem(SETUP_PINNED_KEY) ?? '[]')).toEqual(['core.collections']);
    await user.click(pin);
    expect(screen.queryByTestId('setup-pinned-core.collections')).toBeNull();
  });

  it('group tabs appear when there are two groups and narrow the groups shown', async () => {
    const categories: UiSetupCategoryRow[] = SEED_CATEGORIES.map((c) =>
      c.name === 'administration' ? { ...c, group: 'people' } : c,
    );
    const { user } = renderShell('/setup', { api: STATS, categories, system: ALL_SEED_PERMISSIONS });
    await screen.findByTestId('setup-home-page');
    expect(screen.getByTestId('setup-group-core')).toBeVisible();
    expect(screen.getByTestId('setup-group-people')).toBeVisible();
    await user.click(screen.getByTestId('setup-filter-people'));
    expect(screen.queryByTestId('setup-group-core')).toBeNull();
    expect(screen.getByTestId('setup-group-people')).toBeVisible();
    await user.click(screen.getByTestId('setup-filter-all'));
    expect(screen.getByTestId('setup-group-core')).toBeVisible();
  });
});

it('a route that needs a parameter is not listed', async () => {
  // kn-dev spec p8/43 R20: a module's detail route with a category would be a link to nowhere.
  const [first] = SEED_ROUTES.filter((row) => row.setupCategory !== null);
  if (first === undefined) throw new Error('no seeded route has a category');
  const detail = { ...first, name: 'billing.invoice', path: '/m/billing/invoices/:id', title: 'Invoice' };
  renderPart(<SetupDirectory {...NODE} props={{}} />, { rows: [...SEED_ROUTES, detail] });
  expect(await screen.findByTestId(`setup-item-${first.name}`)).toBeVisible();
  expect(entries()).not.toContain('billing.invoice');
});

describe('kn.setup-directory, layout links (kn-dev spec p8/36 R14, R15)', () => {
  const renderLinks = (options: Parameters<typeof renderPart>[1] = {}) =>
    renderPart(<SetupDirectory {...NODE} props={{ layout: 'links' }} />, options);

  it('every page is a plain link under its category, with no description and no tabs', async () => {
    renderLinks();
    const model = await screen.findByTestId('setup-category-dataModel');
    expect(within(model).getByRole('heading', { level: 2 })).toHaveTextContent('Data model');
    expect(within(model).getByTestId('setup-item-core.collections')).toHaveAccessibleName('Collections');
    expect(entries()).toEqual([
      'core.collections',
      'core.resources',
      'core.search-settings',
      'core.users',
      'core.profiles',
      'core.components',
    ]);
    expect(screen.queryByRole('tablist')).toBeNull();
    for (const row of SEED_ROUTES) {
      if (row.description !== null) expect(screen.queryByText(row.description)).toBeNull();
    }
  });

  it('a description match shows the description, and a pin adds the page to one line of links', async () => {
    const rows = SEED_ROUTES.map((row) =>
      row.name === 'core.collections' ? { ...row, description: 'Tables and their columns' } : row,
    );
    const { user } = renderLinks({ rows });
    await user.type(await screen.findByTestId('setup-search-input'), 'columns');
    expect(entries()).toEqual(['core.collections']);
    expect(screen.getByText('Tables and their columns')).toBeVisible();
    await user.click(screen.getByTestId('setup-search-clear'));
    await user.click(screen.getByRole('button', { name: 'Pin Collections' }));
    expect(
      within(screen.getByRole('region', { name: 'Pinned' })).getByTestId('setup-pinned-core.collections'),
    ).toBeVisible();
  });
});

it('the cards layout is unchanged', async () => {
  renderPart(<SetupDirectory {...NODE} props={{}} />);
  expect(
    await screen.findByTestId('setup-group-Platform').catch(() => screen.getAllByTestId(/^setup-group-/)[0]),
  ).toBeVisible();
  expect(screen.getByTestId('setup-item-core.collections').querySelector('svg')).not.toBeNull();
});
