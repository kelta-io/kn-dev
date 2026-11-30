/** `kn.map` in a view, through the shared core (kn-dev spec p2/45 R23–R28, p2/46 R25). */
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { apiAnswer, moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { MapNode } from './Map.tsx';

const SITES = [
  { id: 'n', attributes: { name: 'North site', where: { latitude: 52.1, longitude: 5.1 } } },
  { id: 's', attributes: { name: 'South site', where: { latitude: 48.8, longitude: 2.3 } } },
  { id: 'x', attributes: { name: 'Nowhere', where: null } },
].map((row) => ({ type: 'sites', ...row }));

const TILES = {
  'ui.map.tile-url': 'https://tiles.example.test/{z}/{x}/{y}.png',
  'ui.map.attribution': '© Example tiles',
};

const MESSAGES = {
  'kn.map.missing': { one: '{count} row has no location', other: '{count} rows have no location' },
};

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.map');
  if (entry === undefined) throw new Error('kn.map is not compiled');
  return new Map([...base, ['kn.map', { ...entry, Component: MapNode as never }]]);
}

async function mount(settings: Record<string, unknown> = {}, props: Record<string, unknown> = {}) {
  const definition = {
    state: { picked: { default: null, schema: { type: ['string', 'null'], maxLength: 64 } } },
    sources: { all: { kind: 'query', collection: 'sites', pageSize: 50, select: ['name', 'where'] } },
    nodes: [
      component('sites', 'kn.map', {
        source: 'all',
        rows: ['data'],
        location: ['attributes', 'where'],
        label: ['attributes', 'name'],
        selectState: 'picked',
        title: 'Sites',
        ...props,
      }),
    ],
  };
  const http = moduleHttp(
    definition,
    () => moduleAnswer(404, undefined),
    (effect) => (effect.path === '/api/sites' ? apiAnswer(200, { data: SITES, links: {} }) : undefined),
  );
  return renderCoreView({
    definition,
    manifest: { settings, messages: MESSAGES },
    registry: registry(),
    host: { http: http.http },
  });
}

beforeEach(() => {
  // jsdom lays nothing out: the map area measures 640 × 288.
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    x: 0,
    y: 0,
    left: 0,
    top: 0,
    right: 640,
    bottom: 288,
    width: 640,
    height: 288,
    toJSON: () => ({}),
  } as DOMRect);
});

afterEach(() => vi.restoreAllMocks());

const listButtons = () =>
  [...screen.getByTestId('kn-map-list').querySelectorAll('button')].map((button) => button.textContent);

describe('kn.map (view)', () => {
  it('with tiles the map is one tab stop; arrows pan; the list is always present', async () => {
    const view = await mount(TILES);
    const area = await screen.findByTestId('kn-map-area');
    expect(area.getAttribute('role')).toBe('application');
    expect(area.getAttribute('aria-roledescription')).toBe('map');
    expect(area.tabIndex).toBe(0);
    // Markers and zoom buttons are no tab stops: the list is the keyboard path.
    for (const element of area.querySelectorAll('button, a, [tabindex]')) {
      expect((element as HTMLElement).tabIndex).toBe(-1);
    }
    expect(screen.getAllByTestId('kn-map-marker').map((marker) => marker.dataset.key)).toEqual(['n', 's']);
    expect(area.querySelector('img')?.getAttribute('src')).toMatch(
      /^https:\/\/tiles\.example\.test\/\d+\/\d+\/\d+\.png$/,
    );
    expect(screen.getByTestId('kn-map-attribution').textContent).toBe('© Example tiles');
    expect(listButtons()).toEqual(['North site', 'South site']);
    expect(screen.getByTestId('kn-map-caption').textContent).toContain('1 row has no location');

    const before = area.dataset.center;
    area.focus();
    await userEvent.keyboard('{ArrowRight}');
    await view.settle();
    const after = screen.getByTestId('kn-map-area').dataset.center;
    expect(after).not.toBe(before);
    const [, beforeLon] = (before ?? '').split(',').map(Number);
    const [, afterLon] = (after ?? '').split(',').map(Number);
    expect(afterLon).toBeGreaterThan(beforeLon ?? 0);

    const zoom = Number(screen.getByTestId('kn-map-area').dataset.zoom);
    await userEvent.keyboard('+');
    await view.settle();
    expect(Number(screen.getByTestId('kn-map-area').dataset.zoom)).toBe(zoom + 1);
    expect(listButtons()).toEqual(['North site', 'South site']);
  });

  it('with no tile provider the list shows alone, with coordinates and Open in maps (R25)', async () => {
    const view = await mount();
    expect(screen.queryByTestId('kn-map-area')).toBeNull();
    expect(screen.queryAllByTestId('kn-map-marker')).toHaveLength(0);
    expect(listButtons()).toEqual(['North site', 'South site']);
    const links = screen.getAllByTestId('kn-map-open');
    expect(links).toHaveLength(2);
    await userEvent.click(links[0] as HTMLElement);
    await view.settle();
    expect(view.host.openExternal).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(view.host.openExternal.mock.calls[0])).toContain('openstreetmap.org');
  });

  it('a tile url with no attribution draws no tiles (R24)', async () => {
    await mount({ 'ui.map.tile-url': TILES['ui.map.tile-url'] });
    expect(screen.queryByTestId('kn-map-area')).toBeNull();
    expect(listButtons()).toEqual(['North site', 'South site']);
  });

  it('choosing a list entry writes its key and marks it pressed (R23)', async () => {
    const view = await mount(TILES);
    await userEvent.click(screen.getByRole('button', { name: 'South site' }));
    await view.settle();
    expect(screen.getByRole('button', { name: 'South site' }).getAttribute('aria-pressed')).toBe('true');
    const south = screen.getAllByTestId('kn-map-marker').find((marker) => marker.dataset.key === 's');
    expect(south?.dataset.selected).toBe('true');
  });

  it('locate is offered only where the host has the location capability (R2)', async () => {
    await mount(TILES, { locate: true });
    expect(screen.queryByTestId('kn-map-locate')).toBeNull();
  });
});
