import { act, screen, waitFor } from '@testing-library/react';
import { useEffect } from 'react';
import { describe, expect, it, vi } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
import { BareChrome } from '../chrome/parts.tsx';
import { renderShell } from '../testing/shell.tsx';
import { buildRoutes, NO_BUNDLES, type PageRegistry } from './build.tsx';
import { swapRoutes } from './rebuild.ts';
import { RouteError, ShellRoot } from './ShellRoot.tsx';
import { createRouteTable } from './table.ts';

function row(name: string, path: string, ref: string, extra: Partial<UiRouteRow> = {}): UiRouteRow {
  return {
    id: name,
    name,
    path,
    title: name,
    description: null,
    icon: null,
    area: 'app',
    chrome: 'app',
    target: { kind: 'component', ref },
    permissions: [],
    setupCategory: null,
    enabled: true,
    sortOrder: 0,
    ...extra,
  };
}

const mounts = vi.fn();

function Draft() {
  useEffect(() => mounts(), []);
  return (
    <div>
      <h1>{'Draft page'}</h1>
      <input aria-label="Draft" />
    </div>
  );
}

const Other = () => <h1>{'Other page'}</h1>;

const REGISTRY: PageRegistry = {
  'test.draft': () => Promise.resolve(Draft),
  'test.other': () => Promise.resolve(Other),
};

const BASENAME = '/acme-co';

function swap(router: Parameters<typeof swapRoutes>[0], rows: readonly UiRouteRow[]): Promise<void> {
  const table = createRouteTable(rows);
  const routes = buildRoutes(table, {
    registry: REGISTRY,
    bundles: NO_BUNDLES,
    layouts: { app: <AppChrome />, none: <BareChrome /> },
    root: <ShellRoot />,
    error: <RouteError />,
    shellPath: null,
  });
  return act(() => swapRoutes(router, routes, table, BASENAME));
}

describe('router/rebuild', () => {
  it('rebuild_keeps_mounted_page', async () => {
    mounts.mockClear();
    const rows = [row('x.draft', '/draft', 'test.draft')];
    const { router, user } = renderShell('/draft', { rows, registry: REGISTRY });
    const input = await screen.findByLabelText('Draft');
    await user.type(input, 'kept');

    await swap(router, [...rows, row('x.other', '/other', 'test.other')]);

    expect(screen.getByLabelText('Draft')).toBe(input);
    expect(input).toHaveValue('kept');
    expect(input).toHaveFocus();
    expect(mounts).toHaveBeenCalledTimes(1);
    await act(() => router.navigate('/other'));
    expect(await screen.findByRole('heading', { name: 'Other page' })).toBeVisible();
  });

  it('a renamed path replaces the URL and keeps the page, its focus and its query', async () => {
    const { router, user } = renderShell('/draft?tab=2', {
      rows: [row('x.draft', '/draft', 'test.draft')],
      registry: REGISTRY,
    });
    const input = await screen.findByLabelText('Draft');
    await user.type(input, 'kept');

    await swap(router, [row('x.draft', '/renamed', 'test.draft')]);

    expect(router.state.location.pathname).toBe(`${BASENAME}/renamed`);
    expect(router.state.location.search).toBe('?tab=2');
    expect(router.state.historyAction).toBe('REPLACE');
    expect(screen.getByLabelText('Draft')).toBe(input);
    expect(input).toHaveFocus();
    expect(screen.getByTestId('route-announcer')).toHaveTextContent('');
  });

  it('a hash survives, and the page still loads', async () => {
    const { router } = renderShell('/draft#main', {
      rows: [row('x.draft', '/draft', 'test.draft')],
      registry: REGISTRY,
    });
    const input = await screen.findByLabelText('Draft');

    await swap(router, [row('x.draft', '/draft', 'test.draft')]);

    expect(router.state.location.hash).toBe('#main');
    expect(screen.getByLabelText('Draft')).toBe(input);
  });

  it('a changed target remounts the new page', async () => {
    const { router } = renderShell('/draft', {
      rows: [row('x.draft', '/draft', 'test.draft')],
      registry: REGISTRY,
    });
    await screen.findByLabelText('Draft');

    await swap(router, [row('x.draft', '/draft', 'test.other')]);

    expect(await screen.findByRole('heading', { name: 'Other page' })).toBeVisible();
  });

  it('a navigation made while the swap loads is kept, not replaced by the page it left', async () => {
    // The collection wizard opens the record it created while that write's manifest change swaps
    // the tree: the swap must not put the wizard back.
    let release: () => void = () => {};
    const slow: PageRegistry = {
      ...REGISTRY,
      'test.other': () =>
        new Promise((resolve) => {
          release = () => resolve(Other);
        }),
    };
    const rows = [row('x.draft', '/draft', 'test.draft'), row('x.other', '/other', 'test.other')];
    const { router } = renderShell('/draft', { rows, registry: slow });
    await screen.findByLabelText('Draft');

    let navigated: Promise<void> = Promise.resolve();
    act(() => {
      navigated = router.navigate('/other');
    });
    await waitFor(() => expect(router.state.navigation.location?.pathname).toBe(`${BASENAME}/other`));
    const swapped = swap(router, rows);
    release();
    await swapped;
    await act(() => navigated);

    expect(router.state.location.pathname).toBe(`${BASENAME}/other`);
    expect(await screen.findByRole('heading', { name: 'Other page' })).toBeVisible();
  });

  it('a row the caller lost unmounts at once and shows not-found', async () => {
    const { router } = renderShell('/draft', {
      rows: [row('x.draft', '/draft', 'test.draft'), row('x.other', '/other', 'test.other')],
      registry: REGISTRY,
    });
    await screen.findByLabelText('Draft');

    await swap(router, [row('x.other', '/other', 'test.other')]);

    await waitFor(() => expect(screen.queryByLabelText('Draft')).toBeNull());
    expect(await screen.findByTestId('not-found-page')).toBeVisible();
  });
});
