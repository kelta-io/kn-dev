/** The view controller's state initializers and range writes (kn-dev spec p2/43 R31, R32). */
import type { ApiClient, ViewDefinition, ViewRenderDocumentEffectiveLimits } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import { sampleServer } from '../testing/harness.tsx';
import { ViewController } from './controller.ts';

const LIMITS: ViewRenderDocumentEffectiveLimits = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

const entry = { schema: { type: ['string', 'null'], maxLength: 40 }, default: null };
const range = (from: string, to: string) => ({ happenedAt: { gte: { $state: from }, lt: { $state: to } } });

const DEFINITION = {
  schemaVersion: 1,
  state: { from: entry, to: entry, prevFrom: entry, prevTo: entry },
  sources: {
    current: { kind: 'aggregate', activation: 'control', collection: 'events', filter: range('from', 'to') },
    previous: { kind: 'aggregate', activation: 'control', collection: 'events', filter: range('prevFrom', 'prevTo') },
    other: { kind: 'aggregate', activation: 'control', collection: 'events' },
  },
  actions: {},
  nodes: [
    {
      kind: 'component',
      id: 'range',
      type: 'kn.date-range-input',
      componentVersion: '1.0.0',
      props: {
        fromState: 'from',
        toState: 'to',
        previousFromState: 'prevFrom',
        previousToState: 'prevTo',
        defaultPreset: '7d',
      },
      slots: {},
      events: {},
    },
  ],
} as unknown as ViewDefinition;

function setup() {
  const server = sampleServer({});
  const reads: URLSearchParams[] = [];
  const get = vi.fn((path: string, options: { query?: readonly (readonly [string, string])[] } = {}) => {
    if (path.endsWith('/_aggregate')) {
      reads.push(new URLSearchParams(options.query?.map(([name, value]) => [name, value]) ?? []));
    }
    return Promise.resolve({
      data: { data: { type: 'record-aggregates', id: 'x', attributes: { total: 1, groups: [] } } },
    });
  });
  const controller = new ViewController(
    DEFINITION,
    LIMITS,
    {},
    {
      client: { ...server.client, get } as unknown as ApiClient,
      navigate: () => undefined,
      toast: () => undefined,
      message: () => undefined,
      loadFormula: () => Promise.reject(new Error('no formulas here')),
      formulaEnvironment: () => ({ now: '2026-03-31T12:00:00Z', tz: 'UTC' }),
      weekStart: 1,
      stateInit: (type) => (type === 'kn.date-range-input' ? 'date-range' : null),
    },
  );
  return { controller, reads };
}

const settled = async (): Promise<void> => {
  for (let i = 0; i < 8; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
};

describe('view controller (kn-dev spec p2/43)', () => {
  it('stateInit writes the range before any source starts; one read on load', async () => {
    const { controller, reads } = setup();
    // Written at construction, before start(): no source has read yet.
    expect(controller.stateValue('from')).toBe('2026-03-24T12:00:00Z');
    expect(controller.stateValue('prevTo')).toBe('2026-03-24T12:00:00Z');
    controller.start();
    await settled();
    expect(reads).toHaveLength(3);
    const current = reads.find((query) => query.get('filter[happenedAt][lt]') === '2026-03-31T12:00:00Z');
    expect(current?.get('filter[happenedAt][gte]')).toBe('2026-03-24T12:00:00Z');
    expect(reads.find((query) => query.get('filter[happenedAt][gte]') === '2026-03-17T12:00:00Z')).toBeDefined();
  });

  it('writeStates commits all or none; the bound sources read once more (R32)', async () => {
    const { controller, reads } = setup();
    controller.start();
    await settled();
    expect(controller.writeStates({ from: '2026-03-30T12:00:00Z', to: 42 })).toBe(false);
    expect(controller.stateValue('from')).toBe('2026-03-24T12:00:00Z');
    expect(
      controller.writeStates({
        from: '2026-03-30T12:00:00Z',
        to: '2026-03-31T12:00:00Z',
        prevFrom: '2026-03-29T12:00:00Z',
        prevTo: '2026-03-30T12:00:00Z',
      }),
    ).toBe(true);
    await settled();
    // Two bound sources, one read each; the unbound one is not read again.
    expect(reads).toHaveLength(5);
  });

  it('refreshState rereads the sources bound to the names, even with no value changed (R32)', async () => {
    const { controller, reads } = setup();
    controller.start();
    await settled();
    controller.refreshState(['from', 'to']);
    await settled();
    expect(reads).toHaveLength(4);
    expect(reads[3]?.get('filter[happenedAt][lt]')).toBe('2026-03-31T12:00:00Z');
  });
});
