/**
 * P9.08 — the `org-node` settings scope: writes, inheritance, moves, deletes and the preview
 * (spec: kn-dev/specs/p9/08-node-settings-and-branding.md → The `org-node` scope: R1–R6, R22,
 * C2, C3). Kelta Next suite, black-box, through tenant A's admin API.
 * Environment: support/org-tree.ts (MEMBER_TOKEN opens the member case; TENANT_B_BASE_URL and
 * TENANT_B_TOKEN the foreign-node case).
 */
import { test, expect } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  deleteNode,
  expectError,
  expectStatus,
  member,
  moveNode,
  ownRootNodeId,
  resourceOf,
  RUN,
  shapeTypeNames,
  shapeTypes,
  tenantB,
} from '../support/org-tree';
import {
  BRAND_NAME,
  dropValues,
  effectiveAt,
  fromNode,
  HOME,
  HOME_ROUTE,
  NOT_A_NODE_KEY,
  ORG_NODE_SCOPE,
  postNodeValue,
  previewAt,
  setNodeValue,
  valuesAt,
  SEARCH,
  createProfile,
  createTheme,
  dropProfile,
  dropTheme,
  NODE_PRIMARY,
  THEME,
} from '../support/branding';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

test.describe('P9.08 node settings', forSlice('p9/08'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('a node value is inherited by its subtree and not by its siblings', async ({ request }) => {
    // R1, R5: a value at reseller A reaches A's customer and department, never reseller B's customer
    const types = shapeTypes('ns1');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const resellerA = await createNode(request, admin, `reseller ns1a ${RUN}`, types.reseller, root);
    const customerA = await createNode(request, admin, `customer ns1a ${RUN}`, types.customer, resellerA);
    const departmentA = await createNode(request, admin, `department ns1a ${RUN}`, types.department, customerA);
    const resellerB = await createNode(request, admin, `reseller ns1b ${RUN}`, types.reseller, root);
    const customerB = await createNode(request, admin, `customer ns1b ${RUN}`, types.customer, resellerB);
    const values: string[] = [];
    try {
      const name = `Brand A ${RUN}`;
      values.push(await setNodeValue(request, BRAND_NAME, resellerA, name));
      expect((await valuesAt(request, resellerA)).map((row) => row.attributes.value), 'filter[orgNodeId] lists it').toEqual([name]);
      for (const node of [resellerA, customerA, departmentA]) {
        const effective = await effectiveAt(request, BRAND_NAME, node, (seen) => fromNode(seen, resellerA));
        expect(effective.value, `inherited at ${node}`).toBe(name);
        expect(effective.source).toEqual({ scope: ORG_NODE_SCOPE, scopeId: resellerA });
      }
      const sibling = await effectiveAt(request, BRAND_NAME, customerB, () => true);
      expect(sibling.value, "a sibling subtree never sees A's value").not.toBe(name);
      expect(sibling.source.scope).not.toBe(ORG_NODE_SCOPE);
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [departmentA, customerA, resellerA, customerB, resellerB], shapeTypeNames(types));
    }
  });

  test('the nearest node wins', async ({ request }) => {
    // R1: a customer's own value beats its reseller's; removing it brings the reseller's back
    const types = shapeTypes('ns2');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns2 ${RUN}`, types.reseller, root);
    const customer = await createNode(request, admin, `customer ns2 ${RUN}`, types.customer, reseller);
    const department = await createNode(request, admin, `department ns2 ${RUN}`, types.department, customer);
    const values: string[] = [];
    try {
      values.push(await setNodeValue(request, BRAND_NAME, reseller, `Reseller ${RUN}`));
      const own = await setNodeValue(request, BRAND_NAME, customer, `Customer ${RUN}`);
      values.push(own);
      const below = await effectiveAt(request, BRAND_NAME, department, (seen) => fromNode(seen, customer));
      expect(below.value).toBe(`Customer ${RUN}`);
      await dropValues(request, [own]);
      const after = await effectiveAt(request, BRAND_NAME, department, (seen) => fromNode(seen, reseller));
      expect(after.value, "the reseller's value again").toBe(`Reseller ${RUN}`);
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [department, customer, reseller], shapeTypeNames(types));
    }
  });

  test('a profile value wins over a node value', async ({ request }) => {
    // R1, C3 (§5 Q1): user → profile → org-node → tenant; the profile value is previewed with ?profileId
    const types = shapeTypes('ns3');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns3 ${RUN}`, types.reseller, root);
    const values: string[] = [];
    let profileValue: string | null = null;
    let profileId: string | null = null;
    try {
      // A profile the case owns (spec §9 N12): a built-in profile's value would reach real users.
      profileId = await createProfile(request, `p908-ns3-${RUN}`);
      values.push(await setNodeValue(request, HOME_ROUTE, reseller, SEARCH));
      const nodeOnly = await effectiveAt(request, HOME_ROUTE, reseller, (seen) => fromNode(seen, reseller), profileId);
      expect(nodeOnly.value).toBe(SEARCH);
      // The profile value names its profile through `profileId` (spec p2/40 D6), not `orgNodeId`.
      const document = {
        data: {
          type: 'setting-values',
          attributes: { key: HOME_ROUTE, scope: 'profile', value: HOME },
          relationships: { profileId: { data: { type: 'profiles', id: profileId } } },
        },
      };
      const created = await call(request, admin, 'POST', '/api/admin/setting-values', document);
      expect(created.status, JSON.stringify(created.body)).toBe(201);
      profileValue = resourceOf(created).id;
      const both = await effectiveAt(request, HOME_ROUTE, reseller, (seen) => seen.source.scope === 'profile', profileId);
      expect(both.value, 'the profile wins').toBe(HOME);
      const scopes = both.chain.map((entry) => entry.scope);
      expect(scopes.indexOf('profile'), 'the chain lists profile before org-node').toBeLessThan(scopes.indexOf(ORG_NODE_SCOPE));
      expect(scopes.indexOf(ORG_NODE_SCOPE), 'and org-node before tenant').toBeLessThan(scopes.indexOf('tenant'));
    } finally {
      await dropValues(request, profileValue === null ? values : [...values, profileValue]);
      if (profileId !== null) {
        await dropProfile(request, profileId);
      }
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('the preview lists the node chain', async ({ request }) => {
    // R5: one org-node entry per node of the path, nearest first, between profile and tenant; the root shows none
    const types = shapeTypes('ns4');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns4 ${RUN}`, types.reseller, root);
    const customer = await createNode(request, admin, `customer ns4 ${RUN}`, types.customer, reseller);
    const values: string[] = [];
    try {
      values.push(await setNodeValue(request, BRAND_NAME, reseller, `Chain ${RUN}`));
      const effective = await effectiveAt(request, BRAND_NAME, customer, (seen) => fromNode(seen, reseller));
      const nodes = effective.chain.filter((entry) => entry.scope === ORG_NODE_SCOPE);
      expect(nodes.map((entry) => entry.scopeId), 'nearest first, without the root').toEqual([customer, reseller]);
      expect(nodes.map((entry) => entry.set)).toEqual([false, true]);
      const atRoot = await previewAt(request, admin, BRAND_NAME, root);
      expectStatus(atRoot, 200);
      const rootChain = (atRoot.body.data as { attributes: { chain: Array<{ scope: string }> } }).attributes.chain;
      expect(rootChain.some((entry) => entry.scope === ORG_NODE_SCOPE), 'the root has no node entry').toBe(false);
      const unknown = await previewAt(request, admin, BRAND_NAME, wire('org', '00000000-0000-7000-8000-000000000000'));
      expectError(unknown, 400, 'INVALID_QUERY');
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [customer, reseller], shapeTypeNames(types));
    }
  });

  test('the root takes tenant values, not node values', async ({ request }) => {
    // R2, C2: the root's id is the tenant's, and its values are tenant values
    const root = await ownRootNodeId(request, admin);
    expectError(await postNodeValue(request, admin, BRAND_NAME, root, `Root ${RUN}`), 400, 'orgNodeIsRoot', '/data/relationships/orgNodeId');
  });

  test('a node value names one node of the tenant', async ({ request }) => {
    // R3: required for the scope, refused for another, an unknown node, one value per (key, node)
    const types = shapeTypes('ns5');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns5 ${RUN}`, types.reseller, root);
    const values: string[] = [];
    try {
      expectError(await postNodeValue(request, admin, BRAND_NAME, null, 'x'), 400, 'INVALID_PAYLOAD', '/data/relationships/orgNodeId');
      expectError(await postNodeValue(request, admin, BRAND_NAME, reseller, 'x', 'tenant'), 400, 'INVALID_PAYLOAD', '/data/relationships/orgNodeId');
      expectError(
        await postNodeValue(request, admin, BRAND_NAME, wire('org', '00000000-0000-7000-8000-000000000000'), 'x'),
        400,
        'enum',
        '/data/relationships/orgNodeId',
      );
      values.push(await setNodeValue(request, BRAND_NAME, reseller, `Once ${RUN}`));
      const second = await postNodeValue(request, admin, BRAND_NAME, reseller, `Twice ${RUN}`);
      expectError(second, 409, 'CONFLICT');
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a key without the org-node scope is refused', async ({ request }) => {
    // R3, R9: only definitions that list org-node take it
    const types = shapeTypes('ns6');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns6 ${RUN}`, types.reseller, root);
    try {
      expectError(await postNodeValue(request, admin, NOT_A_NODE_KEY, reseller, 'dark'), 400, 'SCOPE_NOT_ALLOWED');
    } finally {
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a move changes what the subtree inherits', async ({ request }) => {
    // R4: nothing is copied; the moved customer inherits its new reseller's value at once
    const types = shapeTypes('ns7');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const resellerA = await createNode(request, admin, `reseller ns7a ${RUN}`, types.reseller, root);
    const resellerB = await createNode(request, admin, `reseller ns7b ${RUN}`, types.reseller, root);
    const customer = await createNode(request, admin, `customer ns7 ${RUN}`, types.customer, resellerA);
    const values: string[] = [];
    try {
      values.push(await setNodeValue(request, BRAND_NAME, resellerA, `A ${RUN}`));
      values.push(await setNodeValue(request, BRAND_NAME, resellerB, `B ${RUN}`));
      expect((await effectiveAt(request, BRAND_NAME, customer, (seen) => fromNode(seen, resellerA))).value).toBe(`A ${RUN}`);
      expectStatus(await moveNode(request, admin, customer, resellerB), 200);
      const moved = await effectiveAt(request, BRAND_NAME, customer, (seen) => fromNode(seen, resellerB));
      expect(moved.value, "the new reseller's value").toBe(`B ${RUN}`);
      expect(await valuesAt(request, customer), 'nothing was copied to the customer').toEqual([]);
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [customer, resellerA, resellerB], shapeTypeNames(types));
    }
  });

  test('a node with values is not deleted', async ({ request }) => {
    // R4: 409 IN_USE naming the value; once the value is gone, the node goes
    const types = shapeTypes('ns8');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns8 ${RUN}`, types.reseller, root);
    const values: string[] = [];
    try {
      const id = await setNodeValue(request, BRAND_NAME, reseller, `Held ${RUN}`);
      values.push(id);
      const refused = await deleteNode(request, admin, reseller);
      const error = expectError(refused, 409, 'IN_USE');
      expect(JSON.stringify(error.meta ?? {}), 'meta.dependants names the value').toContain(id);
      await dropValues(request, values);
      expectStatus(await deleteNode(request, admin, reseller), 204);
    } finally {
      await dropValues(request, values);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('a theme a node value names is not deleted', async ({ request }) => {
    // R3, R7, C14: G2's restrict sees node values, each its own row: two nodes' values hold one theme
    const types = shapeTypes('ns11');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const resellerA = await createNode(request, admin, `reseller ns11a ${RUN}`, types.reseller, root);
    const resellerB = await createNode(request, admin, `reseller ns11b ${RUN}`, types.reseller, root);
    const themeName = `p908-ns11-${RUN}`;
    const theme = await createTheme(request, themeName, NODE_PRIMARY);
    const values: string[] = [];
    try {
      const atA = await setNodeValue(request, THEME, resellerA, themeName);
      values.push(atA);
      const atB = await setNodeValue(request, THEME, resellerB, themeName);
      values.push(atB);
      const refused = await call(request, admin, 'DELETE', `/api/ui-themes/${encodeURIComponent(theme)}`);
      const error = expectError(refused, 409, 'IN_USE');
      const dependants = JSON.stringify(error.meta ?? {});
      expect(dependants, "A's value holds the theme").toContain(atA);
      expect(dependants, "and B's, a row of its own").toContain(atB);
    } finally {
      await dropValues(request, values);
      await dropTheme(request, theme);
      await cleanUp(request, admin, [resellerA, resellerB], shapeTypeNames(types));
    }
  });

  test('a member cannot write a node value', async ({ request }) => {
    // R6: the definition's writePermission (CUSTOMIZE_APPLICATION), which Standard User lacks
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const types = shapeTypes('ns9');
    await createShapeTypes(request, admin, types);
    const root = await ownRootNodeId(request, admin);
    const reseller = await createNode(request, admin, `reseller ns9 ${RUN}`, types.reseller, root);
    try {
      const result = await postNodeValue(request, member!, BRAND_NAME, reseller, `Member ${RUN}`);
      expect([403], JSON.stringify(result.body)).toContain(result.status);
      expect(await valuesAt(request, reseller)).toEqual([]);
    } finally {
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test("another tenant's node is not a reference", async ({ request }) => {
    // R22: tenant B's node is unknown to tenant A, on a write and on a preview
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const types = shapeTypes('ns10');
    await createShapeTypes(request, tenantB!, types);
    const rootB = await ownRootNodeId(request, tenantB!);
    const resellerB = await createNode(request, tenantB!, `reseller ns10 ${RUN}`, types.reseller, rootB);
    try {
      expectError(await postNodeValue(request, admin, BRAND_NAME, resellerB, `Foreign ${RUN}`), 400, 'enum', '/data/relationships/orgNodeId');
      expectError(await previewAt(request, admin, BRAND_NAME, resellerB), 400, 'INVALID_QUERY');
    } finally {
      await cleanUp(request, tenantB!, [resellerB], shapeTypeNames(types));
    }
  });
});
