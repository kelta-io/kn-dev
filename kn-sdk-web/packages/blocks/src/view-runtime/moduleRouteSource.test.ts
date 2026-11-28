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
/** Answers a call with a status and a JSON:API document, or `undefined` for a dropped call. */
type Answer = (call: Seen) => readonly [number, unknown] | undefined;

function setup(definition: ViewDefinition, answer: Answer, routes: readonly ModuleRouteRef[] = ROUTES) {
  const server = sampleServer({});
  const seen: Seen[] = [];
  const moduleRoute = vi.fn((call: Call) => {
    const query = new URLSearchParams(call.query?.map(([name, value]) => [name, value]) ?? []);
    const one: Seen = { method: call.method, path: call.path, query, headers: { ...(call.headers ?? {}) } };
    seen.push(one);
    const answered = answer(one);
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
});
