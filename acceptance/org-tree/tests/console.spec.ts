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
import { buildAdminWorld, tearDownAdmin, type AdminWorld } from '../support/node-admin';
import { clientFor } from '../support/reach';
import { assign, issuer, newPerson, oidcClient, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

/** The routes core's package seeds for the console (R1, R6, R9, R15), beside 07's. */
const CONSOLE_ROUTES = ['core.org.nodes', 'core.org.nodes.detail', 'core.org.assignments.new', 'core.org.assignments.edit'] as const;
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

function hierarchyDocument(name: string, value: unknown, field: string): unknown {
  return {
    data: {
      type: 'ui-hierarchies',
      attributes: {
        name,
        displayName: `Acc p913 ${RUN}`,
        levels: [{ key: 'top', collection: 'org-nodes', label: 'name', filter: [{ field, op: 'eq', value }] }],
      },
    },
  };
}

test.describe('P9.13 provider console', forSlice('p9/13'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: AdminWorld | undefined;
  let memberAtA1: Client | undefined;
  const extraUsers: string[] = [];
  const hierarchies: string[] = [];

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(300_000);
    await checkHeadroom(request);
    world = await buildAdminWorld(playwright, request, 'pc');
    const person = await newPerson(playwright, request, null);
    extraUsers.push(person.id);
    const at = await assign(request, person.id, world.tree.a1, world.profiles.member.id);
    memberAtA1 = await clientFor(playwright, request, person, at, 'member at A1');
  });

  test.afterAll(async ({ request }) => {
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
  });

  test('a node-admin route must name a node-admin view', async ({ request }) => {
    // R2: a nodeAdmin route targeting an unmarked view is refused; nodeAdmin on an app view is refused
    const route = await call(request, admin, 'POST', '/api/ui-routes', {
      data: {
        type: 'ui-routes',
        attributes: {
          name: `acc-p913-route-${RUN}`,
          path: `/acc-p913-${RUN}`,
          area: 'setup',
          nodeAdmin: true,
          target: { view: 'core.users' },
        },
      },
    });
    expectError(route, 400, 'viewNotNodeAdmin', '/data/attributes/target');
    const view = await call(request, admin, 'POST', '/api/ui-views', {
      data: {
        type: 'ui-views',
        attributes: { name: `acc-p913-view-${RUN}`, area: 'app', nodeAdmin: true, definition: { root: { key: 'kn.stack', props: {} } } },
      },
    });
    expectError(view, 400, 'notApplicable', '/data/attributes/nodeAdmin');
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
  });

  // ---------------------------------------------------------------------------------------------
  // The tree browser (R5–R7)
  // ---------------------------------------------------------------------------------------------

  test('the orgNode token is checked where it stands', async ({ request }) => {
    // R5: on `name` it is invalidToken at the value; on `id` of org-nodes it saves
    const wrong = await call(request, admin, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-w-${RUN}`, { $user: 'orgNode' }, 'name'));
    expectError(wrong, 400, 'invalidToken');
    const right = await call(request, admin, 'POST', '/api/ui-hierarchies', hierarchyDocument(`acc-p913-r-${RUN}`, { $user: 'orgNode' }, 'id'));
    expect(right.status, show(right)).toBe(201);
    hierarchies.push(resourceOf(right).id);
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
    const children = resourcesOf(await call(request, w().atA, 'GET', `/api/org-nodes?filter[parent][in]=${w().tree.a}&page[size]=200`));
    expect(children.map((node) => node.id).sort()).toEqual([w().tree.a1, w().tree.a2].sort());
  });

  test('child counts at a node count only nodes in reach', async ({ request }) => {
    // R7 (G5): count by parent at A; the root and B answer no group; only count, only listed fields
    const counted = await call(request, w().atA, 'GET', `/api/org-nodes/_aggregate?groupBy=parent&filter[parent][in]=${w().tree.a},${w().tree.a1}`);
    expect(counted.status, show(counted)).toBe(200);
    expect(countsByParent(counted)[w().tree.a]).toBe(2);
    const root = (await call(request, admin, 'GET', '/api/me')).body;
    const rootId = isRecord(root.data) && isRecord(root.data.relationships) && isRecord(root.data.relationships.orgNode) && isRecord(root.data.relationships.orgNode.data)
      ? String(root.data.relationships.orgNode.data.id)
      : '';
    const outside = await call(request, w().atA, 'GET', `/api/org-nodes/_aggregate?groupBy=parent&filter[parent][in]=${rootId},${w().tree.b}`);
    expect(outside.status, show(outside)).toBe(200);
    expect(countsByParent(outside)).toEqual({});
    expectError(await call(request, w().atA, 'GET', '/api/org-nodes/_aggregate?groupBy=name'), 400, 'INVALID_QUERY');
    expectError(await call(request, w().atA, 'GET', '/api/org-nodes/_aggregate?sum=depth'), 400, 'INVALID_QUERY');
    expect((await call(request, member(), 'GET', '/api/org-nodes/_aggregate?groupBy=parent')).status).toBe(403);
  });

  // ---------------------------------------------------------------------------------------------
  // The node page and assignments (R9, R13, R15)
  // ---------------------------------------------------------------------------------------------

  test("the node page's view is seeded", async ({ request }) => {
    // R9: the detail view names the usage block in both modes and the assignments list
    const rendered = JSON.stringify((await call(request, w().atA, 'GET', '/api/ui-views/core.org.nodes.detail/render')).body);
    expect(rendered).toContain('"kn.record-detail"');
    expect(rendered).toContain('"kn.org-node-usage"');
    expect(rendered).toContain('"children"');
    expect(rendered).toContain('"org-assignments"');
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
    const rendered = JSON.stringify((await call(request, w().atA, 'GET', '/api/ui-views/core.org.assignments.new/render')).body);
    expect(rendered).toContain('"kn.record-form"');
    expect(rendered).toContain('"choicesFrom"');
    expect(rendered).toContain('/api/assignable-profiles');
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
      expect([200, 403], `${path}: ${show(result)}`).toContain(result.status);
      const text = JSON.stringify(result.body);
      for (const outside of [w().tree.b, w().outsider.id, w().outsiderAtB, w().sharedAtB]) {
        expect(text, `${path} names nothing outside A's subtree`).not.toContain(outside);
      }
    }
  });

  test('the root sees the whole tree', async ({ request }) => {
    // R26: the root's count by parent includes A's and the root's children
    const counted = await call(request, admin, 'GET', `/api/org-nodes/_aggregate?groupBy=parent&filter[parent][in]=${w().tree.a}`);
    expect(counted.status, show(counted)).toBe(200);
    expect(countsByParent(counted)[w().tree.a]).toBe(2);
    const b = await call(request, admin, 'GET', `/api/org-nodes/${w().tree.b}`);
    expectStatus(b, 200);
  });
});
