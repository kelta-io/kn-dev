// The dependency graph and impact answers (kn-dev spec p2/08 → The walker, API, Graph shapes).
// Every edge the stack reports is checked against the references the test finds itself by walking
// each item's content with its type's schema. Kelta Next only.
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, codePointCompare, errorsOf, show } from '../support/api';
import { createLinkedPair, dropLinkedPair, type LinkedPair } from '../support/builders';
import {
  checks,
  compareRefs,
  configTypes,
  edgeId,
  expectValid,
  graph,
  impactPath,
  items,
  nodeId,
  targetKey,
  typeSchema,
  walker,
  type ConfigItem,
  type Edge,
  type Graph,
  type ItemRef,
} from '../support/config';
import { forSlice, sliceBuilt } from '../support/slices';

const compareEdges = (a: Edge, b: Edge): number =>
  compareRefs(a.from, b.from) || codePointCompare(a.path, b.path) || compareRefs(a.to, b.to);

/** Every item of every type, by node id. */
async function allItems(request: APIRequestContext): Promise<Map<string, ConfigItem>> {
  const out = new Map<string, ConfigItem>();
  for (const t of await configTypes(request)) for (const it of await items(request, t.name)) out.set(nodeId(it), it);
  return out;
}

/** The smallest topological order (spec p2/08 → Graph shapes, order), recomputed from the answer. */
function expectedOrder(g: Graph): string[] {
  const deferred = new Set(g.deferred.map(edgeId));
  const remaining = new Map(g.nodes.map((n) => [nodeId(n), n as ItemRef]));
  const needs = new Map<string, Set<string>>([...remaining.keys()].map((id) => [id, new Set<string>()]));
  for (const e of g.edges) {
    if (e.to.scope === 'platform' || e.missing || deferred.has(edgeId(e))) continue;
    const from = nodeId(e.from);
    const to = nodeId(e.to);
    if (from !== to) needs.get(from)?.add(to);
  }
  const order: string[] = [];
  const taken = new Set<string>();
  while (remaining.size > 0) {
    const ready = [...remaining.values()].filter((n) => [...(needs.get(nodeId(n)) ?? [])].every((d) => taken.has(d)));
    if (ready.length === 0) {
      order.push(...[...remaining.values()].sort(compareRefs).map(nodeId));
      break;
    }
    const next = ready.sort(compareRefs)[0];
    order.push(nodeId(next));
    taken.add(nodeId(next));
    remaining.delete(nodeId(next));
  }
  return order;
}

