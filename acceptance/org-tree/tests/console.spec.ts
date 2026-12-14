/**
 * P9.13 — the provider console: the server side of the console's pages (spec:
 * kn-dev/specs/p9/13-provider-console.md → R1–R7, R9, R13, R15, R24–R26). Kelta Next suite,
 * black-box: a node admin bound at A (support/node-admin.ts, p9/07's fixture) against what tenant
 * A's admin (a root binding) set up. The client rules (the tree's binding, usage and health, the
 * switcher) are kn-ui-core fixtures and the clients' unit tests (§6). Every grant case has its
 * negative: a member at A1, a sibling subtree, the ancestors.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, isRecord, resourceOf, resourcesOf, RUN, type ApiResult, type Client } from '../support/org-tree';
import { buildAdminWorld, grantSystem, revokeSystem, tearDownAdmin, type AdminWorld } from '../support/node-admin';
import { VIEW_NODE_USAGE } from '../support/node-quotas';
import { clientFor } from '../support/reach';
import { assign, issuer, newPerson, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

/** The routes core's package seeds for the console (R1, R6, R9, R15; 07 R34's People pages), beside 07's. */
const CONSOLE_ROUTES = [
  'core.org.nodes',
  'core.org.nodes.detail',
  'core.org.nodes.edit',
  'core.org.assignments.new',
  'core.org.assignments.edit',
  'core.org.people.invite',
  'core.org.people.assignments.new',
] as const;
/** How long a config change may take to reach every pod (rule 3). */
const CONFIG_WAIT_MS = 30_000;
const TREE = 'core.org-tree';

function show(result: ApiResult): string {
  return JSON.stringify(result.body);
}

