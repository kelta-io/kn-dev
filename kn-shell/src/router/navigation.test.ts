// Kn-dev spec ops/ui-portability R22, R23: blocks name a destination only as a route and its
// params; the web host turns it into a path, and an outside page leaves through `openExternal`
// (a tab without an opener, or a load of this page).
import { type BlocksNavigation, useBlocks } from '@kn/blocks';
import { screen, waitFor } from '@testing-library/react';
import { createElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { renderShell } from '../testing/shell.tsx';
import type { PageRegistry } from './build.tsx';
import { PAGE_REGISTRY } from './registry.ts';

function row(overrides: Pick<UiRouteRow, 'name' | 'path' | 'target'>): UiRouteRow {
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

const ROWS: readonly UiRouteRow[] = [
  row({ name: 'x.start', path: '/start', target: { kind: 'component', ref: 'test.start' } }),
  row({ name: 'x.thing', path: '/things/:id', target: { kind: 'component', ref: 'test.thing' } }),
  row({ name: 'x.out', path: '/out', target: { kind: 'external', url: 'https://example.com/docs', newTab: true } }),
];

let blocks: BlocksNavigation | null = null;

function Start() {
  blocks = useBlocks().navigation;
  return createElement('h1', null, 'Start');
}

function Thing() {
  return createElement('h1', null, 'Thing');
}

const REGISTRY: PageRegistry = {
  ...PAGE_REGISTRY,
  'test.start': () => Promise.resolve(Start),
  'test.thing': () => Promise.resolve(Thing),
};

afterEach(() => {
  blocks = null;
  vi.restoreAllMocks();
});

describe('router/navigation', () => {
  it('navigation by route and params', async () => {
    const open = vi.spyOn(window, 'open').mockImplementation(() => null);
    const { router, navigation } = renderShell('/start', { rows: ROWS, registry: REGISTRY });
    await screen.findByRole('heading', { name: 'Start' });
    const shell = blocks as BlocksNavigation;

    // A route and its params give the path; the block never builds one.
    expect(shell.href('x.thing', { id: '7' })).toBe('/acme-co/things/7');
    shell.navigate('x.thing', { id: '7' });
    expect(await screen.findByRole('heading', { name: 'Thing' })).toBeVisible();
    expect(router.state.location.pathname).toBe('/acme-co/things/7');

    // An external route target goes out through openExternal: a new tab without an opener.
    expect(shell.href('x.out')).toBe('https://example.com/docs');
    shell.navigate('x.out');
    expect(open).toHaveBeenCalledWith('https://example.com/docs', '_blank', 'noopener');
    expect(router.state.location.pathname).toBe('/acme-co/things/7');

    // A block's own way out (a module redirect answer) loads the page, as a new history entry.
    shell.openExternal({ url: 'https://pay.example.com/c/1', newTab: false });
    await waitFor(() => expect(navigation.moves).toContainEqual(['assign', 'https://pay.example.com/c/1']));
  });
});
