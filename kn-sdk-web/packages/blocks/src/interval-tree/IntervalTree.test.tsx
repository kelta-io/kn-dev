/** `kn.interval-tree` in a view, through the shared core (kn-dev spec p4/16 G6, p2/46 R25). */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { AnswerResult, HttpEffect } from '@kn/ui-core';
import { fireEvent, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { apiAnswer, moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView, viewRender } from '../testing/coreView.tsx';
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

const FIXTURE = JSON.parse(
  readFileSync(
    path.resolve(
      path.dirname(fileURLToPath(import.meta.url)),
      '../../../../../kn-protocol/ui/conformance/render/models/kn.interval-tree.move.json',
    ),
    'utf8',
  ),
) as {
  context: Record<string, unknown>;
  manifest: Record<string, unknown>;
  steps: {
    input: { kind: string; id?: string; result?: { status: number; body: unknown } };
    expect: { effects: { kind: string; id: string; method?: string; path?: string; query?: [string, string][] }[] };
  }[];
};

const keyOf = (method: string, at: string, query: readonly (readonly unknown[])[] = []) =>
  `${method} ${at}?${query.map(([name, value]) => `${name}=${value}`).join('&')}`;

/** The core's fixture answers its reads and its first write: the board of `kn.interval-tree` with `move`. */
async function mountMoving() {
  const effects = new Map<string, string>();
  const answers = new Map<string, { status: number; body: unknown }>();
  for (const { input, expect: expected } of FIXTURE.steps) {
    if (input.kind === 'answer' && input.id !== undefined && input.result !== undefined) {
      const key = effects.get(input.id);
      if (key !== undefined && !answers.has(key)) answers.set(key, input.result);
    }
    for (const effect of expected.effects) {
      if (effect.kind === 'http' && effect.path !== undefined && effect.method !== undefined) {
        effects.set(effect.id, keyOf(effect.method, effect.path, effect.query));
      }
    }
  }
  const sent: HttpEffect[] = [];
  const answer = answers.get(keyOf('GET', '/api/ui-views/acme.page/render'));
  const served = answer?.body as { data: { attributes: { definition: Record<string, unknown> } } };
  // The whole view: the two timelines share one source, so its read names both lane fields.
  const { definition } = served.data.attributes;
  const harness = await renderCoreView({
    definition,
    context: FIXTURE.context,
    manifest: FIXTURE.manifest,
    host: {
      http: (effect) => {
        if (effect.method !== 'GET') sent.push(effect);
        if (effect.path === '/api/ui-views/acme.page/render') {
          const body = viewRender(definition, 'acme.page', 'app');
          return Promise.resolve({ status: 200, headers: {}, body } as AnswerResult);
        }
        const found = answers.get(keyOf(effect.method, effect.path, effect.query));
        return Promise.resolve(
          found === undefined ? apiAnswer(404, { errors: [] }) : apiAnswer(found.status, found.body),
        );
      },
    },
  });
  await harness.settle();
  return { ...harness, sent };
}

const trigger = (key: string) => document.querySelector<HTMLButtonElement>(`[data-move-trigger="${key}"]`);

describe('kn.interval-tree with move (view)', () => {
  afterEach(() => {
    vi.restoreAllMocks();
    Reflect.deleteProperty(document, 'elementFromPoint');
  });

  it('move from the dialog by keyboard', async () => {
    const harness = await mountMoving();
    const user = userEvent.setup();
    trigger('v1')?.focus();
    await user.keyboard('{Enter}');
    await user.keyboard('{Enter}');
    await harness.settle();
    const dialog = screen.getByRole('dialog');
    const start = dialog.querySelector('input[type="datetime-local"]') as HTMLInputElement;
    fireEvent.change(start, { target: { value: '2026-03-31T11:00' } });
    await harness.settle();
    start.focus();
    await user.keyboard('{Enter}');
    await harness.settle();
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(harness.sent.map((effect) => `${effect.method} ${effect.path}`)).toEqual(['PATCH /api/visits/v1']);
    await vi.waitFor(() => expect(document.activeElement).toBe(trigger('v1')));
  });

  it('a drag maps the pointer to the lane and the place, and never also selects', async () => {
    const harness = await mountMoving();
    const lanes = screen.getAllByTestId('view-node-board-tree-lane');
    const item = trigger('v1')?.closest('li') as HTMLElement;
    const track = item.closest('[data-track]') as HTMLElement;
    vi.spyOn(track, 'getBoundingClientRect').mockReturnValue({ width: 1000 } as DOMRect);
    // Over the second lane, without moving along the axis: the time is not part of the move.
    document.elementFromPoint = () => lanes[1] as Element;
    fireEvent.pointerDown(item, {
      isPrimary: true,
      button: 0,
      pointerId: 1,
      pointerType: 'mouse',
      clientX: 10,
      clientY: 10,
    });
    fireEvent.pointerMove(window, { pointerId: 1, clientX: 12, clientY: 90 });
    fireEvent.pointerUp(window, { pointerId: 1, clientX: 12, clientY: 90 });
    await harness.settle();
    const body = JSON.parse(JSON.stringify(harness.sent[0]?.body)) as { data: Record<string, unknown> };
    expect(body.data.attributes ?? {}).toEqual({});
    expect(body.data.relationships).toEqual({ technician: { data: { id: 'ben', type: 'people' } } });
  });
});
