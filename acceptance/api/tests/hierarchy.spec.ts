/**
 * P2.42 — the tree operators (kn-dev spec specs/p2/42-tree.md → R11–R16, C4, C7; inventory row
 * `core.query.hierarchy`).
 *
 * Kelta Next suite. A LOOKUP marked `hierarchical: true` that references its own collection takes
 * `filter[<ref>][ancestorsOf]=<id>` (the path from the root to the record's parent, root first) and
 * `filter[<ref>][descendantOf]=<id>` (every record below it). Any other field refuses them with
 * `400 INVALID_QUERY`. A write that would make a cycle answers `422 HIERARCHY_CYCLE`. Child counts
 * are `_aggregate` grouped by the lookup.
 *
 * The read scope on every step of the walk and the depth cap's `meta.truncated` are also kn-core DB
 * tests (`records_it::hierarchy`, `core_query::hierarchy::tests`); the cap case here needs
 * ALLOW_MUTATION and the platform operator.
 *
 * Fixture (this file's own): `<p>_groups` (name) and `<p>_nodes` (name; parent LOOKUP → nodes,
 * hierarchical; peer LOOKUP → nodes, not hierarchical; group LOOKUP → groups):
 *   root ─ a ─ a1 ─ a1x
 *        │    └ a2
 *        └ b
 *   lone
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { wire } from '../../support/wire';
import { eventually } from '../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectError,
  gateOnRecordSlices,
  idsOf,
  isRecord,
  metaOf,
  patchRecord,
  postField,
  resourceOf,
  show,
  targetOf,
  tenantA,
  tenantB,
  uniqueName,
  type ApiResult,
  type Resource,
  type UserCollection,
} from '../support/records';
import { forSlice } from '../support/slices';
import { admin, ALLOW_MUTATION, need, ownTenantId, platform, removeTenantSettingValue, WAITS, writeTenantSettingValue } from '../support/tenancy';

test.describe('P2.42 tree operators', forSlice('p2/42'), () => {
  gateOnRecordSlices();

  let groups: UserCollection | null = null;
  let nodes: UserCollection | null = null;
  const seed: Record<string, Resource> = {};

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      const prefix = uniqueName('acc_p242');
      groups = await createNamedCollection(context, tenantA, `${prefix}_groups`, [{ name: 'name', type: 'STRING' }], true, {canRead: true, canCreate: true});
      const made = await createNamedCollection(context, tenantA, `${prefix}_nodes`, [
        { name: 'name', type: 'STRING' },
        { name: 'group', type: 'LOOKUP', relationshipName: 'Group', relationships: targetOf(groups.id) },
      ], true, {canRead: true, canCreate: true, canEdit: true});
      nodes = made;
      for (const [name, hierarchical] of [['parent', true], ['peer', false]] as const) {
        const added = await postField(context, tenantA, made.id, {
          name,
          type: 'LOOKUP',
          relationshipName: name === 'parent' ? 'Parent' : 'Peer',
          relationships: targetOf(made.id),
          ...(hierarchical ? { hierarchical: true } : {}),
        });
        expect(added.status, `field ${name}: ${show(added)}`).toBe(201);
        if (hierarchical) expect(resourceOf(added).attributes?.hierarchical).toBe(true);
      }
      const collection = await call(context, tenantA, 'GET', `/api/collections/${made.id}`);
      expect(collection.status, show(collection)).toBe(200);
      const absent = wire(String(resourceOf(collection).attributes.idPrefix), crypto.randomUUID());
      await eventually(`${made.name} serves the tree operators`, async () =>
        (await call(context, tenantA, 'GET', `/api/${made.name}?filter[parent][descendantOf]=${absent}`)).status === 200);
      const parent = (label: string) => ({ parent: { data: { type: made.name, id: seed[label].id } } });
      const rows: ReadonlyArray<readonly [string, string | null]> = [
        ['root', null], ['a', 'root'], ['b', 'root'], ['a1', 'a'], ['a2', 'a'], ['a1x', 'a1'], ['lone', null],
      ];
      for (const [label, under] of rows) {
        seed[label] = await createRecord(context, tenantA, made.name, { name: label }, under === null ? undefined : parent(under));
      }
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const collection of [nodes, groups]) {
        if (collection !== null) await deleteCollection(context, tenantA, collection);
      }
    } finally {
      await context.dispose();
    }
  });

  function name(): string {
    if (nodes === null) throw new Error('fixture not created');
    return nodes.name;
  }

  function labels(result: ApiResult): string[] {
    const data = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
    return data.map((resource) => String((resource.attributes as Record<string, unknown>).name));
  }

  async function list(request: APIRequestContext, query: string, client = tenantA): Promise<ApiResult> {
    const reply = await call(request, client, 'GET', `/api/${name()}?${query}`);
    expect(reply.status, `${query}: ${show(reply)}`).toBe(200);
    return reply;
  }

  test('ancestorsOf returns root-first path', async ({ request }) => {
    // R11: the path from the root to the start's parent, root first; the start is never in it.
    expect(labels(await list(request, `filter[parent][ancestorsOf]=${seed.a1x.id}`))).toEqual(['root', 'a', 'a1']);
    expect(labels(await list(request, `filter[parent][ancestorsOf]=${seed.a2.id}`))).toEqual(['root', 'a']);
    const top = await list(request, `filter[parent][ancestorsOf]=${seed.root.id}`);
    expect(idsOf(top), 'a root has no ancestors').toEqual([]);
    expect(metaOf(top).truncated).toBeUndefined();
    // Another filter narrows the walk's members as any filter does.
    expect(labels(await list(request, `filter[parent][ancestorsOf]=${seed.a1x.id}&filter[name][neq]=a`))).toEqual(['root', 'a1']);
  });

  test('descendantOf scopes a list', async ({ request }) => {
    // R13: every record below the start, at any depth.
    const below = await list(request, `filter[parent][descendantOf]=${seed.a.id}&sort=name`);
    expect(labels(below)).toEqual(['a1', 'a1x', 'a2']);
    expect(labels(await list(request, `filter[parent][descendantOf]=${seed.root.id}&sort=name`))).toEqual(['a', 'a1', 'a1x', 'a2', 'b']);
    expect(idsOf(await list(request, `filter[parent][descendantOf]=${seed.lone.id}`))).toEqual([]);
    // P10/09 R23: a valid but absent id matches nothing; invalid wire ids are refused.
    const prefix = seed.root.id.slice(0, 3);
    const absent = wire(prefix, crypto.randomUUID());
    expect(idsOf(await list(request, `filter[parent][descendantOf]=${absent}`))).toEqual([]);
    const wrongPrefix = prefix === 'usr' ? 'tnt' : 'usr';
    const parameter = 'filter[parent][descendantOf]';
    for (const [value, reason] of [
      ['not-an-id', 'malformed'],
      [crypto.randomUUID(), 'bareUuid'],
      [wire(wrongPrefix, crypto.randomUUID()), 'wrongIdPrefix'],
    ]) {
      const reply = await call(request, tenantA, 'GET', `/api/${name()}?${parameter}=${value}`);
      const error = expectError(reply, 400, 'INVALID_QUERY');
      expect(error.source?.parameter).toBe(parameter);
      expect(error.meta).toMatchObject({ field: 'parent', reason, expectedPrefix: prefix });
    }
  });

  test('operator refused on a non-self lookup', async ({ request }) => {
    // R12: only the hierarchical self lookup takes the operators.
    for (const [field, type] of [['peer', 'LOOKUP'], ['group', 'LOOKUP'], ['name', 'STRING']] as const) {
      for (const op of ['ancestorsOf', 'descendantOf']) {
        const reply = await call(request, tenantA, 'GET', `/api/${name()}?filter[${field}][${op}]=${seed.a.id}`);
        const error = expectError(reply, 400, 'INVALID_QUERY');
        expect(error.detail, show(reply)).toContain(`operator '${op}' does not apply to field '${field}' of type ${type}`);
      }
    }
    // The detail's accepted list names them.
    const unknown = await call(request, tenantA, 'GET', `/api/${name()}?filter[name][nope]=x`);
    expect(expectError(unknown, 400, 'INVALID_QUERY').detail).toContain('ancestorsOf, descendantOf');
    // `hierarchical` is refused on a lookup to another collection (C4).
    const refused = await postField(request, tenantA, nodes!.id, {
      name: 'bad', type: 'LOOKUP', relationshipName: 'Bad', relationships: targetOf(groups!.id), hierarchical: true,
    });
    expect(refused.status, show(refused)).toBe(400);
    // The field schema says which fields serve the operators.
    const definition = await call(request, tenantA, 'GET', `/api/collection-definitions/${name()}`);
    expect(JSON.stringify(definition.body)).toContain('descendantOf');
  });

  test('ancestorsOf stops at an unreadable step and never crosses tenants', async ({ request }) => {
    // R11 (RLS): the walk runs in the caller's TenantTx, so another tenant's start answers
    // nothing. The per-step read scope is kn-core's `records_it::hierarchy::scope_applies_to_every_step`.
    const other = tenantB;
    test.skip(other === null, WAITS.tenantB);
    const definitions = await call(request, other!, 'GET', `/api/collection-definitions/${name()}`);
    expect(definitions.status, 'tenant B has no such collection').toBe(404);
    const reply = await call(request, other!, 'GET', `/api/${name()}?filter[parent][descendantOf]=${seed.root.id}`);
    expect(reply.status).toBe(404);
  });

  test('cycle write answers 422 HIERARCHY_CYCLE', async ({ request }) => {
    // R15, C4: the record itself or one of its descendants as its parent is refused.
    const to = (id: string) => ({ relationships: { parent: { data: { type: name(), id } } } });
    for (const [label, under] of [['a', 'a1x'], ['a', 'a'], ['root', 'b']] as const) {
      const reply = await patchRecord(request, tenantA, name(), seed[label].id, {}, to(seed[under].id));
      const error = expectError(reply, 422, 'HIERARCHY_CYCLE');
      expect(error.source?.pointer, show(reply)).toBe('/data/relationships/parent');
    }
    // Nothing moved.
    expect(labels(await list(request, `filter[parent][ancestorsOf]=${seed.a1x.id}`))).toEqual(['root', 'a', 'a1']);
    // A plain self lookup is no tree: no check.
    const peer = await patchRecord(request, tenantA, name(), seed.a.id, {}, { relationships: { peer: { data: { type: name(), id: seed.a.id } } } });
    expect(peer.status, show(peer)).toBe(200);
    // A move that makes no cycle passes, and the path follows it.
    const moved = await patchRecord(request, tenantA, name(), seed.a2.id, {}, to(seed.b.id));
    expect(moved.status, show(moved)).toBe(200);
    expect(labels(await list(request, `filter[parent][ancestorsOf]=${seed.a2.id}`))).toEqual(['root', 'b']);
    const back = await patchRecord(request, tenantA, name(), seed.a2.id, {}, to(seed.a.id));
    expect(back.status, show(back)).toBe(200);
  });

  test('child counts by parent respect read scope', async ({ request }) => {
    // R16, C7: one grouped aggregate per page of parents; its counts are the list's.
    const ids = [seed.root.id, seed.a.id, seed.a1.id, seed.lone.id].join(',');
    const reply = await call(request, tenantA, 'GET', `/api/${name()}/_aggregate?groupBy=parent&filter[parent][in]=${ids}`);
    expect(reply.status, show(reply)).toBe(200);
    const attributes = (reply.body.data as Record<string, unknown>).attributes as Record<string, unknown>;
    const counts = Object.fromEntries((attributes.groups as Array<{ key: Record<string, unknown>; count: number }>)
      .map((group) => [String(group.key.parent), group.count]));
    expect(counts).toEqual({ [seed.root.id]: 2, [seed.a.id]: 2, [seed.a1.id]: 1 });
    for (const [parent, count] of Object.entries(counts)) {
      const children = await list(request, `filter[parent][eq]=${parent}`);
      expect(idsOf(children).length).toBe(count);
    }
  });

  test('past max-depth the walk is truncated', async ({ request }) => {
    // R14: rows beyond `query.hierarchy.max-depth` are left out, without an error.
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const setting = 'query.hierarchy.max-depth';
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const set = await writeTenantSettingValue(request, operator, tenantId, setting, 2);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      const query = `filter[parent][descendantOf]=${seed.root.id}&sort=name`;
      await eventually(`${setting} = 2 is served`, async () => metaOf(await list(request, query)).truncated === true);
      expect(labels(await list(request, query))).toEqual(['a', 'a1', 'a2', 'b']);
      expect(metaOf(await list(request, `filter[parent][descendantOf]=${seed.a.id}`)).truncated).toBeUndefined();
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, setting);
    }
  });
});
