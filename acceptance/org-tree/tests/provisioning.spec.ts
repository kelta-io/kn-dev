/**
 * P9.12 — node lifecycle: templates, provisioning, suspension's sweep and the flow tools (spec:
 * kn-dev/specs/p9/12-node-lifecycle.md → R1–R21, R22, R56). Kelta Next suite, black-box.
 *
 * Two worlds, both signed in through OIDC: a node admin bound at A (support/node-admin.ts), and a
 * person holding System Administrator at A and at A1 (support/reach.ts), whose runs execute at a
 * node. Every grant case has its negative: a sibling subtree, the root, a member, the ceiling.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect } from '@playwright/test';

import { BRAND_NAME, NOT_A_NODE_KEY } from '../support/branding';
import { createFlow, deleteFlow, errorOf, launched, ORG_CONTEXT_ENDED, runIn, waitThenQuery } from '../support/async';
import { buildAdminWorld, tearDownAdmin, type AdminWorld } from '../support/node-admin';
import { admin, call, checkHeadroom, expectError, expectStatus, getNode, member, patchNode, resourceOf, resourcesOf, ROOT_TYPE, RUN } from '../support/org-tree';
import {
  clearNode,
  createTemplate,
  deleteTemplate,
  metaOf,
  postTemplate,
  provision,
  provisioned,
  recordsAt,
  seed,
  show,
  startOffboarding,
  templateName,
  TEMPLATES,
} from '../support/lifecycle';
import { buildWorld, createCollection, deleteCollection, nodeOf, tearDown, type Collection, type World } from '../support/reach';
import { assignmentsOf, issuer, oidcClient, relatedId, retire, SIGN_IN_WAIT } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe('P9.12 templates and provisioning', forSlice('p9/12'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: AdminWorld | undefined;
  let seeds: Collection | undefined;
  let tenantCol: Collection | undefined;
  const templates: string[] = [];
  const nodes: string[] = [];
  const users: string[] = [];

  const w = (): AdminWorld => {
    if (world === undefined) throw new Error('world not built');
    return world;
  };
  const col = (): Collection => {
    if (seeds === undefined) throw new Error('collection not built');
    return seeds;
  };

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildAdminWorld(playwright, request, 'p912p');
    seeds = await createCollection(request, 'p912_seed', {});
    tenantCol = await createCollection(request, 'p912_tenant', { treeScope: 'tenant' });
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(240_000);
    await retire(request, users);
    for (const node of [...nodes].reverse()) await clearNode(request, node, seeds === undefined ? [] : [seeds]);
    for (const id of templates) await deleteTemplate(request, id);
    if (seeds !== undefined) await deleteCollection(request, seeds);
    if (tenantCol !== undefined) await deleteCollection(request, tenantCol);
    await tearDownAdmin(request, world);
  });

  test('a template is checked when it is saved', async ({ request }) => {
    // R2
    expectError(await postTemplate(request, admin, { name: templateName('root'), displayName: 'x', nodeType: ROOT_TYPE }), 400, 'rootTypeReserved', '/data/attributes/nodeType');
    const nodeType = w().shape.customer;
    // R3: a key without the org-node scope
    expectError(
      await postTemplate(request, admin, { name: templateName('key'), displayName: 'x', nodeType, settings: { [NOT_A_NODE_KEY]: 'dark' } }),
      400,
      'settingNotNodeScoped',
      `/data/attributes/settings/${NOT_A_NODE_KEY}`,
    );
    // R4: a tenant collection, an unknown seed reference, a cycle
    if (tenantCol === undefined) throw new Error('collection not built');
    expectError(
      await postTemplate(request, admin, { name: templateName('tcol'), displayName: 'x', nodeType, seed: [seed(tenantCol, 'one', 'One')] }),
      400,
      'seedCollectionNotNodeScoped',
      '/data/attributes/seed/0/collection',
    );
    expectError(
      await postTemplate(request, admin, { name: templateName('ref'), displayName: 'x', nodeType, seed: [seed(col(), 'one', 'One', 'missing')] }),
      400,
      'seedReference',
      '/data/attributes/seed/0/references/ref',
    );
    expectError(
      await postTemplate(request, admin, {
        name: templateName('cyc'),
        displayName: 'x',
        nodeType,
        seed: [seed(col(), 'one', 'One', 'two'), seed(col(), 'two', 'Two', 'one')],
      }),
      400,
      'seedCycle',
      '/data/attributes/seed',
    );
    expectError(
      await postTemplate(request, admin, { name: templateName('dup'), displayName: 'x', nodeType, seed: [seed(col(), 'one', 'One'), seed(col(), 'one', 'Again')] }),
      400,
      'uniqueItems',
      '/data/attributes/seed/1/key',
    );
  });

  test('a node admin reads templates and writes none', async ({ request }) => {
    // R6, R55: reads are subtree-admin, writes root-only
    const id = await createTemplate(request, { name: templateName('read'), nodeType: w().shape.department });
    templates.push(id);
    expectStatus(await call(request, w().atA, 'GET', `/api/${TEMPLATES}/${id}`), 200);
    expect(resourcesOf(await call(request, w().atA, 'GET', `/api/${TEMPLATES}?page[size]=200`)).map((row) => row.id)).toContain(id);
    expectError(await postTemplate(request, w().atA, { name: templateName('na'), displayName: 'x', nodeType: w().shape.department }), 403, 'ORG_NODE_NOT_ENFORCED');
    expectError(
      await call(request, w().atA, 'PATCH', `/api/${TEMPLATES}/${id}`, { data: { type: TEMPLATES, id, attributes: { displayName: 'Changed' } } }),
      403,
      'ORG_NODE_NOT_ENFORCED',
    );
  });

  test('a node is provisioned from a template in one step', async ({ request }) => {
    // R7, R9, R10, R11, R14
    const id = await createTemplate(request, {
      name: templateName('full'),
      nodeType: w().shape.customer,
      settings: { [BRAND_NAME]: `Brand ${RUN}` },
      seed: [seed(col(), 'child', 'Child', 'parent'), seed(col(), 'parent', 'Parent')],
    });
    templates.push(id);
    const result = await provision(request, admin, { template: id, parent: w().tree.a, name: `Prov ${RUN}` });
    expect(result.status, show(result)).toBe(201);
    const answer = resourceOf(result);
    expect(answer.type).toBe('org-node-provisions');
    expect(answer.attributes).toMatchObject({ seedCount: 2, settingCount: 1 });
    const node = answer.id;
    nodes.push(node);
    expect(relatedId(answer, 'orgNode')).toBe(node);

    const created = resourceOf(await getNode(request, admin, node));
    expect(created.attributes.nodeType).toBe(w().shape.customer);
    const values = resourcesOf(await call(request, admin, 'GET', `/api/admin/setting-values?filter[orgNodeId]=${node}`));
    expect(values.map((row) => [row.attributes.key, row.attributes.value])).toEqual([[BRAND_NAME, `Brand ${RUN}`]]);

    const records = await recordsAt(request, col(), node);
    expect(records.map((row) => row.attributes.name).sort()).toEqual(['Child', 'Parent']);
    const parent = records.find((row) => row.attributes.name === 'Parent');
    const child = records.find((row) => row.attributes.name === 'Child');
    expect(parent && child && relatedId(child, 'ref')).toBe(parent?.id);
    for (const row of records) expect(nodeOf(row)).toBe(node);
  });

  test('one template seeds two nodes with distinct records', async ({ request }) => {
    // R11 (ids derived from the node), R13 (a repeated externalKey)
    const id = await createTemplate(request, { name: templateName('twice'), nodeType: w().shape.customer, seed: [seed(col(), 'only', 'Only')] });
    templates.push(id);
    const externalKey = `acc-p912-${RUN}`;
    const first = await provisioned(request, admin, { template: id, parent: w().tree.a, name: `First ${RUN}`, externalKey });
    nodes.push(first);
    const second = await provisioned(request, admin, { template: id, parent: w().tree.b, name: `Second ${RUN}` });
    nodes.push(second);
    const one = await recordsAt(request, col(), first);
    const two = await recordsAt(request, col(), second);
    expect(one).toHaveLength(1);
    expect(two).toHaveLength(1);
    expect(one[0].id).not.toBe(two[0].id);

    expectError(await provision(request, admin, { template: id, parent: w().tree.b, name: `Third ${RUN}`, externalKey }), 400, 'unique', '/data/attributes/externalKey');
    const found = resourcesOf(await call(request, admin, 'GET', `/api/org-nodes?filter[externalKey][eq]=${externalKey}`));
    expect(found.map((row) => row.id)).toEqual([first]);
  });

  test('a failed seed leaves nothing', async ({ request }) => {
    // R11, R13: the second seed fails validation; the node, the value and the first seed are not kept
    const id = await createTemplate(request, {
      name: templateName('fail'),
      nodeType: w().shape.customer,
      settings: { [BRAND_NAME]: 'Never' },
      seed: [seed(col(), 'good', 'Good'), { collection: col().name, key: 'bad', attributes: { name: { not: 'a string' } } }],
    });
    templates.push(id);
    const name = `Failed ${RUN}`;
    const result = await provision(request, admin, { template: id, parent: w().tree.a, name });
    expect(result.status, show(result)).toBe(400);
    expect(metaOf(result).template).toMatchObject({ member: '/seed/1' });
    const left = resourcesOf(await call(request, admin, 'GET', `/api/org-nodes?filter[name][eq]=${encodeURIComponent(name)}`));
    expect(left).toEqual([]);
    const names = resourcesOf(await call(request, admin, 'GET', `/api/${col().name}?page[size]=200`)).map((row) => row.attributes.name);
    expect(names).not.toContain('Good');
  });

  test('a node admin provisions below its node only', async ({ request }) => {
    // R8, R56; no seeds: a seed is the caller's own write (R11), and the node admin has no data grants
    const id = await createTemplate(request, { name: templateName('below'), nodeType: w().shape.department });
    templates.push(id);
    const below = await provisioned(request, w().atA, { template: id, parent: w().tree.a1, name: `Below ${RUN}` });
    nodes.push(below);
    expectError(await provision(request, w().atA, { template: id, parent: w().tree.b, name: `Sibling ${RUN}` }), 400, 'orgNodeNotInReach', '/data/relationships/parent');
    const root = resourcesOf(await call(request, admin, 'GET', '/api/org-nodes?filter[nodeType][eq]=root'))[0].id;
    expectError(await provision(request, w().atA, { template: id, parent: root, name: `Root ${RUN}` }), 400, 'orgNodeNotInReach', '/data/relationships/parent');
    expectError(
      await provision(request, w().atA, { template: id, parent: w().tree.a1, name: `Keyed ${RUN}`, externalKey: `acc-p912-na-${RUN}` }),
      403,
      'FORBIDDEN',
      '/data/attributes/externalKey',
    );
  });

  test('a member cannot provision', async ({ request }) => {
    test.skip(member === null, 'needs MEMBER_TOKEN');
    if (member === null) return;
    const id = await createTemplate(request, { name: templateName('member'), nodeType: w().shape.customer });
    templates.push(id);
    expect((await provision(request, member, { template: id, parent: w().tree.a, name: `Member ${RUN}` })).status).toBe(403);
    // R6: a caller with neither MANAGE_ORG_TREE nor VIEW_SETUP does not read templates
    expect((await call(request, member, 'GET', `/api/${TEMPLATES}/${id}`)).status).not.toBe(200);
  });

  test('a provision invites its first admin', async ({ request }) => {
    // R12
    const id = await createTemplate(request, { name: templateName('invite'), nodeType: w().shape.customer, adminProfile: w().profiles.member.name });
    templates.push(id);
    const email = `acc-p912-${RUN}@example.test`;
    const result = await provision(request, admin, { template: id, parent: w().tree.b, name: `Invited ${RUN}`, admin: { email, firstName: 'First', lastName: 'Admin' } });
    expect(result.status, show(result)).toBe(201);
    const node = resourceOf(result).id;
    nodes.push(node);
    expect(relatedId(resourceOf(result), 'invitation')).not.toBeNull();
    const user = resourcesOf(await call(request, admin, 'GET', `/api/users?filter[email][eq]=${encodeURIComponent(email)}`))[0];
    expect(user, 'the invited user exists').toBeDefined();
    users.push(user.id);
    const held = (await assignmentsOf(request, user.id)).map((row) => [relatedId(row, 'orgNode'), relatedId(row, 'profile')]);
    expect(held).toEqual([[node, w().profiles.member.id]]);

    // Without an adminProfile, `admin` is refused
    const bare = await createTemplate(request, { name: templateName('bare'), nodeType: w().shape.customer });
    templates.push(bare);
    expectError(
      await provision(request, admin, { template: bare, parent: w().tree.b, name: `Bare ${RUN}`, admin: { email: `acc-p912-bare-${RUN}@example.test` } }),
      400,
      'adminProfileMissing',
      '/data/attributes/admin',
    );
  });

  test("a node admin's provision keeps the ceiling", async ({ request }) => {
    // R12: System Administrator is not in the node admin's assignableProfiles
    const id = await createTemplate(request, { name: templateName('ceil'), nodeType: w().shape.department, adminProfile: 'System Administrator' });
    templates.push(id);
    const name = `Ceiling ${RUN}`;
    expectError(
      await provision(request, w().atA, { template: id, parent: w().tree.a1, name, admin: { email: `acc-p912-ceil-${RUN}@example.test` } }),
      403,
      'PROFILE_NOT_ASSIGNABLE',
      '/data/attributes/admin',
    );
    expect(resourcesOf(await call(request, admin, 'GET', `/api/org-nodes?filter[name][eq]=${encodeURIComponent(name)}`))).toEqual([]);
  });

  test('a node admin cannot offboard', async ({ request }) => {
    // R22: root-only, refused by the tree gate before any read
    expectError(await startOffboarding(request, w().atA, w().tree.a1), 403, 'ORG_NODE_NOT_ENFORCED');
  });
});

test.describe('P9.12 suspension and flow tools', forSlice('p9/12'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let world: World | undefined;
  const flows: string[] = [];

  const w = (): World => {
    if (world === undefined) throw new Error('world not built');
    return world;
  };

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(240_000);
    await checkHeadroom(request);
    world = await buildWorld(playwright, request, 'p912s');
  });

  test.afterAll(async ({ request }) => {
    for (const id of flows) await deleteFlow(request, id);
    if (world !== undefined) {
      for (const node of [world.tree.a1, world.tree.a2]) await patchNode(request, admin, node, { status: 'ACTIVE' });
    }
    await tearDown(request, world);
  });

  test('suspension ends waiting runs at once', async ({ request }) => {
    // R16–R18: a run bound at A1 waits for a signal that never comes; the suspension's job ends it
    const flow = await createFlow(request, { signals: { go: {} }, definition: waitThenQuery(w().nodeCol) });
    flows.push(flow.id);
    const run = await launched(request, w().atA1, flow.id);
    await runIn(request, admin, run, ['WAITING']);
    expectStatus(await patchNode(request, admin, w().tree.a1, { status: 'SUSPENDED' }), 200);
    const ended = await runIn(request, admin, run, ['FAILED']);
    expect(errorOf(ended)).toEqual({ name: ORG_CONTEXT_ENDED, reason: 'node-suspended' });
    expectStatus(await patchNode(request, admin, w().tree.a1, { status: 'ACTIVE' }), 200);
    const after = await runIn(request, admin, run, ['FAILED']);
    expect(after.attributes.status, 'a resume revives nothing').toBe('FAILED');
  });

  test('the status tools act within reach', async ({ request }) => {
    // R20, R21: a run at A suspends A2 (below A); on B it fails as not found
    const flow = await createFlow(request, {
      definition: {
        startAt: 'Suspend',
        states: { Suspend: { type: 'task', tool: 'org-node.suspend', parameters: { 'node.$': '$.input.node' }, resultPath: '$.result', end: true } },
      },
    });
    flows.push(flow.id);
    const within = await runIn(request, w().atA, await launched(request, w().atA, flow.id, { node: w().tree.a2 }));
    expect(within.attributes.status, JSON.stringify(within.attributes)).toBe('SUCCEEDED');
    expect(resourceOf(await getNode(request, admin, w().tree.a2)).attributes.status).toBe('SUSPENDED');
    const outside = await runIn(request, w().atA, await launched(request, w().atA, flow.id, { node: w().tree.b }));
    expect(outside.attributes.status).toBe('FAILED');
    expect(errorOf(outside).name).toBe('OrgNode.NotFound');
    expect(resourceOf(await getNode(request, admin, w().tree.b)).attributes.status).toBe('ACTIVE');
  });
});