test.describe('the dependency graph', forSlice('p2/08'), () => {
  let pair: LinkedPair | null = null;

  test.beforeAll(async ({ request }) => {
    if (sliceBuilt('p2/08')) pair = await createLinkedPair(request);
  });

  test.afterAll(async ({ request }) => {
    if (pair !== null) await dropLinkedPair(request, pair);
  });

  test('the nodes are every item of every type, sorted, with their tree attributes', async ({ request }) => {
    const g = await graph(request);
    const all = await allItems(request);
    expect(g.nodeCount).toBe(g.nodes.length);
    expect(g.edgeCount).toBe(g.edges.length);
    expect(g.hasCycle).toBe(g.cycles.length > 0);
    expect(g.nodes.map(nodeId)).toEqual([...g.nodes].sort(compareRefs).map(nodeId));
    expect(new Set(g.nodes.map(nodeId))).toEqual(new Set(all.keys()));
    for (const n of g.nodes) {
      const it = all.get(nodeId(n));
      expect({ provenance: n.provenance, modified: n.modified, personal: n.personal, inTree: n.inTree }, nodeId(n)).toEqual({
        provenance: it?.provenance,
        modified: it?.modified,
        personal: it?.personal,
        inTree: it?.inTree,
      });
    }
    expect(g.edges.map(edgeId)).toEqual([...g.edges].sort(compareEdges).map(edgeId));
    expect(g.deferred.map(edgeId)).toEqual([...g.deferred].sort(compareEdges).map(edgeId));
  });

  test('every reference in every item is an edge, and every edge is one', async ({ request }) => {
    const types = await configTypes(request);
    const separators = new Map(types.map((t) => [t.name, t.naturalKeySeparator]));
    const nodes = new Set<string>();
    const found = new Map<string, Pick<Edge, 'onDelete'> & { scope: string }>();
    const schemaFromPaths: { from: string; path: string }[] = [];
    for (const t of types) {
      const walk = walker((await typeSchema(request, t.name)).schema);
      for (const it of await items(request, t.name)) {
        nodes.add(nodeId(it));
        const result = walk(it.content);
        for (const path of result.schemaFrom) schemaFromPaths.push({ from: nodeId(it), path });
        for (const r of result.refs) {
          const to = { type: r.ref.type, key: targetKey(r, it.key, separators) };
          found.set(edgeId({ from: it, to, path: r.path }), { onDelete: r.ref.onDelete, scope: r.ref.scope });
        }
      }
    }
    const g = await graph(request);
    // A reference inside a value whose schema comes from another row (x-kn-schema-from) is the
    // server's walk only: the test does not resolve those schemas.
    const underSchemaFrom = (e: Edge): boolean =>
      schemaFromPaths.some((s) => s.from === nodeId(e.from) && (e.path === s.path || e.path.startsWith(`${s.path}/`)));
    const served = new Map(g.edges.filter((e) => !underSchemaFrom(e)).map((e) => [edgeId(e), e]));
    expect([...served.keys()].filter((id) => !found.has(id)), 'edges with no reference in the content').toEqual([]);
    expect([...found.keys()].filter((id) => !served.has(id)), 'references with no edge').toEqual([]);
    for (const [id, e] of served) {
      expect({ onDelete: e.onDelete, scope: e.to.scope }, id).toEqual(found.get(id));
      expect(e.missing, `${id}: missing is whether the target exists`).toBe(e.to.scope === 'tenant' && !nodes.has(nodeId(e.to)));
    }
  });

  test('the order is the smallest topological order', async ({ request }) => {
    const g = await graph(request);
    expect(g.order.map(nodeId)).toEqual(expectedOrder(g));
  });

  test("the pair's edges, and a collection's own display field is a deferred edge", async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a, b } = pair;
    const g = await graph(request);
    const find = (from: ItemRef, path: string): Edge | undefined => g.edges.find((e) => nodeId(e.from) === nodeId(from) && e.path === path);
    expect(find({ type: 'fields', key: `${b.name}.ref` }, '/referenceCollectionId')).toEqual({
      from: { type: 'fields', key: `${b.name}.ref` },
      to: { type: 'collections', key: a.name, scope: 'tenant' },
      path: '/referenceCollectionId',
      onDelete: 'restrict',
      required: false,
      missing: false,
    });
    expect(find({ type: 'fields', key: `${a.name}.title` }, '/collectionId')).toMatchObject({
      to: { type: 'collections', key: a.name, scope: 'tenant' },
      onDelete: 'cascade',
      required: true,
    });
    const display = find({ type: 'collections', key: a.name }, '/displayFieldId');
    expect(display).toMatchObject({ to: { type: 'fields', key: `${a.name}.title`, scope: 'tenant' }, onDelete: 'restrict', required: false });
    expect(g.deferred.map(edgeId)).toContain(edgeId(display as Edge));
    expect(g.cycles.flat().map(nodeId)).not.toContain(`collections/${a.name}`);
    const order = g.order.map(nodeId);
    expect(order.indexOf(`collections/${a.name}`)).toBeLessThan(order.indexOf(`fields/${a.name}.title`));
    expect(order.indexOf(`collections/${a.name}`)).toBeLessThan(order.indexOf(`fields/${b.name}.ref`));
  });

  test('filter[type] keeps the nodes of those types and the edges between them', async ({ request }) => {
    const g = await graph(request, ['collections']);
    expect(g.nodes.length).toBeGreaterThan(0);
    expect(g.nodes.every((n) => n.type === 'collections')).toBe(true);
    expect(g.edges.every((e) => e.from.type === 'collections' && (e.to.type === 'collections' || e.to.scope === 'platform'))).toBe(true);
  });

  test('impact lists dependants and dependencies', async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a, b } = pair;
    const dependants = await call(request, 'GET', impactPath({ type: 'collections', key: a.name }));
    expect(dependants.status, show(dependants)).toBe(200);
    expectValid(checks.impactDocument, dependants.body, 'impact answer');
    const d = dependants.body.data as Record<string, unknown>;
    expect(d).toMatchObject({ node: { type: 'collections', key: a.name }, found: true, direction: 'dependants' });
    const direct = (d.direct as Edge[]).map(edgeId);
    expect(direct).toContain(`fields/${b.name}.ref /referenceCollectionId -> collections/${a.name}`);
    expect(direct).toContain(`fields/${a.name}.title /collectionId -> collections/${a.name}`);
    const transitive = (d.transitive as ItemRef[]).map(nodeId);
    expect(transitive).toContain(`fields/${b.name}.ref`);
    expect(transitive).not.toContain(`collections/${a.name}`);
    expect(d.transitiveCount).toBe(transitive.length);

    const dependencies = await call(request, 'GET', impactPath({ type: 'fields', key: `${b.name}.ref`, direction: 'dependencies' }));
    expect(dependencies.status, show(dependencies)).toBe(200);
    expectValid(checks.impactDocument, dependencies.body, 'impact answer');
    const up = dependencies.body.data as Record<string, unknown>;
    expect(up.direction).toBe('dependencies');
    expect((up.transitive as ItemRef[]).map(nodeId)).toEqual(
      expect.arrayContaining([`collections/${a.name}`, `collections/${b.name}`, `fields/${a.name}.title`]),
    );

    const shallow = await call(request, 'GET', impactPath({ type: 'fields', key: `${b.name}.ref`, direction: 'dependencies', depth: 1 }));
    expect(shallow.status, show(shallow)).toBe(200);
    const one = (shallow.body.data as Record<string, unknown>).transitive as ItemRef[];
    expect(one.map(nodeId)).toEqual(expect.arrayContaining([`collections/${a.name}`, `collections/${b.name}`]));
    expect(one.map(nodeId)).not.toContain(`fields/${a.name}.title`);
  });

  test('impact of an unknown key is found: false; bad parameters are refused', async ({ request }) => {
    const absent = await call(request, 'GET', impactPath({ type: 'collections', key: 'acc_p208_no_such_collection' }));
    expect(absent.status, show(absent)).toBe(200);
    expectValid(checks.impactDocument, absent.body, 'impact answer');
    expect(absent.body.data).toMatchObject({ found: false, direct: [], transitive: [], transitiveCount: 0 });

    const unknownType = await call(request, 'GET', impactPath({ type: 'no-such-type', key: 'x' }));
    expect(unknownType.status, show(unknownType)).toBe(404);
    expect(errorsOf(unknownType).some((e) => e.code === 'NOT_FOUND'), show(unknownType)).toBe(true);

    for (const [params, parameter] of [
      [{ type: 'collections', key: 'x', direction: 'sideways' }, 'direction'],
      [{ type: 'collections', key: 'x', depth: 0 }, 'depth'],
      [{ type: 'collections', key: 'x', depth: 'deep' }, 'depth'],
      [{ type: 'collections' }, 'key'],
    ] as const) {
      const bad = await call(request, 'GET', impactPath(params));
      expect(bad.status, `${parameter}: ${show(bad)}`).toBe(400);
      const error = errorsOf(bad).find((e) => e.code === 'INVALID_QUERY');
      expect(error, show(bad)).toBeDefined();
      expect(error?.source?.parameter, show(bad)).toBe(parameter);
    }
  });
});
