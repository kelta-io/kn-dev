/** `kn.chart`'s web renderer through the shared core (kn-dev spec p2/43 R17–R22, p2/46 R25). */
import { fireEvent, screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { component, renderCoreView, text } from '../testing/coreView.tsx';
import { errorResponse, type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { MESSAGES } from '../testing/render.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { ChartNode } from './Chart.tsx';

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.chart');
  if (entry === undefined) throw new Error('kn.chart is not compiled');
  return new Map([...base, ['kn.chart', { ...entry, Component: ChartNode as never }]]);
}

const groups = (rows: readonly (readonly [string | null, string, number])[]) => ({
  data: {
    type: 'record-aggregates',
    id: 'a',
    attributes: {
      groups: rows.map(([status, team, count]) => ({
        key: { status, team },
        label: { status: status ?? '(empty)' },
        count,
      })),
    },
  },
});

const RESULT = groups([
  ['open', 'a', 3],
  ['open', 'b', 1],
  ['closed', 'a', 2],
  [null, 'b', 1],
]);

const BASE = {
  title: 'By status',
  source: 'counts',
  rows: ['data', 'attributes', 'groups'],
  x: ['key', 'status'],
  xLabel: ['label', 'status'],
  measures: [{ value: ['count'], label: 'Tickets' }],
};

type Answer = unknown | 'pending' | 'error';

function answer(result: Answer) {
  return (request: FakeRequest): Response | Promise<Response | undefined> | undefined => {
    if (request.path !== '/api/tickets/_aggregate') return undefined;
    if (result === 'pending') return new Promise<undefined>(() => {});
    if (result === 'error') return errorResponse(500, 'INTERNAL_ERROR', 'Failed');
    return jsonResponse(200, result);
  };
}

async function mount(
  props: Record<string, unknown> = {},
  result: Answer = RESULT,
  extra: Record<string, unknown> = {},
) {
  return renderCoreView({
    definition: {
      sources: { counts: { kind: 'aggregate', collection: 'tickets', groupBy: ['status', 'team'] } },
      nodes: [component('chart', 'kn.chart', { ...BASE, ...props }, extra)],
      ...(extra.definition as Record<string, unknown> | undefined),
    },
    server: { collections: [], fieldTypes: [], intercept: answer(result) },
    registry: registry(),
  });
}

describe('kn.chart (kn-dev spec p2/43)', () => {
  it('draws one series group per measure, named from the data, with a table', async () => {
    await mount();
    const chart = screen.getByTestId('kn-chart');
    expect(within(chart).getAllByTestId('kn-chart-series')).toHaveLength(1);
    expect(screen.getByRole('img').getAttribute('aria-label')).toMatch(/^By status: Bar chart of Tickets, 3 points/);
    // First and last are those of the axis, as the person reads them.
    expect(screen.getByRole('img').getAttribute('aria-label')).toMatch(/[Oo]pen.*\(empty\)/);
    const table = screen.getByTestId('kn-chart-table');
    // A header row and one row per x value; the null key shows its label.
    expect(within(table).getAllByRole('row')).toHaveLength(4);
    expect(within(table).getByRole('rowheader', { name: '(empty)' })).toBeTruthy();
    const toggle = screen.getByTestId('kn-chart-table-toggle');
    expect(toggle.getAttribute('aria-expanded')).toBe('false');
    expect(table.className).toContain('sr-only');
    fireEvent.click(toggle);
    expect(toggle.getAttribute('aria-expanded')).toBe('true');
    expect(table.className).not.toContain('sr-only');
    // The marks carry the raw keys; every text is a text node: nothing loads a URL (R21).
    expect(screen.getAllByTestId('kn-chart-mark').map((mark) => mark.getAttribute('data-x'))).toEqual([
      'open',
      'closed',
      '',
    ]);
    expect(chart.querySelectorAll('[href]')).toHaveLength(0);
  });

  it('a line series is one path at any point count (R22)', async () => {
    const many = {
      data: {
        type: 'record-aggregates',
        id: 'a',
        attributes: {
          groups: Array.from({ length: 300 }, (_, i) => ({
            key: { at: new Date(Date.UTC(2026, 0, 1) + i * 3_600_000).toISOString() },
            count: i % 5,
          })),
        },
      },
    };
    await mount({ kind: 'line', x: ['key', 'at'], xLabel: undefined, xType: 'time' }, many);
    const series = screen.getAllByTestId('kn-chart-series');
    expect(series).toHaveLength(1);
    expect(series[0]?.tagName.toLowerCase()).toBe('path');
    expect(series[0]?.getAttribute('d')?.startsWith('M')).toBe(true);
  });

  it('a point between two gaps is a dot', async () => {
    await mount({ kind: 'line' }, groups([['north', 'north', 20]]));
    expect(screen.getByTestId('kn-chart-alone').getAttribute('d')).toMatch(/^M[\d.]+,[\d.]+h0$/);
  });

  it('legend toggles a series through the core and keeps one', async () => {
    const harness = await mount({ seriesBy: ['key', 'team'] });
    const items = () => screen.getAllByTestId('kn-chart-legend-item');
    expect(items()).toHaveLength(2);
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(2);
    fireEvent.click(items()[0] as HTMLElement);
    await harness.settle();
    expect(items()[0]?.getAttribute('aria-pressed')).toBe('false');
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(1);
    // The last shown series cannot be hidden.
    fireEvent.click(items()[1] as HTMLElement);
    await harness.settle();
    expect(items()[1]?.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(1);
    fireEvent.click(items()[0] as HTMLElement);
    await harness.settle();
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(2);
  });

  it('choosing a bar runs the node’s select event (R20)', async () => {
    const harness = await renderCoreView({
      definition: {
        state: { picked: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } },
        sources: { counts: { kind: 'aggregate', collection: 'tickets', groupBy: ['status', 'team'] } },
        actions: { mark: { kind: 'setState', name: 'picked', value: 'chosen' } },
        nodes: [
          component('chart', 'kn.chart', BASE, { events: { select: ['mark'] } }),
          text('shown', { $state: 'picked' }),
        ],
      },
      server: { collections: [], fieldTypes: [], intercept: answer(RESULT) },
      registry: registry(),
    });
    const mark = screen.getAllByTestId('kn-chart-mark').find((node) => node.getAttribute('data-x') === 'closed');
    fireEvent.click(mark as Element);
    await harness.settle();
    expect(screen.getByTestId('view-node-shown').textContent).toBe('chosen');
  });

  it('one tab stop: arrows move a cursor a polite region reads', async () => {
    await mount();
    const drawing = screen.getByRole('img');
    expect(drawing.getAttribute('tabindex')).toBe('0');
    fireEvent.keyDown(drawing, { key: 'End' });
    const readout = screen.getByTestId('kn-chart-readout');
    expect(readout.getAttribute('aria-live')).toBe('polite');
    expect(readout.textContent).toMatch(/^\(empty\): Tickets ⟦number:1/);
    fireEvent.keyDown(drawing, { key: 'Home' });
    expect(readout.textContent).toMatch(/^open: Tickets ⟦number:3/);
    fireEvent.blur(drawing);
    expect(readout.textContent).toBe('');
  });

  it('pending, error and empty states (R17)', async () => {
    const pending = await mount({}, 'pending');
    expect(screen.getByTestId('kn-chart-loading')).toBeTruthy();
    pending.unmount();
    const failed = await mount({}, 'error');
    expect(screen.getByTestId('kn-chart-error')).toBeTruthy();
    failed.unmount();
    const empty = await mount({}, groups([]));
    expect(screen.getByTestId('kn-chart-empty').textContent).toBe(MESSAGES['blocks.chart.empty']);
    empty.unmount();
    // Every value null is empty too.
    await mount({ measures: [{ value: ['missing'], label: 'Tickets' }] });
    expect(screen.getByTestId('kn-chart-empty')).toBeTruthy();
  });

  it('a failed source retries through the core', async () => {
    let calls = 0;
    const harness = await renderCoreView({
      definition: {
        sources: { counts: { kind: 'aggregate', collection: 'tickets', groupBy: ['status', 'team'] } },
        nodes: [component('chart', 'kn.chart', BASE)],
      },
      server: {
        collections: [],
        fieldTypes: [],
        intercept: (request) => {
          if (request.path !== '/api/tickets/_aggregate') return undefined;
          calls += 1;
          return calls === 1 ? errorResponse(500, 'INTERNAL_ERROR', 'Failed') : jsonResponse(200, RESULT);
        },
      },
      registry: registry(),
    });
    fireEvent.click(within(screen.getByTestId('kn-chart-error')).getByRole('button'));
    await harness.settle();
    expect(calls).toBe(2);
    expect(screen.getAllByTestId('kn-chart-series')).toHaveLength(1);
  });

  it('shows the truncation caption past maxPoints (R15)', async () => {
    await mount({ maxPoints: 2 });
    expect(screen.getByTestId('kn-chart-truncated').textContent).toContain('2 of 3');
  });

  it('horizontal bars keep a long label whole in its tooltip and the table (kn-dev spec p8/36 R39)', async () => {
    const long = 'Waiting for the second reviewer to answer the customer';
    const harness = await mount(
      { orientation: 'horizontal', xLabel: undefined },
      {
        data: {
          type: 'record-aggregates',
          id: 'a',
          attributes: {
            groups: [
              { key: { status: 'w' }, label: { status: long }, count: 4 },
              { key: { status: 'd' }, label: { status: 'Done' }, count: 1 },
            ],
          },
        },
      },
    );
    const labels = screen.getAllByTestId('kn-chart-label');
    expect(labels.map((label) => label.textContent)).toEqual([long, 'Done']);
    expect(labels[0]).toHaveAttribute('title', long);
    expect(within(screen.getByTestId('kn-chart-table')).getByRole('rowheader', { name: long })).toBeTruthy();
    expect(screen.getAllByTestId('kn-chart-value').map((value) => value.textContent)).toEqual([
      '⟦number:4|digits=3⟧',
      '⟦number:1|digits=3⟧',
    ]);
    // One bar is the whole domain and the other a quarter of it.
    const bars = screen.getAllByTestId('kn-chart-mark').map((mark) => mark.querySelector('svg')?.style.width);
    expect(bars).toEqual(['100%', '25%']);
    const drawing = screen.getByRole('img');
    fireEvent.keyDown(drawing, { key: 'ArrowDown' });
    fireEvent.keyDown(drawing, { key: 'ArrowDown' });
    expect(screen.getByTestId('kn-chart-readout').textContent).toMatch(/^Done: /);
    harness.unmount();
  });

  const COUNTS = groups([
    ['open', 'a', 3],
    ['closed', 'a', 1],
  ]);

  it('a share is a ring with its total and a list of its parts (kn-dev spec p11/04 R27)', async () => {
    const harness = await mount({ kind: 'share' }, COUNTS);
    expect(screen.getAllByTestId('kn-chart-mark')).toHaveLength(2);
    expect(screen.getByTestId('kn-chart-total').textContent).toMatch(/^⟦number:4/);
    const parts = screen.getAllByTestId('kn-chart-part').map((part) => part.textContent);
    expect(parts[0]).toMatch(/^open⟦.*0\.75.*⟧⟦number:3/);
    fireEvent.keyDown(screen.getByRole('img'), { key: 'Home' });
    expect(screen.getByTestId('kn-chart-readout').textContent).toMatch(/^open: Tickets ⟦number:3.*0\.75/);
    harness.unmount();
  });

  it('says why it drew bars for a share that cannot be one (R27)', async () => {
    await mount({ kind: 'share', seriesBy: ['key', 'team'] });
    expect(screen.getByTestId('kn-chart-instead').textContent).toBe(MESSAGES['blocks.chart.instead.series']);
    expect(screen.queryByTestId('kn-chart-total')).toBeNull();
  });

  it('a percent stack reads each value with its share (R27)', async () => {
    await mount({ seriesBy: ['key', 'team'], stacked: 'percent' });
    fireEvent.keyDown(screen.getByRole('img'), { key: 'Home' });
    expect(screen.getByTestId('kn-chart-readout').textContent).toMatch(/0\.75.*0\.25/);
  });

  it('a scatter puts a point at each pair of values (R28)', async () => {
    const pairs = {
      data: {
        type: 'record-aggregates',
        id: 'a',
        attributes: {
          groups: [
            { key: { status: 'open' }, label: { status: 'Open' }, count: 2, amount: 10 },
            { key: { status: 'closed' }, label: { status: 'Closed' }, count: 5, amount: 40 },
          ],
        },
      },
    };
    await mount(
      {
        kind: 'scatter',
        measures: [
          { value: ['count'], label: 'Tickets' },
          { value: ['amount'], label: 'Amount' },
        ],
      },
      pairs,
    );
    expect(screen.getAllByTestId('kn-chart-mark').map((mark) => mark.tagName.toLowerCase())).toEqual(['path', 'path']);
    expect(screen.getByTestId('kn-chart-axes').textContent).toBe('Across: Tickets. Up: Amount.');
    fireEvent.keyDown(screen.getByRole('img'), { key: 'ArrowRight' });
    fireEvent.keyDown(screen.getByRole('img'), { key: 'ArrowRight' });
    expect(screen.getByTestId('kn-chart-readout').textContent).toMatch(
      /^Closed: Tickets ⟦number:5.*, Amount ⟦number:40/,
    );
    const table = screen.getByTestId('kn-chart-table');
    expect(
      within(table)
        .getAllByRole('columnheader')
        .map((head) => head.textContent),
    ).toContain('Tickets');
  });

  it('a reference line is drawn, named and read (R29)', async () => {
    await mount({ reference: 2, referenceLabel: 'Target' }, COUNTS);
    expect(screen.getByTestId('kn-chart-reference').textContent).toMatch(/^Target: ⟦number:2/);
    expect(screen.getByRole('img').getAttribute('aria-label')).toMatch(/Target: ⟦number:2/);
    expect(within(screen.getByTestId('kn-chart-table')).getByRole('rowheader', { name: 'Target' })).toBeTruthy();
  });

  it('patterns tell series apart where colours may not (R30)', async () => {
    await mount({ seriesBy: ['key', 'team'] });
    const [first, second] = screen.getAllByTestId('kn-chart-series');
    expect(first?.getAttribute('style')).toBeNull();
    const tile = /url\("?#(.+?)"?\)/.exec(second?.getAttribute('style') ?? '')?.[1];
    expect(document.getElementById(tile ?? '')?.tagName.toLowerCase()).toBe('pattern');
    expect(second?.getAttribute('class')).toContain('forced-colors:');
  });
});
