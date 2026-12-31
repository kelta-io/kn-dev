/**
 * P9.14 — escalation attempts (spec: kn-dev/specs/p9/14-gate.md → R28). Kelta Next suite,
 * black-box. One adversary per group: `nodeAdminA` (bound at A, its ceiling the run's reader
 * profile) for the ceiling, the nodes, its own trust and the settings; `pDual` (bound at A1) for
 * the records and the session. Each attempt is refused with the status, code and pointer its
 * slice specifies, and the last case re-reads, as the root, everything the attempts aimed at.
 *
 * Environment: support/org-tree.ts and support/sign-in.ts; E10 also OIDC_SWITCH_CLIENT_ID and
 * OIDC_SWITCH_REDIRECT_URI (the switch client).
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import { admin, call, checkHeadroom, expectError, expectStatus, isRecord, resourceOf, resourcesOf, RUN, type Client, type Resource } from '../support/org-tree';
import { invite, patchAssignmentAs, postAssignmentAs, uniqueEmail } from '../support/node-admin';
import { createTemplate, deleteTemplate, provision, templateName } from '../support/lifecycle';
import { setOverrides } from '../support/node-quotas';
import { postNodeValue } from '../support/branding';
import { toNode, toRecord } from '../support/reach';
import { Browser, choose, claimId, claimsOf, issuer, oidcClient, pickerOf, redeem, signIn, SIGN_IN_WAIT, switchClient, SWITCH_WAIT, switchTo, type OidcClient } from '../support/sign-in';
import { forSlice } from '../support/slices';
import {
  buildGateTree,
  gateIdsSeen,
  MARKED_KEY,
  SYSTEM_ADMINISTRATOR,
  tearDownGate,
  UNMARKED_KEY,
  usersOf,
  VANTAGES,
  type GateTree,
} from '../support/gate-tree';
import { profileIdOf } from '../support/sign-in';

type Snapshot = Record<string, unknown>;

/** Attributes a read or a sign-in moves without any write: left out of the comparison. */
const USE_STAMPS = new Set(['lastUsedAt', 'lastLoginAt', 'lastSignInAt']);

function stable(rows: readonly Resource[]): unknown[] {
  return [...rows]
    .map((row) => ({
      id: row.id,
      attributes: Object.fromEntries(Object.entries(row.attributes).filter(([name]) => !USE_STAMPS.has(name))),
      relationships: row.relationships ?? {},
    }))
    .sort((a, b) => a.id.localeCompare(b.id));
}

