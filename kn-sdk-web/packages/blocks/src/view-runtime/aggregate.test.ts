/** The `aggregate` source (kn-dev spec p2/43 R9–R12), on the headless controller over a fake client. */
import type { ApiClient, ViewDefinition, ViewRenderDocumentEffectiveLimits } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import { sampleServer } from '../testing/harness.tsx';
import { aggregatePairs, bucketLabel } from './aggregate.ts';
import { structureProblems } from './check.ts';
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

const MESSAGES: Readonly<Record<string, string>> = {
  'kn.chart.empty-key': '(empty)',
  'kn.value.true': 'Yes',
  'kn.value.false': 'No',
};

const DEFINITIONS: Readonly<Record<string, unknown>> = {
  tickets: {
    displayField: 'title',
    fields: [
      { name: 'title', type: 'STRING' },
      {
        name: 'status',
        type: 'PICKLIST',
        picklist: {
          values: [
            { value: 'open', label: 'Open' },
            { value: 'done', label: 'Done' },
          ],
        },
      },
      { name: 'owner', type: 'LOOKUP', reference: { target: 'people', targetField: 'id', relationshipType: 'LOOKUP' } },
      { name: 'urgent', type: 'BOOLEAN' },
      { name: 'openedAt', type: 'DATETIME' },
    ],
  },
  people: { displayField: 'name', fields: [{ name: 'name', type: 'STRING' }] },
};

interface Seen {
  readonly path: string;
  readonly query: URLSearchParams;
}

function page(
  source: Readonly<Record<string, unknown>>,
  state: Readonly<Record<string, unknown>> = {},
): ViewDefinition {
  return {
    schemaVersion: 1,
    state,
    sources: { counts: { kind: 'aggregate', activation: 'control', collection: 'tickets', ...source } },
    actions: {},
    nodes: [],
  } as unknown as ViewDefinition;
}

function setup(definition: ViewDefinition, groups: readonly unknown[], extra: Record<string, unknown> = {}) {
  const server = sampleServer({});
  const seen: Seen[] = [];
  const get = vi.fn((path: string, options: { query?: readonly (readonly [string, string])[] } = {}) => {
    const query = new URLSearchParams(options.query?.map(([name, value]) => [name, value]) ?? []);
    seen.push({ path, query });
    const definitionOf = /^\/api\/collection-definitions\/(.+)$/.exec(path);
    if (definitionOf !== null) {
      return Promise.resolve({
        data: { data: { attributes: DEFINITIONS[decodeURIComponent(definitionOf[1] ?? '')] } },
      });
    }
    if (path === '/api/people') {
      // The caller reads only p-1: p-2 is outside its read scope.
      return Promise.resolve({ data: { data: [{ id: 'p-1', type: 'people', attributes: { name: 'Ada' } }] } });
    }
    return Promise.resolve({
      data: {
        data: {
          type: 'record-aggregates',
          id: '0'.repeat(32),
          attributes: { groupBy: [], total: 3, groups, ...extra },
        },
      },
    });
  });
  const client = { ...server.client, get } as unknown as ApiClient;
  const controller = new ViewController(
    definition,
    LIMITS,
    {},
    {
      client,
      navigate: () => undefined,
      toast: () => undefined,
      message: (key) => MESSAGES[key],
      loadFormula: () => Promise.reject(new Error('no formulas here')),
      formulaEnvironment: () => ({ now: '2026-11-27T00:00:00Z', tz: 'Europe/Amsterdam' }),
    },
  );
  controller.start();
  return { controller, calls: () => seen, aggregates: () => seen.filter((call) => call.path.endsWith('/_aggregate')) };
}

