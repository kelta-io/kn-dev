/** `kn.stat`'s web renderer through the shared core (kn-dev spec p2/43 R23, R25, R26; p2/46 R25). */
import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type BlocksNavigation, BlocksProvider } from '../context.tsx';
import { NO_FILES } from '../files.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { errorResponse, type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { ALL_ALLOWED } from '../testing/fixtures.ts';
import { FALLBACKS } from '../testing/harness.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { StatNode } from './Stat.tsx';

// The harness's core draws with the fixture locale (p2/46 R52): `⟦<kind>:<value>…⟧`.
const THREE = '⟦number:3|digits=3⟧';

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.stat');
  if (entry === undefined) throw new Error('kn.stat is not compiled');
  return new Map([...base, ['kn.stat', { ...entry, Component: StatNode as never }]]);
}

const NAVIGATION: BlocksNavigation = {
  href: (name) => `/${name}`,
  navigate: () => {},
  openExternal: () => {},
};

const PREVIOUS = { $source: 'previous', path: ['data', 'attributes', 'total'] };

type Answer = number | 'pending' | 'error';

function previous(answer: Answer) {
  return (request: FakeRequest): Response | Promise<Response | undefined> | undefined => {
    if (request.path !== '/api/events/_aggregate') return undefined;
    if (answer === 'pending') return new Promise<undefined>(() => {});
    if (answer === 'error') return errorResponse(500, 'INTERNAL_ERROR', 'Failed');
    return jsonResponse(200, {
      data: { type: 'record-aggregates', id: 'a', attributes: { total: answer, groups: [] } },
    });
  };
}

async function mount(props: Record<string, unknown>, answer: Answer = 2) {
  return renderCoreView({
    definition: {
      sources: { previous: { kind: 'aggregate', collection: 'events' } },
      nodes: [component('total', 'kn.stat', { label: 'Events', value: 3, compare: PREVIOUS, ...props })],
    },
    server: { collections: [], fieldTypes: [], intercept: previous(answer) },
    registry: registry(),
  });
}

describe('kn.stat (kn-dev spec p2/43)', () => {
  it('shows the value and a delta with an arrow and text, never colour alone (R25)', async () => {
    await mount({ format: { kind: 'integer' } });
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('⟦integer:3⟧');
    const delta = screen.getByTestId('kn-stat-delta');
    expect(delta.textContent).toContain('+50.0 % vs previous period');
    expect(delta.getAttribute('data-trend')).toBe('up');
    expect(delta.getAttribute('data-tone')).toBe('positive');
    expect(screen.getByTestId('kn-stat').getAttribute('aria-label')).toBe(
      'Events, ⟦integer:3⟧, +50.0 % vs previous period',
    );
  });

  it('goodDirection down turns an increase negative', async () => {
    await mount({ goodDirection: 'down' });
    expect(screen.getByTestId('kn-stat-delta').getAttribute('data-tone')).toBe('negative');
  });

  it('compare 0 shows the amount, with the compare label', async () => {
    await mount({ format: { kind: 'integer' }, compareLabel: 'vs last week' }, 0);
    expect(screen.getByTestId('kn-stat-delta').textContent).toContain('+⟦integer:3⟧ vs last week');
  });

  it('a pending comparison shows its own placeholder (R26)', async () => {
    await mount({}, 'pending');
    expect(screen.getByTestId('kn-stat-value').textContent).toBe(THREE);
    expect(screen.getByTestId('kn-stat-delta-loading')).toBeTruthy();
  });

  it('a failed comparison hides only the delta (R26)', async () => {
    await mount({}, 'error');
    expect(screen.getByTestId('kn-stat-value').textContent).toBe(THREE);
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
  });

  it('a value that is not a number shows a dash and says so (R23)', async () => {
    await mount({ value: 'abc', compare: 2 });
    expect(screen.getByTestId('kn-stat-value').textContent).toBe('—');
    expect(screen.getByTestId('kn-stat-not-a-number')).toBeTruthy();
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
  });

  it('a null value has no delta row', async () => {
    await mount({ value: null, compare: 2 });
    expect(screen.queryByTestId('kn-stat-delta')).toBeNull();
    expect(screen.queryByTestId('kn-stat-not-a-number')).toBeNull();
  });

  it('plain has a caption and no frame (kn-dev spec p8/36 R34)', async () => {
    await mount({ variant: 'plain', caption: 'across 4 teams' });
    const stat = screen.getByTestId('kn-stat');
    expect(stat.className).toContain('kn-stat-plain');
    expect(stat.className).not.toMatch(/\b(border|bg-surface|p-3)\b/);
    const delta = screen.getByTestId('kn-stat-delta');
    const caption = screen.getByTestId('kn-stat-caption');
    expect(caption.textContent).toBe('across 4 teams');
    // The delta first, then the caption, in the row and in the name.
    expect(delta.compareDocumentPosition(caption) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(stat.getAttribute('aria-label')).toBe(`Events, ${THREE}, +50.0 % vs previous period, across 4 teams`);
  });

  it('the label is the one link (R36)', async () => {
    const view = (routes: unknown[]) =>
      renderCoreView({
        definition: {
          nodes: [
            component('total', 'kn.stat', {
              label: 'Events',
              value: 3,
              route: 'records.list',
              params: { collection: 'events' },
            }),
          ],
        },
        server: { collections: [], fieldTypes: [] },
        manifest: { routes },
        registry: registry(),
        wrap: (children) => (
          <BlocksProvider navigation={NAVIGATION} permissions={ALL_ALLOWED} fallbacks={FALLBACKS} files={NO_FILES}>
            {children}
          </BlocksProvider>
        ),
      });
    const route = {
      name: 'records.list',
      area: 'app',
      path: '/records/:collection',
      permissions: [],
      target: { kind: 'component', ref: 'kn.record-list' },
    };
    const allowed = await view([route]);
    const link = screen.getByRole('link');
    expect(link).toHaveTextContent(/^Events$/);
    expect(screen.getAllByRole('link')).toHaveLength(1);
    fireEvent.click(link);
    await allowed.settle();
    expect(allowed.host.navigate).toHaveBeenCalledTimes(1);
    allowed.unmount();
    await view([]);
    expect(screen.queryByRole('link')).toBeNull();
    expect(screen.getByTestId('kn-stat-label')).toHaveTextContent('Events');
  });
});