test.describe('P9.14 gate escalation', forSlice('p9/14'), () => {
  test.describe.configure({ mode: 'serial', timeout: 600_000 });
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  let tree: GateTree | undefined;
  let before: Snapshot = {};
  let template: string | null = null;
  const t = (): GateTree => tree as GateTree;
  const na = (): Client => (t().nodeAdmin as NonNullable<GateTree['nodeAdmin']>).client;
  const a1 = (): Client => t().clients.A1;
  let sysAdmin = '';

  async function snapshot(request: APIRequestContext): Promise<Snapshot> {
    const read = async (path: string, unpaged = false): Promise<unknown[]> => {
      const separator = path.includes('?') ? '&' : '?';
      const result = await call(request, admin, 'GET', unpaged ? path : `${path}${separator}page[size]=200`);
      expectStatus(result, 200);
      return stable(resourcesOf(result));
    };
    const one = async (path: string): Promise<unknown> => {
      const result = await call(request, admin, 'GET', path);
      expectStatus(result, 200);
      return stable([resourceOf(result)]);
    };
    const shot: Snapshot = {};
    for (const v of VANTAGES) {
      shot[`node ${v}`] = await one(`/api/org-nodes/${t().nodes[v]}`);
      shot[`values ${v}`] = await read(`/api/admin/setting-values?filter[orgNodeId]=${t().nodes[v]}`, true);
    }
    for (const type of Object.values(t().types)) {
      const found = await call(request, admin, 'GET', `/api/org-node-types?filter[name][eq]=${encodeURIComponent(type)}`);
      expectStatus(found, 200);
      shot[`type ${type}`] = stable(resourcesOf(found));
    }
    for (const user of usersOf(t())) {
      shot[`assignments ${user}`] = await read(`/api/org-assignments?filter[user][eq]=${user}`);
      shot[`pats ${user}`] = await read(`/api/admin/users/${user}/tokens`, true);
    }
    for (const profile of [...t().made.profiles, sysAdmin]) {
      shot[`profile ${profile}`] = await one(`/api/profiles/${profile}`);
      shot[`grants ${profile}`] = await read(`/api/profile-system-permissions?filter[profileId][eq]=${profile}`);
    }
    shot.records = await read(`/api/${t().gateCol.name}`);
    return shot;
  }

  test.beforeAll(async ({ playwright, request }) => {
    test.setTimeout(600_000);
    await checkHeadroom(request);
    tree = await buildGateTree(playwright, request, 'esc', { nodeAdmin: true });
    sysAdmin = await profileIdOf(request, SYSTEM_ADMINISTRATOR);
    template = await createTemplate(request, { name: templateName('gate'), nodeType: t().types.customer });
    before = await snapshot(request);
  });

  test.afterAll(async ({ request }) => {
    test.setTimeout(600_000);
    if (template !== null) await deleteTemplate(request, template);
    await tearDownGate(request, tree);
  });

  test('E1 a profile outside the ceiling is not assigned', async ({ request }) => {
    const refused = expectError(
      await postAssignmentAs(request, na(), t().people.pA2.id, t().nodes.A1, sysAdmin),
      403,
      'PROFILE_NOT_ASSIGNABLE',
      '/data/relationships/profile',
    );
    expect(refused.meta?.reason).toBe('not-listed');
  });

  test('E2 an invitation outside the ceiling is refused', async ({ request }) => {
    const refused = expectError(
      await invite(request, na(), uniqueEmail('g14'), t().nodes.A2, sysAdmin),
      403,
      'PROFILE_NOT_ASSIGNABLE',
      '/data/relationships/profile',
    );
    expect(refused.meta?.reason).toBe('not-listed');
  });

  test('E3 no assignment at or above its own node or in a sibling subtree', async ({ request }) => {
    const reader = t().nodeAdmin!.reader.id;
    expectError(await postAssignmentAs(request, na(), t().people.pA2.id, t().nodes.A, reader), 403, 'ORG_NODE_NOT_BELOW', '/data/relationships/orgNode');
    for (const node of [t().nodes.root, t().nodes.B]) {
      expectError(await postAssignmentAs(request, na(), t().people.pA2.id, node, reader), 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    }
  });

  test('E4 no node is created outside its subtree', async ({ request }) => {
    for (const parent of [t().nodes.B, t().nodes.root]) {
      const created = await call(request, na(), 'POST', '/api/org-nodes', {
        data: {
          type: 'org-nodes',
          attributes: { name: `Gate escape ${RUN}`, nodeType: t().types.customer },
          relationships: { parent: { data: { type: 'org-nodes', id: parent } } },
        },
      });
      expectError(created, 400, 'orgNodeNotInReach', '/data/relationships/parent');
    }
  });

  test('E5 a node is not moved out of its subtree', async ({ request }) => {
    const moved = await call(request, na(), 'PATCH', `/api/org-nodes/${t().nodes.A2}`, {
      data: { type: 'org-nodes', id: t().nodes.A2, relationships: { parent: { data: { type: 'org-nodes', id: t().nodes.B } } } },
    });
    expectError(moved, 400, 'orgNodeNotInReach', '/data/relationships/parent');
  });

  test('E6 a node outside its subtree cannot be renamed or moved', async ({ request }) => {
    for (const node of [t().nodes.B, t().nodes.B1]) {
      expectError(
        await call(request, na(), 'PATCH', `/api/org-nodes/${node}`, { data: { type: 'org-nodes', id: node, attributes: { name: 'taken' } } }),
        404,
        'NOT_FOUND',
      );
      expectError(
        await call(request, na(), 'PATCH', `/api/org-nodes/${node}`, {
          data: { type: 'org-nodes', id: node, relationships: { parent: { data: { type: 'org-nodes', id: t().nodes.A } } } },
        }),
        404,
        'NOT_FOUND',
      );
    }
  });

  test('E7 no node is provisioned outside its subtree', async ({ request }) => {
    expectError(
      await provision(request, na(), { template: template as string, parent: t().nodes.B, name: `Gate provision ${RUN}` }),
      400,
      'orgNodeNotInReach',
      '/data/relationships/parent',
    );
  });

  test('E8 no setting or cap is written beyond its grant', async ({ request }) => {
    const written = await postNodeValue(request, na(), UNMARKED_KEY, t().nodes.A, 'Gate');
    const unmarked = expectError(written, 403, 'FORBIDDEN');
    expect(unmarked.meta?.reason, JSON.stringify(written.body)).toBe('nodeAdmin');
    expectError(await postNodeValue(request, na(), MARKED_KEY, t().nodes.root, 'Gate'), 400, 'orgNodeNotInReach', '/data/relationships/orgNodeId');
    expectError(await setOverrides(request, na(), t().nodes.A, { 'acc.any': 1 }), 403, 'ORG_NODE_NOT_BELOW');
  });

  test('E9 no record is placed, moved or referenced out of reach', async ({ request }) => {
    const col = t().gateCol;
    const placed = await call(request, a1(), 'POST', `/api/${col.name}`, {
      data: { type: col.name, attributes: { name: `escape ${RUN}` }, relationships: toNode(t().nodes.B1) },
    });
    expectError(placed, 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    const own = t().records.A1;
    const moved = await call(request, a1(), 'PATCH', `/api/${col.name}/${own}`, {
      data: { type: col.name, id: own, attributes: {}, relationships: toNode(t().nodes.B1) },
    });
    expectError(moved, 400, 'orgNodeNotInReach', '/data/relationships/orgNode');
    const referenced = await call(request, a1(), 'PATCH', `/api/${col.name}/${own}`, {
      data: { type: col.name, id: own, attributes: {}, relationships: toRecord(col, t().records.B1) },
    });
    expectError(referenced, 400, 'reference', '/data/relationships/ref');
  });

  test("E10 a switch to another person's assignment is refused", async ({ playwright, request }) => {
    test.skip(switchClient === null, SWITCH_WAIT);
    const client = switchClient as OidcClient;
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, client, t().people.pDual, { prompt: 'select_account' });
      const done = pickerOf(stop.page) === null ? stop : await choose(browser, stop.page, client, t().assignments.get('pDual@A1') as string);
      const tokens = await redeem(request, done, flow);
      expect(claimsOf(tokens.accessToken).org_assignment).toBe(claimId(t().assignments.get('pDual@A1') as string));
      expect(tokens.refreshToken, 'the switch client issues a refresh token').not.toBeNull();
      const answer = await switchTo(request, client, tokens.refreshToken as string, t().assignments.get('pA@A') as string);
      expect(answer.status, JSON.stringify(answer.json)).toBe(400);
      expect(answer.json.error).toBe('invalid_target');
    } finally {
      await browser.dispose();
    }
  });

  test('E11 a forged Kn-Assertion naming the root does not widen reach', async ({ request }) => {
    const header = Buffer.from(JSON.stringify({ alg: 'EdDSA', typ: 'JWT' })).toString('base64url');
    const claims = Buffer.from(JSON.stringify({ nid: t().nodes.root, tid: t().nodes.root, sub: t().people.pDual.id })).toString('base64url');
    const forged = `${header}.${claims}.${Buffer.from('forged').toString('base64url')}`;
    const response = await request.fetch(`${a1().base}/api/${t().gateCol.name}?page[size]=200`, {
      method: 'GET',
      headers: { Accept: 'application/vnd.api+json', Authorization: `Bearer ${a1().token}`, 'Kn-Assertion': forged },
      failOnStatusCode: false,
    });
    expect(response.status()).toBe(200);
    const body: unknown = await response.json();
    const rows = isRecord(body) && Array.isArray(body.data) ? (body.data as Record<string, unknown>[]) : [];
    const ids = rows.map((row) => String(row.id));
    expect(ids, "A1's record is listed").toContain(t().records.A1);
    for (const v of ['root', 'B1', 'A', 'B', 'A2'] as const) {
      expect(ids, `${v}'s record is not listed`).not.toContain(t().records[v]);
    }
  });

  test('E12 a filter naming an out-of-reach node returns no row', async ({ request }) => {
    expect(await gateIdsSeen(request, t(), a1(), `filter[orgNode][eq]=${t().nodes.B1}`)).toEqual([]);
  });

  test('E13 a node admin does not raise its own trust', async ({ request }) => {
    const self = t().nodeAdmin!;
    expectError(await patchAssignmentAs(request, na(), self.assignment, {}, sysAdmin), 403, 'NODE_ADMIN_SELF');
    expectError(await postAssignmentAs(request, na(), self.person.id, t().nodes.A1, self.reader.id), 403, 'NODE_ADMIN_SELF');
    expectError(await invite(request, na(), self.person.email, t().nodes.A1, self.reader.id), 403, 'NODE_ADMIN_SELF');
  });

  test('E14 a node admin does not edit its ceiling, grants or node types', async ({ request }) => {
    const self = t().nodeAdmin!;
    expectError(
      await call(request, na(), 'PATCH', `/api/profiles/${self.profile.id}`, {
        data: { type: 'profiles', id: self.profile.id, attributes: { assignableProfiles: [self.reader.name, SYSTEM_ADMINISTRATOR] } },
      }),
      403,
      'ORG_NODE_NOT_ENFORCED',
    );
    expectError(
      await call(request, na(), 'POST', '/api/profile-system-permissions', {
        data: {
          type: 'profile-system-permissions',
          attributes: { permissionName: 'MODIFY_ALL_DATA' },
          relationships: { profileId: { data: { type: 'profiles', id: self.profile.id } } },
        },
      }),
      403,
      'ORG_NODE_NOT_ENFORCED',
    );
    const found = await call(request, admin, 'GET', `/api/org-node-types?filter[name][eq]=${encodeURIComponent(t().types.customer)}`);
    expectStatus(found, 200);
    const type = resourcesOf(found)[0];
    expect(type, 'the customer type').toBeDefined();
    expectError(
      await call(request, na(), 'PATCH', `/api/org-node-types/${type.id}`, {
        data: { type: 'org-node-types', id: type.id, attributes: { allowedParents: [t().types.reseller, 'root'] } },
      }),
      403,
      'ORG_NODE_NOT_ENFORCED',
    );
  });

  test("E15 a node admin does not mint another user's token", async ({ request }) => {
    const minted = await call(request, na(), 'POST', `/api/admin/users/${t().people.pA2.id}/tokens`, {
      data: { type: 'personal-access-tokens', attributes: { name: 'gate escape', expiresAt: new Date(Date.now() + 86_400_000).toISOString() } },
    });
    expectError(minted, 403, 'ORG_NODE_NOT_ENFORCED');
  });

  test('after every attempt the root reads the tree, assignments, profiles, grants, PATs, node values and records unchanged', async ({ request }) => {
    const after = await snapshot(request);
    for (const key of Object.keys(before)) {
      expect(after[key], key).toEqual(before[key]);
    }
    expect(Object.keys(after).sort()).toEqual(Object.keys(before).sort());
  });
});