const settled = async (): Promise<void> => {
  for (let i = 0; i < 8; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
};

describe('aggregate source (kn-dev spec p2/43)', () => {
  it('checks its shape at its members (R9, R11)', () => {
    const valid = { schemaVersion: 1, state: {}, actions: {}, nodes: [] };
    const codes = (source: Readonly<Record<string, unknown>>) =>
      structureProblems({
        ...valid,
        sources: { counts: { kind: 'aggregate', collection: 'tickets', ...source } },
      }).map((problem) => `${problem.code} ${problem.pointer}`);
    expect(codes({ groupBy: ['status'], sumOf: ['amount'], timeBucket: 'auto' })).toEqual([]);
    // A binding to no state entry is the binding check's, at the member.
    expect(codes({ timeBucket: { $state: 'unit' } }).every((line) => line.endsWith('/sources/counts/timeBucket'))).toBe(
      true,
    );
    expect(codes({ timeBucket: { $state: 'unit' } })).toHaveLength(1);
    expect(codes({ timeBucket: 'fortnight' })).toEqual(['VIEW_SOURCE_INVALID /sources/counts/timeBucket']);
    expect(codes({ groupBy: ['a', 'b', 'c', 'd', 'e', 'f'] })).toEqual(['VIEW_SOURCE_INVALID /sources/counts/groupBy']);
    expect(codes({ groupBy: [] })).toEqual(['VIEW_SOURCE_INVALID /sources/counts/groupBy']);
    expect(codes({ avgOf: 'amount' })).toEqual(['VIEW_SOURCE_INVALID /sources/counts/avgOf']);
    expect(codes({ select: ['title'] })).toEqual(['VIEW_SOURCE_INVALID /sources/counts/select']);
  });

  it('sends the runtime zone, only with timeBucket (R10)', async () => {
    const bucketed = setup(
      page(
        {
          groupBy: ['openedAt'],
          timeBucket: 'hour',
          filter: { openedAt: { gte: { $state: 'from' }, lt: '2026-11-28T00:00:00Z' } },
        },
        { from: { schema: { type: 'string' }, default: '2026-11-27T00:00:00Z' } },
      ),
      [],
    );
    await settled();
    const [call] = bucketed.aggregates();
    expect(call?.path).toBe('/api/tickets/_aggregate');
    expect(call?.query.get('timeBucket')).toBe('hour');
    expect(call?.query.get('timeZone')).toBe('Europe/Amsterdam');
    expect(call?.query.get('filter[openedAt][gte]')).toBe('2026-11-27T00:00:00Z');
    expect(call?.query.get('groupBy')).toBe('openedAt');

    const plain = setup(page({ sumOf: ['amount'] }), []);
    await settled();
    expect(plain.aggregates()[0]?.query.has('timeZone')).toBe(false);
    // No groupBy: no definition read, the answer as it came.
    expect(plain.calls()).toHaveLength(1);
    expect(plain.controller.resolve({ $source: 'counts', path: ['data', 'attributes', 'total'] })).toEqual({
      kind: 'value',
      value: 3,
    });
  });

  it('a bound timeBucket is an input: a change reads once more', async () => {
    const bound = setup(
      page(
        { groupBy: ['openedAt'], timeBucket: { $state: 'unit' } },
        { unit: { schema: { type: 'string' }, default: 'day' } },
      ),
      [],
    );
    await settled();
    expect(bound.aggregates().map((call) => call.query.get('timeBucket'))).toEqual(['day']);
    bound.controller.writeState('unit', 'month');
    await settled();
    expect(bound.aggregates().map((call) => call.query.get('timeBucket'))).toEqual(['day', 'month']);
  });

  it('labels picklist, reference, boolean, null and bucket keys (R12)', async () => {
    const groups = [
      { key: { status: 'open', owner: 'p-1', urgent: true }, count: 2 },
      { key: { status: 'done', owner: 'p-2', urgent: false }, count: 1 },
      { key: { status: null, owner: null, urgent: null }, count: 1 },
    ];
    const labelled = setup(page({ groupBy: ['status', 'owner', 'urgent'] }), groups);
    await settled();
    const people = labelled.calls().find((call) => call.path === '/api/people');
    // One list read per reference field: the ids in one `in`, only the display field.
    expect(people?.query.get('filter[id][in]')).toBe('p-1,p-2');
    expect(people?.query.get('fields[people]')).toBe('name');
    const label = (index: number) =>
      labelled.controller.resolve({ $source: 'counts', path: ['data', 'attributes', 'groups', index, 'label'] });
    expect(label(0)).toEqual({ kind: 'value', value: { status: 'Open', owner: 'Ada', urgent: 'Yes' } });
    expect(label(1)).toMatchObject({ value: { status: 'Done', urgent: 'No' } });
    expect(label(2)).toEqual({ kind: 'value', value: { status: '(empty)', owner: '(empty)', urgent: '(empty)' } });
  });

  it('a reference key the caller cannot read shows its id (R12)', async () => {
    const labelled = setup(page({ groupBy: ['owner'] }), [
      { key: { owner: 'p-1' }, count: 1 },
      { key: { owner: 'p-2' }, count: 1 },
    ]);
    await settled();
    const owner = (index: number) =>
      labelled.controller.resolve({
        $source: 'counts',
        path: ['data', 'attributes', 'groups', index, 'label', 'owner'],
      });
    expect(owner(0)).toEqual({ kind: 'value', value: 'Ada' });
    // p-2 is outside the caller's read scope: the list answered without it.
    expect(owner(1)).toEqual({ kind: 'value', value: 'p-2' });
  });

  it('labels a bucket by its start in the zone, for its unit', async () => {
    const buckets = setup(
      page({ groupBy: ['openedAt'], timeBucket: 'month' }),
      [{ key: { openedAt: '2026-10-31T23:00:00Z' }, count: 1 }],
      {
        timeBucket: 'month',
        timeZone: 'Europe/Amsterdam',
      },
    );
    await settled();
    expect(
      buckets.controller.resolve({ $source: 'counts', path: ['data', 'attributes', 'groups', 0, 'label', 'openedAt'] }),
    ).toEqual({ kind: 'value', value: bucketLabel('2026-10-31T23:00:00Z', 'month', 'Europe/Amsterdam') });
    expect(bucketLabel('2026-10-31T23:00:00Z', 'month', 'Europe/Amsterdam', 'en-US')).toBe('November 2026');
    expect(bucketLabel('2026-11-01', 'day', 'Asia/Tokyo', 'en-US')).toBe('Nov 1, 2026');
    expect(bucketLabel('not a date', 'day', 'UTC')).toBe('not a date');
  });

  it('sorts its pairs by name', () => {
    const pairs = aggregatePairs({
      kind: 'aggregate',
      collection: 'tickets',
      groupBy: ['status'],
      timeBucket: undefined,
      measures: { sumOf: ['amount'], avgOf: ['amount'] },
      filter: { status: { eq: 'open' } },
      timeZone: '',
    });
    expect(pairs.map(([name]) => name)).toEqual(['avgOf', 'filter[status][eq]', 'groupBy', 'sumOf']);
  });
});
