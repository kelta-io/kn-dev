/** `kn.interval-tree` in a view, through the shared core (kn-dev spec p4/16 G6, p2/46 R25). */
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { apiAnswer, moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { IntervalTreeNode } from './IntervalTree.tsx';

const SPANS = [
  { id: 'c', parentId: 'a', name: 'query', start: 100, duration: 200 },
  { id: 'a', name: 'request', start: 0, duration: 400 },
  { id: 'b', parentId: 'a', name: 'auth', start: 10, duration: 50 },
  { id: 'd', parentId: 'c', name: 'pool', start: 110, duration: 10 },
].map(({ id, ...attributes }) => ({ type: 'spans', id, attributes }));

const PATHS = {
  id: ['id'],
  parent: ['attributes', 'parentId'],
  start: ['attributes', 'start'],
  duration: ['attributes', 'duration'],
  label: ['attributes', 'name'],
};

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.interval-tree');
  if (entry === undefined) throw new Error('kn.interval-tree is not compiled');
  return new Map([...base, ['kn.interval-tree', { ...entry, Component: IntervalTreeNode as never }]]);
}

async function mount(rows: unknown[] | null, props: Record<string, unknown> = {}) {
  const definition = {
    state: { span: { default: null, schema: { type: ['string', 'null'], maxLength: 64 } } },
    sources: {
      spans: { kind: 'query', collection: 'spans', pageSize: 50, select: ['name', 'parentId', 'start', 'duration'] },
    },
    nodes: [component('trace', 'kn.interval-tree', { source: 'spans', title: 'Spans', ...PATHS, ...props })],
  };
  const http = moduleHttp(
    definition,
    () => moduleAnswer(404, undefined),
    (effect) =>
      effect.path === '/api/spans'
        ? rows === null
          ? apiAnswer(500, { errors: [{ status: '500' }] })
          : apiAnswer(200, { data: rows, links: {} })
        : undefined,
  );
  const harness = await renderCoreView({ definition, registry: registry(), host: { http: http.http } });
  return { ...harness, reads: http.reads };
}

describe('kn.interval-tree (view)', () => {
  it('draws the rows nested in tree order, with the axis and the durations', async () => {
    await mount(SPANS, { select: 'span' });
    const rows = await screen.findAllByTestId('view-node-trace-tree-row');
    expect(rows.map((row) => row.dataset.depth)).toEqual(['0', '1', '1', '2']);
    const bars = screen.getAllByTestId('view-node-trace-tree-bar');
    expect(bars[2]?.style.left).toBe('25%');
    expect(bars[2]?.style.width).toBe('50%');
    const button = rows[2]?.querySelector('button') as HTMLButtonElement;
    // The core's duration text (the harness draws it in the fixture locale).
    expect(button.getAttribute('aria-label')).toMatch(/^query, .*200.* ms$/);
    expect(screen.getByTestId('view-node-trace-tree-axis').textContent).toMatch(/400.* ms/);
    expect(screen.getByRole('list').getAttribute('aria-label')).toBe('Spans');
  });

  it('a click selects the row', async () => {
    const harness = await mount(SPANS, { select: 'span' });
    const rows = await screen.findAllByTestId('view-node-trace-tree-row');
    const button = rows[2]?.querySelector('button') as HTMLButtonElement;
    expect(button.getAttribute('aria-pressed')).toBe('false');
    await userEvent.click(button);
    await harness.settle();
    expect(button.getAttribute('aria-pressed')).toBe('true');
  });

  it('without select the rows are not buttons one can press', async () => {
    await mount(SPANS);
    const rows = await screen.findAllByTestId('view-node-trace-tree-row');
    expect(rows[0]?.querySelector('button')?.disabled).toBe(true);
  });

  it('says when there are no rows', async () => {
    await mount([]);
    expect(await screen.findByTestId('view-node-trace-tree-empty')).toBeTruthy();
  });

  it('a failed read retries', async () => {
    const harness = await mount(null);
    expect(await screen.findByTestId('view-node-trace-tree-error')).toBeTruthy();
    const before = harness.reads.length;
    await userEvent.click(screen.getByRole('button', { name: 'Retry' }));
    await harness.settle();
    expect(harness.reads.length).toBeGreaterThan(before);
  });
});
