// The dependency graph and the dependants and dependencies reads (kn-dev spec p2/08 → The walker,
// API, Graph shapes; spec p2/40 S5, S6).
// Every edge the stack reports is checked against the references the test finds itself by walking
// each item's content with its type's schema. Kelta Next only.
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, codePointCompare, errorsOf, isRecord, show } from '../support/api';
import { createLinkedPair, dropLinkedPair, type LinkedPair } from '../support/builders';
import {
  compareRefs,
  configTypes,
  dependencyPath,
  edgeId,
  graph,
  items,
  nodeId,
  reachedOf,
  targetKey,
  typeSchema,
  walker,
  type ConfigItem,
  type Edge,
  type Graph,
  type ItemRef,
  type JsonObject,
} from '../support/config';
import { forSlice, sliceBuilt } from '../support/slices';

// Spec p2/08 → Graph shapes: edges are sorted by (from.type, from.key, path) only. Two edges may
// share a path (a formula reading two fields), and their order is not specified.
const compareEdges = (a: Edge, b: Edge): number => compareRefs(a.from, b.from) || codePointCompare(a.path, b.path);

/**
 * The components a view places (spec p2/41 → Follow-up round, p2/08 D5): one edge per component
 * node of `definition.nodes`, at any slot depth, to `components/<type>`, restrict on delete. The
 * definition is a JSON field with no schema of its own, so the walker cannot see these references.
 */