/** One `ui-hierarchies` row by name, as `client` reads it. */
async function hierarchy(request: Parameters<typeof call>[0], client: Client, name: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/ui-hierarchies?filter[name][eq]=${encodeURIComponent(name)}`);
}

/** `count` groups of `org-nodes` by `parent`, keyed by the parent's id. */
function countsByParent(result: ApiResult): Record<string, number> {
  const data = isRecord(result.body.data) ? result.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  const groups = Array.isArray(attributes.groups) ? attributes.groups : [];
  const out: Record<string, number> = {};
  for (const group of groups) {
    if (!isRecord(group) || !isRecord(group.key)) continue;
    const parent = group.key.parent;
    if (typeof parent === 'string' && typeof group.count === 'number') out[parent] = group.count;
  }
  return out;
}

function hierarchyDocument(name: string, value: unknown, field: string, collection = 'org-nodes', label = 'name'): unknown {
  return {
    data: {
      type: 'ui-hierarchies',
      attributes: {
        name,
        displayName: `Acc p913 ${RUN}`,
        levels: [{ key: 'top', collection, label, filter: [{ field, op: 'eq', value }] }],
      },
    },
  };
}

interface Component {
  readonly type: string;
  readonly props: Record<string, unknown>;
}

/** Every component node (`type` and `props`) anywhere in a rendered view's document. */
function componentsOf(value: unknown, out: Component[] = []): Component[] {
  if (Array.isArray(value)) {
    for (const item of value) componentsOf(item, out);
  } else if (isRecord(value)) {
    if (typeof value.type === 'string' && isRecord(value.props)) out.push({ type: value.type, props: value.props });
    for (const child of Object.values(value)) componentsOf(child, out);
  }
  return out;
}

async function rendered(request: Parameters<typeof call>[0], client: Client, view: string): Promise<Component[]> {
  const result = await call(request, client, 'GET', `/api/ui-views/${view}/render`);
  expect(result.status, `${view}: ${show(result)}`).toBe(200);
  return componentsOf(result.body);
}

/** The id of the node `client` is bound to, from `/api/me`'s `orgNode` relationship. */
async function boundNode(request: Parameters<typeof call>[0], client: Client): Promise<string> {
  const me = (await call(request, client, 'GET', '/api/me')).body;
  const data = isRecord(me.data) ? me.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const orgNode = isRecord(relationships.orgNode) && isRecord(relationships.orgNode.data) ? relationships.orgNode.data : {};
  expect(typeof orgNode.id, `${client.label} has a bound node`).toBe('string');
  return String(orgNode.id);
}

test.describe('P9.13 provider console', forSlice('p9/13'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: AdminWorld | undefined;
  let memberAtA1: Client | undefined;
  let usageGrant: string | undefined;
  const extraUsers: string[] = [];
  const hierarchies: string[] = [];
  const routes: string[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(300_000);
    await checkHeadroom(request);
    world = await buildAdminWorld(playwright, request, 'pc');
    const person = await newPerson(playwright, request, null);
    extraUsers.push(person.id);
    const at = await assign(request, person.id, world.tree.a1, world.profiles.member.id);
    memberAtA1 = await clientFor(playwright, request, person, at, 'member at A1');
    // R10, R25: the node admin reads usage (p9/11 R25), so the reach case covers the usage reads
    usageGrant = await grantSystem(request, world.profiles.nodeAdmin.id, VIEW_NODE_USAGE);
  });

  test.afterAll(async ({ request }) => {
    if (usageGrant !== undefined) await revokeSystem(request, usageGrant);
    for (const id of routes) {
      const result = await call(request, admin, 'DELETE', `/api/ui-routes/${encodeURIComponent(id)}`);
      expect([204, 404], `clean up route ${id}: ${show(result)}`).toContain(result.status);
    }
    for (const id of hierarchies) {
      const result = await call(request, admin, 'DELETE', `/api/ui-hierarchies/${encodeURIComponent(id)}`);
      expect([204, 404], `clean up hierarchy ${id}: ${show(result)}`).toContain(result.status);
    }
    await tearDownAdmin(request, world, extraUsers);
  });

  function w(): AdminWorld {
    return world as AdminWorld;
  }

  function member(): Client {
    return memberAtA1 as Client;
  }

  // ---------------------------------------------------------------------------------------------
  // The console's place (R1–R4)
  // ---------------------------------------------------------------------------------------------

  test("the console's routes are offered at a node and at the root", async ({ request }) => {
    // R1: the node admin at A and the root admin get the console's routes; a member at A1 none
    const atA = JSON.stringify((await call(request, w().atA, 'GET', '/api/ui/manifest')).body);
    const atRoot = JSON.stringify((await call(request, admin, 'GET', '/api/ui/manifest')).body);
    for (const route of CONSOLE_ROUTES) {
      expect(atA, `${route} at A`).toContain(`"${route}"`);
      expect(atRoot, `${route} at the root`).toContain(`"${route}"`);
    }
    // R1: the setup hub is not offered below the root (the shell falls back to the first offered route)
    expect(atA, 'core.setup is not offered at A').not.toContain('"core.setup"');
    const atA1 = JSON.stringify((await call(request, member(), 'GET', '/api/ui/manifest')).body);
    for (const route of CONSOLE_ROUTES) {
      expect(atA1, `${route} is not offered to a member`).not.toContain(`"${route}"`);
    }
  });

  test('console views render at a node; other setup views do not', async ({ request }) => {
    // R2 (G1): marked setup views render at A; an unmarked one is 404 VIEW_NOT_FOUND, as 05 R24
    for (const view of ['core.org.nodes', 'core.org.nodes.detail', 'core.chrome.setup']) {
      const rendered = await call(request, w().atA, 'GET', `/api/ui-views/${view}/render`);
      expect(rendered.status, `${view} at A: ${show(rendered)}`).toBe(200);
    }
    expectError(await call(request, w().atA, 'GET', '/api/ui-views/core.users/render'), 404, 'VIEW_NOT_FOUND');
    expectStatus(await call(request, admin, 'GET', '/api/ui-views/core.users/render'), 200);
    // R2: today's admission still applies: a member at A1 is offered no console route, so no view
    expectError(await call(request, member(), 'GET', '/api/ui-views/core.org.nodes/render'), 404, 'VIEW_NOT_FOUND');
  });

  test('a setup view renders at a node only while a node-admin route offers it', async ({ request }) => {
    // R2: a route cloned from the seeded core.org.nodes row, pointed at core.users, admits that view
    // at A; removed, the view is refused again. Only the route decides; there is no flag on the view.
    test.setTimeout(120_000);
    const seeded = resourcesOf(await call(request, admin, 'GET', '/api/ui-routes?filter[name][eq]=core.org.nodes'))[0];
    expect(seeded, 'core.org.nodes is seeded').toBeDefined();
    const keep = ['area', 'chrome', 'title', 'icon', 'permissions', 'setupCategory', 'nodeAdmin', 'enabled', 'sortOrder'];
    const attributes: Record<string, unknown> = {};
    for (const key of keep) {
      if (seeded?.attributes[key] !== undefined) attributes[key] = seeded.attributes[key];
    }
    const created = await call(request, admin, 'POST', '/api/ui-routes', {
      data: {
        type: 'ui-routes',
        attributes: { ...attributes, name: `tenant.acc-p913-route-${RUN}`, path: `/acc-p913-${RUN}`, target: { kind: 'view', ref: 'core.users' } },
      },
    });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    routes.push(id);
    await expect
      .poll(async () => (await call(request, w().atA, 'GET', '/api/ui-views/core.users/render')).status, { timeout: CONFIG_WAIT_MS })
      .toBe(200);
    expectStatus(await call(request, admin, 'DELETE', `/api/ui-routes/${encodeURIComponent(id)}`), 204);
    routes.splice(routes.indexOf(id), 1);
    await expect
      .poll(async () => (await call(request, w().atA, 'GET', '/api/ui-views/core.users/render')).status, { timeout: CONFIG_WAIT_MS })
      .toBe(404);
  });

  test('hierarchies are read at a node and written at the root', async ({ request }) => {
    // R3 (G2): ui-hierarchies is root-write
    const read = await hierarchy(request, w().atA, TREE);
    expect(read.status, show(read)).toBe(200);
    expect(resourcesOf(read).length).toBe(1);
    const written = await call(request, w().atA, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-a-${RUN}`, 'x', 'name'));
    expectError(written, 403, 'ORG_NODE_READ_ONLY');
  });

  test('definitions of the node-admin collections are served at a node', async ({ request }) => {
    // R4 (G3): org-nodes and users are served at A (users with 07 R17's members only); profiles is not
    expectStatus(await call(request, w().atA, 'GET', '/api/collection-definitions/org-nodes'), 200);
    const users = await call(request, w().atA, 'GET', '/api/collection-definitions/users');
    expect(users.status, show(users)).toBe(200);
    const fields = JSON.stringify(users.body);
    for (const hidden of ['profileId', 'managerId', 'lastLoginAt', 'loginCount']) {
      expect(fields, `${hidden} is not in the definition at a node`).not.toContain(`"${hidden}"`);
    }
    expect(fields).toContain('"email"');
    expectError(await call(request, w().atA, 'GET', '/api/collection-definitions/profiles'), 404, 'COLLECTION_NOT_FOUND');
    // R4: without the read permission the definitions stay hidden
    for (const name of ['users', 'org-nodes']) {
      expectError(await call(request, member(), 'GET', `/api/collection-definitions/${name}`), 404, 'COLLECTION_NOT_FOUND');
    }
  });

  // ---------------------------------------------------------------------------------------------
  // The tree browser (R5–R7)
  // ---------------------------------------------------------------------------------------------

  test('the orgNode token is checked where it stands', async ({ request }) => {
    // R5: on `name` of org-nodes and on `id` of users it is invalidToken; on `id` of org-nodes and on
    // `parent` (a LOOKUP to org-nodes) it saves
    const token = { $user: 'orgNode' };
    const onName = await call(request, admin, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-w1-${RUN}`, token, 'name'));
    expectError(onName, 400, 'invalidToken');
    const onUsers = await call(request, admin, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-w2-${RUN}`, token, 'id', 'users', 'email'));
    expectError(onUsers, 400, 'invalidToken');
    for (const field of ['id', 'parent']) {
      const right = await call(request, admin, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-r-${field}-${RUN}`, token, field));
      expect(right.status, `${field}: ${show(right)}`).toBe(201);
      hierarchies.push(resourceOf(right).id);
    }
  });

  test('the seeded tree starts at the binding node', async ({ request }) => {
    // R6: the seeded levels; the top level's read, bound to A, answers A alone; its children A1, A2
    const row = resourcesOf(await hierarchy(request, admin, TREE))[0];
    expect(row, 'core.org-tree is seeded').toBeDefined();
    const levels = (row?.attributes?.levels ?? []) as Array<Record<string, unknown>>;
    expect(levels.map((level) => level.key)).toEqual(['top', 'nodes']);
    expect(JSON.stringify(levels[0]?.filter)).toContain('"orgNode"');
    expect(levels[1]?.recursive).toBe('parent');
    const top = resourcesOf(await call(request, w().atA, 'GET', `/api/org-nodes?filter[id][eq]=${w().tree.a}`));
    expect(top.map((node) => node.id)).toEqual([w().tree.a]);
    const children = resourcesOf(await call(request, w().atA, 'GET', `/api/org-nodes?filter[parent][eq]=${w().tree.a}&sort=name,id&page[size]=200`));
    expect(children.map((node) => node.id).sort()).toEqual([w().tree.a1, w().tree.a2].sort());
  });

  test('child counts at a node count only nodes in reach', async ({ request }) => {
    // R7 (G5): count by parent at A; the root and B answer no group; only count, only listed fields
    const counted = await call(request, w().atA, 'GET', `/api/org-nodes/_aggregate?groupBy=parent&filter[parent][in]=${w().tree.a},${w().tree.a1}`);
    expect(counted.status, show(counted)).toBe(200);
    expect(countsByParent(counted)[w().tree.a]).toBe(2);
    // A is in reach and its parent is the root, so the root's group counts A alone; B's children none
    const rootId = await boundNode(request, admin);
    const outside = await call(request, w().atA, 'GET', `/api/org-nodes/_aggregate?groupBy=parent&filter[parent][in]=${rootId},${w().tree.b}`);
    expect(outside.status, show(outside)).toBe(200);
    expect(countsByParent(outside)).toEqual({ [rootId]: 1 });
    for (const refused of [
      'groupBy=name',
      'minOf=name',
      'sumOf=depth',
      'groupBy=status&timeBucket=day',
      `filter[parent][descendantOf]=${w().tree.a}`,
    ]) {
      expectError(await call(request, w().atA, 'GET', `/api/org-nodes/_aggregate?${refused}`), 400, 'INVALID_QUERY');
    }
    expect((await call(request, member(), 'GET', '/api/org-nodes/_aggregate?groupBy=parent')).status).toBe(403);
  });

  // ---------------------------------------------------------------------------------------------
  // The node page and assignments (R9, R13, R15)
  // ---------------------------------------------------------------------------------------------

  test("the node page's view is seeded", async ({ request }) => {
    // R9, R10, R13: the detail of org-nodes, the usage block in both modes, the assignments list
    const components = await rendered(request, w().atA, 'core.org.nodes.detail');
    expect(components.some((c) => c.type === 'kn.record-detail' && c.props.collection === 'org-nodes')).toBe(true);
    const modes = components.filter((c) => c.type === 'kn.org-node-usage').map((c) => c.props.mode ?? 'node');
    expect(modes).toContain('node');
    expect(modes).toContain('children');
    const people = components.find((c) => c.type === 'kn.record-list' && c.props.collection === 'org-assignments');
    expect(people, 'the People tab lists org-assignments').toBeDefined();
    expect(JSON.stringify(people?.props.include ?? null)).not.toContain('profile');
    // R9, R16: the Add below tab places the provision block under this node
    const provision = components.find((c) => c.type === 'core.org-node-provision');
    expect(provision, 'the Add below tab').toBeDefined();
    expect(provision?.props.parent).toEqual({ $route: 'id' });
    expect(provision?.props.nodeRoute).toBe('core.org.nodes.detail');
  });

  test("assignments at a node carry their profile's label", async ({ request }) => {
    // R13: include=profile is refused at a node, and each row's profile names itself in meta.label
    const refused = await call(request, w().atA, 'GET', `/api/org-assignments?filter[orgNode][eq]=${w().tree.a1}&include=profile`);
    expect(refused.status, show(refused)).toBe(400);
    const rows = resourcesOf(await call(request, w().atA, 'GET', `/api/org-assignments?filter[orgNode][eq]=${w().tree.a1}&include=user`));
    const owned = rows.find((row) => row.id === w().ownedAtA1);
    expect(owned, 'the owned user is listed at A1').toBeDefined();
    const profile = owned?.relationships?.profile as { readonly meta?: unknown } | undefined;
    expect(isRecord(profile?.meta) ? profile.meta.label : undefined).toBe(w().profiles.member.name);
  });

  test("the assignment forms are seeded with the ceiling's choices", async ({ request }) => {
    // R15, R14: the new form takes the profile's choices from /api/assignable-profiles
    const components = await rendered(request, w().atA, 'core.org.assignments.new');
    const form = components.find((c) => c.type === 'kn.record-form' && c.props.collection === 'org-assignments');
    expect(form, 'a record form of org-assignments').toBeDefined();
    const controls = isRecord(form?.props.fieldControls) ? form.props.fieldControls : {};
    const profile = isRecord(controls.profile) ? controls.profile : {};
    expect(profile.choicesFrom).toBe('/api/assignable-profiles');
  });

  test('the people pages render at a node', async ({ request }) => {
    // 07 R34, R20: the directory offers the invitation, whose view places the invite block
    const people = await rendered(request, w().atA, 'core.org.people');
    expect(people.some((c) => c.type === 'kn.action-button' && c.props.route === 'core.org.people.invite')).toBe(true);
    const invite = await rendered(request, w().atA, 'core.org.people.invite');
    const block = invite.find((c) => c.type === 'core.org-node-invite');
    expect(block?.props.personRoute).toBe('core.org.people.detail');
    // 07 R34, R14: a person's page lists their assignments by user, with no include=profile
    const person = await rendered(request, w().atA, 'core.org.people.detail');
    const list = person.find((c) => c.type === 'kn.record-list' && c.props.collection === 'org-assignments');
    expect(list, "the person's assignments").toBeDefined();
    expect(JSON.stringify(list?.props.fixedFilters)).toContain('"user"');
    expect(JSON.stringify(list?.props.include ?? null)).not.toContain('profile');
    // what that list reads at A: the shared person's assignment at A1, never theirs at B
    const rows = resourcesOf(await call(request, w().atA, 'GET', `/api/org-assignments?filter[user][eq]=${w().shared.id}`));
    const ids = rows.map((row) => row.id);
    expect(ids).toContain(w().sharedAtA1);
    expect(ids).not.toContain(w().sharedAtB);
  });

  // ---------------------------------------------------------------------------------------------
  // Boundaries (R24–R26)
  // ---------------------------------------------------------------------------------------------

  test("the console's reads at a node stay in reach", async ({ request }) => {
    // R25: what the seeded pages read, as the node admin at A, names nothing of B, the root or the outsider
    const reads = [
      `/api/org-nodes?page[size]=200`,
      `/api/org-nodes/_aggregate?groupBy=parent`,
      `/api/org-assignments?page[size]=200&include=user`,
      `/api/users?page[size]=200`,
      `/api/org-node-usage?filter[parent][eq]=${w().tree.a}`,
    ];
    for (const path of reads) {
      const result = await call(request, w().atA, 'GET', path);
      expect(result.status, `${path}: ${show(result)}`).toBe(200);
      const text = JSON.stringify(result.body);
      for (const outside of [w().tree.b, w().outsider.id, w().outsiderAtB, w().sharedAtB]) {
        expect(text, `${path} names nothing outside A's subtree`).not.toContain(outside);
      }
    }
    // R10: the Below tab's usage read answers A's children
    const below = JSON.stringify((await call(request, w().atA, 'GET', `/api/org-node-usage?filter[parent][eq]=${w().tree.a}`)).body);
    expect(below).toContain(w().tree.a1);
    expect(below).toContain(w().tree.a2);
    // R25: without VIEW_NODE_USAGE the read is refused (the block shows it unavailable)
    expect((await call(request, member(), 'GET', `/api/org-node-usage?filter[orgNode][eq]=${w().tree.a1}`)).status).toBe(403);
  });

  test('the root sees the whole tree', async ({ request }) => {
    // R26: over A and B, the root counts both under the root; A's binding counts A alone
    const rootId = await boundNode(request, admin);
    const query = `/api/org-nodes/_aggregate?groupBy=parent&filter[id][in]=${w().tree.a},${w().tree.b}`;
    const atRoot = await call(request, admin, 'GET', query);
    expect(atRoot.status, show(atRoot)).toBe(200);
    expect(countsByParent(atRoot)).toEqual({ [rootId]: 2 });
    expect(countsByParent(await call(request, w().atA, 'GET', query))).toEqual({ [rootId]: 1 });
  });
});
