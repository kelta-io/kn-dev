/** The `module-route` source (kn-dev spec p4/16 G1), on the headless controller over a fake server. */
import type { ApiClient, ViewDefinition, ViewRenderDocumentEffectiveLimits } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import type { ModuleRouteRef } from '../module-route-button/redirect.ts';
import { sampleServer } from '../testing/harness.tsx';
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

const ROUTES: readonly ModuleRouteRef[] = [
  { module: 'kn-sample', key: 'items', path: '/items', methods: ['GET', 'POST'] },
  { module: 'kn-sample', key: 'item', path: '/items/*', methods: ['GET'] },
];

function page(source: Readonly<Record<string, unknown>>): ViewDefinition {
  return {
    schemaVersion: 1,
    state: { q: { schema: { type: 'string' }, default: 'open' } },
    sources: { items: { kind: 'module-route', activation: 'control', module: 'kn-sample', ...source } },
    actions: {},
    nodes: [],
  } as unknown as ViewDefinition;
}

type Call = Parameters<ApiClient['moduleRoute']>[0];
interface Seen {
  readonly method: string;
  readonly path: string;
  readonly query: URLSearchParams;
  readonly headers: Readonly<Record<string, string>>;
}
/** Answers a call with a status and a JSON:API document, `undefined` for a dropped call, or `'hang'`. */
type Answer = (call: Seen) => readonly [number, unknown] | undefined | 'hang';

function setup(definition: ViewDefinition, answer: Answer, routes: readonly ModuleRouteRef[] = ROUTES) {
  const server = sampleServer({});
  const seen: Seen[] = [];
  const moduleRoute = vi.fn((call: Call) => {
    const query = new URLSearchParams(call.query?.map(([name, value]) => [name, value]) ?? []);
    const one: Seen = { method: call.method, path: call.path, query, headers: { ...(call.headers ?? {}) } };
    seen.push(one);
    const answered = answer(one);
    if (answered === 'hang') {
      return new Promise<never>(() => undefined);
    }
    if (answered === undefined) {
      return Promise.reject(new Error('dropped'));
    }
    const [status, document] = answered;
    return Promise.resolve({
      status,
      headers: new Headers({ 'content-type': 'application/vnd.api+json' }),
      body: new TextEncoder().encode(JSON.stringify(document)).buffer as ArrayBuffer,
      requestId: 'req-1',
    });
  });
  const client: ApiClient = { ...server.client, slug: server.client.slug, moduleRoute };
  const controller = new ViewController(
    definition,
    LIMITS,
    { id: 'r-1' },
    {
      client,
      navigate: () => undefined,
      toast: () => undefined,
      message: () => undefined,
      loadFormula: () => Promise.reject(new Error('no formulas here')),
      formulaEnvironment: () => ({ now: '2026-11-27T00:00:00Z', tz: 'UTC' }),
      moduleRoutes: () => routes,
    },
  );
  controller.start();
  return { controller, calls: () => seen, prefix: `/${client.slug}/modules/kn-sample` };
}