function viewComponents(content: JsonObject): { path: string; key: string }[] {
  const out: { path: string; key: string }[] = [];
  const visit = (list: unknown, path: string): void => {
    if (!Array.isArray(list)) return;
    list.forEach((node, i) => {
      if (!isRecord(node) || node.kind !== 'component') return;
      const at = `${path}/${i}`;
      if (typeof node.type === 'string') out.push({ path: `${at}/type`, key: node.type });
      if (isRecord(node.slots)) {
        for (const [name, children] of Object.entries(node.slots)) visit(children, `${at}/slots/${name.replace(/~/g, '~0').replace(/\//g, '~1')}`);
      }
    });
  };
  if (isRecord(content.definition)) visit(content.definition.nodes, '/definition/nodes');
  return out;
}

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
          const to = { type: r.ref.type, key: targetKey(r, it.key, separators, it.content) };
          found.set(edgeId({ from: it, to, path: r.path }), { onDelete: r.ref.onDelete, scope: r.ref.scope });
        }
        if (t.name === 'ui-views') {
          for (const c of viewComponents(it.content)) {
            found.set(edgeId({ from: it, to: { type: 'components', key: c.key }, path: c.path }), { onDelete: 'restrict', scope: 'tenant' });
          }
        }
        // Spec p2/26: a validation rule's errorField names a field of its own collection.
        if (t.name === 'validation-rules' && typeof it.content.errorField === 'string' && it.content.errorField !== '') {
          const key = `${String(it.content.collectionId)}${separators.get('fields') ?? '.'}${it.content.errorField}`;
          found.set(edgeId({ from: it, to: { type: 'fields', key }, path: '/errorField' }), { onDelete: 'restrict', scope: 'tenant' });
        }
      }
    }
    const g = await graph(request);
    // A reference inside a value whose schema comes from another row (x-kn-schema-from) is the
    // server's walk only: the test does not resolve those schemas.
    const underSchemaFrom = (e: Edge): boolean =>
      schemaFromPaths.some((s) => s.from === nodeId(e.from) && (e.path === s.path || e.path.startsWith(`${s.path}/`)));
    // A formula's references are parsed from its expression by the server (spec p2/16; a
    // validation rule's errorConditionFormula, spec p2/26): the test does not parse formulas, so
    // those edges are checked for what they must be, not for a reference in the content.
    const underFormula = (e: Edge): boolean =>
      e.path === '/formula/expression' ||
      e.path.startsWith('/formula/') ||
      (e.from.type === 'validation-rules' && e.path === '/errorConditionFormula');
    for (const e of g.edges.filter(underFormula)) {
      expect(e.to.type, `${edgeId(e)}: a formula refers to fields`).toBe('fields');
      expect(e.missing, `${edgeId(e)}: the referred field exists`).toBe(!nodes.has(nodeId(e.to)));
    }
    const served = new Map(g.edges.filter((e) => !underSchemaFrom(e) && !underFormula(e)).map((e) => [edgeId(e), e]));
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

  test('dependants and dependencies list direct edges and transitive items', async ({ request }) => {
    if (pair === null) throw new Error('no pair');
    const { a, b } = pair;
    const dependants = await call(request, 'GET', dependencyPath('collections', a.name, 'dependants'));
    expect(dependants.status, show(dependants)).toBe(200);
    const down = reachedOf(dependants);
    expect(down.found).toBe(true);
    const ids = down.items.map((i) => nodeId(i.ref));
    expect(ids).toContain(`fields/${b.name}.ref`);
    expect(ids).toContain(`fields/${a.name}.title`);
    expect(ids).not.toContain(`collections/${a.name}`);
    expect(down.transitiveCount).toBe(down.items.length);
    const ref = down.items.find((i) => nodeId(i.ref) === `fields/${b.name}.ref`);
    expect(ref?.distance).toBe(1);
    expect(ref?.edges).toEqual([{ path: '/referenceCollectionId', onDelete: 'restrict', required: false, missing: false }]);
    const order = down.items.map((i) => i.distance);
    expect(order, 'ordered by distance').toEqual([...order].sort((x, y) => x - y));
    for (const i of down.items) expect(i.edges === undefined, nodeId(i.ref)).toBe(i.distance !== 1);

    const dependencies = await call(request, 'GET', dependencyPath('fields', `${b.name}.ref`, 'dependencies'));
    expect(dependencies.status, show(dependencies)).toBe(200);
    const up = reachedOf(dependencies);
    expect(up.items.map((i) => nodeId(i.ref))).toEqual(
      expect.arrayContaining([`collections/${a.name}`, `collections/${b.name}`, `fields/${a.name}.title`]),
    );

    const shallow = await call(request, 'GET', dependencyPath('fields', `${b.name}.ref`, 'dependencies', 1));
    expect(shallow.status, show(shallow)).toBe(200);
    const one = reachedOf(shallow).items.map((i) => nodeId(i.ref));
    expect(one).toEqual(expect.arrayContaining([`collections/${a.name}`, `collections/${b.name}`]));
    expect(one).not.toContain(`fields/${a.name}.title`);
  });

  test('an unknown key is found: false; an unknown type is 404; a bad maxDepth is 400', async ({ request }) => {
    const absent = await call(request, 'GET', dependencyPath('collections', 'acc_p208_no_such_collection', 'dependants'));
    expect(absent.status, show(absent)).toBe(200);
    expect(reachedOf(absent)).toEqual({ found: false, transitiveCount: 0, items: [] });

    const unknownType = await call(request, 'GET', dependencyPath('no-such-type', 'x', 'dependants'));
    expect(unknownType.status, show(unknownType)).toBe(404);
    expect(errorsOf(unknownType).some((e) => e.code === 'NOT_FOUND'), show(unknownType)).toBe(true);

    for (const maxDepth of [0, 'deep']) {
      const bad = await call(request, 'GET', dependencyPath('collections', 'x', 'dependants', maxDepth));
      expect(bad.status, `maxDepth=${maxDepth}: ${show(bad)}`).toBe(400);
      const error = errorsOf(bad).find((e) => e.code === 'INVALID_QUERY');
      expect(error, show(bad)).toBeDefined();
      expect(error?.source?.parameter, show(bad)).toBe('maxDepth');
    }
    const unknownFilter = await call(request, 'GET', '/api/admin/config/graph?filter[kind]=x');
    expect(unknownFilter.status, show(unknownFilter)).toBe(400);
    expect(errorsOf(unknownFilter)[0]?.source?.parameter, show(unknownFilter)).toBe('filter[kind]');
  });
});