const settled = async (): Promise<void> => {
  for (let i = 0; i < 5; i++) {
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
};

describe('module-route source (kn-dev spec p4/16 G1)', () => {
  it('module-route source needs an installed GET route', () => {
    // The shape the client can check alone; the route itself is the server's (VIEW_SOURCE_UNRESOLVED).
    const valid = { schemaVersion: 1, state: {}, actions: {}, nodes: [] };
    const sources = (source: Readonly<Record<string, unknown>>) => ({
      ...valid,
      sources: { items: { kind: 'module-route', module: 'kn-sample', route: 'items', ...source } },
    });
    expect(structureProblems(sources({}))).toEqual([]);
    expect(structureProblems(sources({ params: [{ $route: 'id' }], query: { status: 'open' }, pageSize: 50 }))).toEqual(
      [],
    );
    const codes = (source: Readonly<Record<string, unknown>>) =>
      structureProblems(sources(source)).map((problem) => `${problem.code} ${problem.pointer}`);
    expect(codes({ url: 'https://example.test' })).toEqual(['VIEW_SOURCE_INVALID /sources/items/url']);
    expect(codes({ module: 'Not A Module' })).toEqual(['VIEW_SOURCE_INVALID /sources/items/module']);
    expect(codes({ route: '' })).toEqual(['VIEW_SOURCE_INVALID /sources/items/route']);
    expect(codes({ query: { 'bad name': 'x' } })).toContain('VIEW_SOURCE_INVALID /sources/items/query/bad name');
    // A query name is a name or one bracketed member; `page` and `page[…]` are the runtime's.
    expect(codes({ query: { 'filter[from]': 'x', status: 'open' } })).toEqual([]);
    expect(codes({ query: { 'page[size]': '5' } })).toEqual(['VIEW_SOURCE_INVALID /sources/items/query/page[size]']);
    expect(codes({ query: { page: '5' } })).toEqual(['VIEW_SOURCE_INVALID /sources/items/query/page']);
    expect(codes({ query: { 'filter[a][b]': 'x' } })).toEqual([
      'VIEW_SOURCE_INVALID /sources/items/query/filter[a][b]',
    ]);
    expect(codes({ query: { pageSize: 'x', 'filter[page]': 'y' } })).toEqual([]);
  });

  it('module-route pages by links.next and exposes error code', async () => {
    const first = setup(page({ route: 'items', query: { status: { $state: 'q' } }, pageSize: 2 }), (call) =>
      call.query.get('page[after]') === null
        ? [200, { data: [{ id: 'a' }, { id: 'b' }], meta: { total: 3 }, links: { next: `${call.path}?page[after]=b` } }]
        : [200, { data: [{ id: 'c' }], meta: { total: 3 }, links: {} }],
    );
    await settled();
    const [call] = first.calls();
    expect(call?.method).toBe('GET');
    expect(call?.path).toBe(`${first.prefix}/items`);
    expect(call?.query.get('status')).toBe('open');
    expect(call?.query.get('page[size]')).toBe('2');
    expect(call?.headers.accept).toBe('application/vnd.api+json');
    expect(first.controller.resolve({ $source: 'items', path: ['data'] })).toEqual({
      kind: 'value',
      value: [{ id: 'a' }, { id: 'b' }],
    });
    expect(first.controller.resolve({ $source: 'items', path: ['error'] })).toEqual({ kind: 'value', value: null });
    expect(first.controller.sourcePaging('items')).toEqual({ more: true, loading: false, failed: false });
    first.controller.loadMore('items');
    await settled();
    expect(first.controller.resolve({ $source: 'items', path: ['data'] })).toEqual({
      kind: 'value',
      value: [{ id: 'a' }, { id: 'b' }, { id: 'c' }],
    });
    expect(first.controller.sourcePaging('items').more).toBe(false);

    // A refusal: the read fails, and its error member stays readable.
    const refused = setup(page({ route: 'items' }), () => [
      403,
      { errors: [{ status: '403', code: 'ITEMS_FORBIDDEN' }] },
    ]);
    await settled();
    expect(refused.controller.sourceStatus('items').kind).toBe('error');
    expect(refused.controller.resolve({ $source: 'items', path: ['error'] })).toEqual({
      kind: 'value',
      value: { status: 403, code: 'ITEMS_FORBIDDEN' },
    });

    // A route the manifest does not list: no request, the error has no status.
    const absent = setup(page({ route: 'items' }), () => undefined, []);
    await settled();
    expect(absent.calls()).toHaveLength(0);
    expect(absent.controller.resolve({ $source: 'items', path: ['error'] })).toEqual({
      kind: 'value',
      value: { status: null, code: null },
    });
  });

  it('fills each * from params, and a param with a / leaves the source missing', async () => {
    const one = setup(page({ route: 'item', params: [{ $route: 'id' }] }), () => [200, { data: { id: 'r-1' } }]);
    await settled();
    expect(one.calls()[0]?.path).toBe(`${one.prefix}/items/r-1`);
    expect(one.controller.resolve({ $source: 'items', path: ['data', 'id'] })).toEqual({ kind: 'value', value: 'r-1' });

    const slash = setup(page({ route: 'item', params: ['a/b'] }), () => [200, { data: {} }]);
    await settled();
    expect(slash.calls()).toHaveLength(0);
    expect(slash.controller.sourceStatus('items')).toEqual({ kind: 'missing' });
  });

  it('a query binding of null or empty leaves its parameter out; params stay strict', async () => {
    const definition = (query: Readonly<Record<string, unknown>>, params?: readonly unknown[]) =>
      ({
        schemaVersion: 1,
        state: {
          none: { schema: { type: ['string', 'null'] }, default: null },
          blank: { schema: { type: 'string' }, default: '' },
          from: { schema: { type: 'string' }, default: '2026-11-01' },
        },
        sources: {
          items: {
            kind: 'module-route',
            activation: 'control',
            module: 'kn-sample',
            route: params === undefined ? 'items' : 'item',
            query,
            ...(params === undefined ? {} : { params }),
          },
        },
        actions: {},
        nodes: [],
      }) as unknown as ViewDefinition;

    const omitted = setup(
      definition({ 'filter[from]': { $state: 'from' }, 'filter[to]': { $state: 'none' }, q: { $state: 'blank' } }),
      () => [200, { data: [] }],
    );
    await settled();
    expect(omitted.calls()).toHaveLength(1);
    expect([...(omitted.calls()[0]?.query.entries() ?? [])]).toEqual([['filter[from]', '2026-11-01']]);
    expect(omitted.controller.sourceStatus('items').kind).toBe('value');

    // A param of null or empty still leaves the source missing: no request.
    for (const state of ['none', 'blank']) {
      const strict = setup(definition({}, [{ $state: state }]), () => [200, { data: {} }]);
      await settled();
      expect(strict.calls()).toHaveLength(0);
      expect(strict.controller.sourceStatus('items')).toEqual({ kind: 'missing' });
    }
  });

  it('a query binding that is loading or failed holds the read', async () => {
    const definition = {
      schemaVersion: 1,
      state: {},
      sources: {
        other: { kind: 'module-route', activation: 'control', module: 'kn-sample', route: 'item', params: ['o'] },
        items: {
          kind: 'module-route',
          activation: 'control',
          module: 'kn-sample',
          route: 'items',
          query: { 'filter[owner]': { $source: 'other', path: ['data', 'id'] } },
        },
      },
      actions: {},
      nodes: [],
    } as unknown as ViewDefinition;
    const isItems = (call: Seen): boolean => call.path.endsWith('/items');

    const loading = setup(definition, (call) => (isItems(call) ? [200, { data: [] }] : 'hang'));
    await settled();
    expect(loading.calls().filter(isItems)).toHaveLength(0);
    expect(loading.controller.sourceStatus('items').kind).toBe('pending');

    const failed = setup(definition, (call) => (isItems(call) ? [200, { data: [] }] : undefined));
    await settled();
    expect(failed.calls().filter(isItems)).toHaveLength(0);
    expect(failed.controller.sourceStatus('items').kind).toBe('error');
  });
});
