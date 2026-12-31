/**
 * P9.02 — the switch, a refresh that names the assignment and rebinds the grant (spec:
 * kn-dev/specs/p9/02-assignments-and-tokens.md → Tokens, Requests: R19–R21, R27, R28, C9, C10,
 * C12). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER required;
 * OIDC_SWITCH_CLIENT_ID and OIDC_SWITCH_REDIRECT_URI, a first-party client with refresh tokens in
 * the body, open every case; OIDC_REFRESH_CLIENT_ID and OIDC_REFRESH_REDIRECT_URI, a client that
 * is not first-party, open the third-party case).
 */
import { test, expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  expectError,
  expectStatus,
  isRecord,
  ownRootNodeId,
  RUN,
  shapeTypeNames,
  shapeTypes,
  type Shape,
} from '../support/org-tree';
import {
  assign,
  assignmentsOf,
  asBearer,
  Browser,
  choose,
  claimId,
  claimsOf,
  discovery,
  issuer,
  issuerCall,
  newPerson,
  patchAssignment,
  pickerOf,
  profileIdOf,
  redeem,
  refresh,
  refreshClient,
  retire,
  signIn,
  statusOf,
  switchClient,
  switchTo,
  SWITCH_WAIT,
  within,
  type OidcClient,
  type Person,
  type Tokens,
  userinfoStatus,
} from '../support/sign-in';
import { forSlice, sliceBuilt } from '../support/slices';

/** A built-in profile that holds API_ACCESS and is not Standard User (spec §6). */
const OTHER_PROFILE = 'Marketing User';

interface Setup {
  readonly person: Person;
  readonly root: string;
  readonly atRoot: string;
  readonly atReseller: string;
  readonly reseller: string;
  readonly types: Shape;
}

/** A person with a root assignment and one at a reseller, signed in at the root by `oidc`. */
async function setUp(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  tag: string,
  oidc: OidcClient,
): Promise<{ setup: Setup; tokens: Tokens; refreshToken: string; browser: Browser }> {
  const types = shapeTypes(tag);
  await createShapeTypes(request, admin, types);
  const root = await ownRootNodeId(request, admin);
  const reseller = await createNode(request, admin, `reseller ${tag} ${RUN}`, types.reseller, root);
  const person = await newPerson(playwright, request, 'Standard User');
  const [rootRow] = await assignmentsOf(request, person.id);
  const atReseller = await assign(request, person.id, reseller, await profileIdOf(request, OTHER_PROFILE));
  const browser = await Browser.open(playwright);
  const { stop: picker, flow } = await signIn(browser, oidc, person);
  expect(pickerOf(picker.page), 'the picker').not.toBeNull();
  const tokens = await redeem(request, await choose(browser, picker.page, oidc, rootRow.id), flow);
  expect(tokens.refreshToken, `${oidc.clientId} answers a refresh token in the body`).not.toBeNull();
  return {
    setup: { person, root, atRoot: rootRow.id, atReseller, reseller, types },
    tokens,
    refreshToken: tokens.refreshToken as string,
    browser,
  };
}

/** Deletes `extraNodes` (each of the setup's types) before the setup's own node and types. */
async function tearDown(request: APIRequestContext, setup: Setup, browser: Browser, extraNodes: readonly string[] = []): Promise<void> {
  await browser.dispose();
  await retire(request, [setup.person.id]);
  await cleanUp(request, admin, [...extraNodes, setup.reseller], shapeTypeNames(setup.types));
}

function client(): OidcClient {
  return switchClient as OidcClient;
}

test.describe('P9.02 switch', forSlice('p9/02'), () => {
  test.skip(issuer === null || switchClient === null, SWITCH_WAIT);

  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('a switch is a refresh that names the assignment', async ({ playwright, request }) => {
    // R19, R21, C9: the refresh grant's answer, bound to the target, with a new refresh token
    const { setup, refreshToken, browser } = await setUp(playwright, request, 'sw1', client());
    try {
      const answer = await switchTo(request, client(), refreshToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      expect(['Bearer', 'DPoP']).toContain(answer.json.token_type);
      expect(typeof answer.json.expires_in).toBe('number');
      expect(typeof answer.json.refresh_token, 'the family rotates').toBe('string');
      expect(answer.json.refresh_token).not.toBe(refreshToken);
      const claims = claimsOf(String(answer.json.access_token));
      expect(claims.org_assignment).toBe(claimId(setup.atReseller));
      expect(claims.org_node).toBe(claimId(setup.reseller));
      expect(claims.profile_name).toBe(OTHER_PROFILE);
      const discovered = await discovery(request);
      expect(discovered.claims_supported).toEqual(expect.arrayContaining(['org_node', 'org_assignment']));
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test('a client that is not first-party cannot switch', async ({ playwright, request }) => {
    // R19: the parameter is refused, and the refresh token is not spent
    test.skip(refreshClient === null, 'needs OIDC_REFRESH_CLIENT_ID and OIDC_REFRESH_REDIRECT_URI, a client that is not first-party');
    const { setup, tokens, refreshToken, browser } = await setUp(playwright, request, 'sw2', refreshClient!);
    try {
      const answer = await switchTo(request, refreshClient!, refreshToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(400);
      expect(answer.json.error).toBe('invalid_request');
      expect(await statusOf(request, tokens.accessToken, '/api/me'), 'the access token still works').toBe(200);
      const plain = await refresh(request, refreshClient!, refreshToken);
      expect(plain.status, 'the refresh token was not spent').toBe(200);
      expect(claimsOf(String(plain.json.access_token)).org_assignment).toBe(claimId(setup.atRoot));
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test("a target that is not the user's live assignment is invalid_target", async ({ playwright, request }) => {
    // R20: another user's, a suspended own one and an unknown id answer the same, and spend nothing
    const { setup, refreshToken, browser } = await setUp(playwright, request, 'sw3', client());
    const other = await newPerson(playwright, request, 'Standard User');
    try {
      const [othersRoot] = await assignmentsOf(request, other.id);
      expectStatus(await patchAssignment(request, setup.atReseller, { status: 'SUSPENDED' }), 200);
      const answers = [
        await switchTo(request, client(), refreshToken, othersRoot.id),
        await switchTo(request, client(), refreshToken, setup.atReseller),
        await switchTo(request, client(), refreshToken, '019a0000-0000-7000-8000-000000000000'), // claim
      ];
      for (const answer of answers) {
        expect(answer.status, JSON.stringify(answer.json)).toBe(400);
        expect(answer.json.error).toBe('invalid_target');
      }
      expect(new Set(answers.map((answer) => answer.json.error_description)).size, 'one description for all').toBe(1);
      const plain = await refresh(request, client(), refreshToken);
      expect(plain.status, 'nothing was spent').toBe(200);
      expect(claimsOf(String(plain.json.access_token)).org_assignment).toBe(claimId(setup.atRoot));
    } finally {
      await retire(request, [other.id]);
      await tearDown(request, setup, browser);
    }
  });

  test('a switch rebinds the grant and ends the old token', async ({ playwright, request }) => {
    // R21, C10: the old access token is revoked (the edge refuses it within the bound); the new
    // one works where a non-root binding may go
    const { setup, tokens, refreshToken, browser } = await setUp(playwright, request, 'sw4', client());
    try {
      expect(await statusOf(request, tokens.accessToken, '/api/me')).toBe(200);
      const answer = await switchTo(request, client(), refreshToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      const ended = await within(async () => (await statusOf(request, tokens.accessToken, '/api/me')) === 401);
      expect(ended, 'the old token is refused').toBe(true);
      expect(await statusOf(request, String(answer.json.access_token), '/api/me')).toBe(200);
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test('a refresh after a switch keeps the new assignment', async ({ playwright, request }) => {
    // R21, R23: the new refresh token keeps the binding; the one the switch spent is refused
    const { setup, refreshToken, browser } = await setUp(playwright, request, 'sw5', client());
    try {
      const answer = await switchTo(request, client(), refreshToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      const refreshed = await refresh(request, client(), String(answer.json.refresh_token));
      expect(refreshed.status, JSON.stringify(refreshed.json)).toBe(200);
      expect(claimsOf(String(refreshed.json.access_token)).org_assignment).toBe(claimId(setup.atReseller));
      const spent = await refresh(request, client(), refreshToken);
      expect(spent.status, 'the switch spent the old refresh token').toBe(400);
      expect(spent.json.error).toBe('invalid_grant');
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test("/api/me/org-assignments lists only the caller's live assignments", async ({ playwright, request }) => {
    // R27: own live assignments only, with node and profile names on include
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw6', client());
    const suspendedNode = await createNode(request, admin, `reseller sw6b ${RUN}`, setup.types.reseller, setup.root);
    try {
      const suspended = await assign(request, setup.person.id, suspendedNode, await profileIdOf(request, 'Standard User'));
      expectStatus(await patchAssignment(request, suspended, { status: 'SUSPENDED' }), 200);
      const listed = await call(request, asBearer(tokens.accessToken), 'GET', '/api/me/org-assignments?include=orgNode,profile');
      expectStatus(listed, 200);
      const ids = (Array.isArray(listed.body.data) ? listed.body.data : []).map((row) => String((row as { id: string }).id));
      expect(ids.sort()).toEqual([setup.atRoot, setup.atReseller].sort());
      const included = Array.isArray(listed.body.included) ? listed.body.included.filter(isRecord) : [];
      const node = included.find((row) => row.type === 'org-nodes' && row.id === setup.reseller);
      expect(isRecord(node?.attributes) ? node?.attributes : {}).toEqual({ name: `reseller sw6 ${RUN}`, nodeType: setup.types.reseller });
      expect(included.some((row) => row.type === 'profiles' && isRecord(row.attributes) && row.attributes.name === OTHER_PROFILE)).toBe(true);
    } finally {
      // the suspended node goes before tearDown deletes its type (slice 01 R3)
      await tearDown(request, setup, browser, [suspendedNode]);
    }
  });

  test('a non-root binding passes only the allow-list', async ({ playwright, request }) => {
    // R28, C12: the shell's boot loads, the caller's own security routes and userinfo pass;
    // anything else is 403 ORG_NODE_NOT_ENFORCED at the edge, an identity admin route included
    const { setup, refreshToken, browser } = await setUp(playwright, request, 'sw7', client());
    try {
      const answer = await switchTo(request, client(), refreshToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      const token = String(answer.json.access_token);
      const bearer = asBearer(token);
      for (const path of ['/api/me?include=permissions', '/api/me/org-assignments', '/api/me/settings', '/api/ui/manifest']) {
        expectStatus(await call(request, bearer, 'GET', path), 200);
      }
      const messages = await call(request, bearer, 'GET', '/api/ui/messages');
      expect(messages.status, 'the message catalog is not guarded').not.toBe(403);
      const userinfo = String((await discovery(request)).userinfo_endpoint);
      expect(await userinfoStatus(request, userinfo, token)).toBe(200);
      // `I/mfa-factors` lists one user's factors: `filter[user]` is required, here the caller's own, a UUID (mfa-factors.yaml)
      for (const path of ['/device-sessions', `/mfa-factors?filter%5Buser%5D=${claimId(setup.person.id)}`]) {
        expect((await issuerCall(request, 'GET', path, token)).status, `${path} is the caller's own`).toBe(200);
      }
      // slice p9/04 opens the caller's own permissions (its §5 Q1, `self`)
      // slice p9/07 opens nodes, types and users to a node admin (`subtree-admin`): the profiles stay closed
      const closed = [
        ...(sliceBuilt('p9/07') ? ['/api/profiles'] : ['/api/org-node-types', '/api/users']),
        ...(sliceBuilt('p9/04') ? [] : ['/api/me/permissions']),
      ];
      for (const path of closed) {
        expectError(await call(request, bearer, 'GET', path), 403, 'ORG_NODE_NOT_ENFORCED');
      }
      const claimLink = await issuerCall(request, 'POST', '/claim-links', token, {
        data: { type: 'claim-links', relationships: { user: { data: { type: 'users', id: setup.person.id } } } },
      });
      expect(claimLink).toEqual({ status: 403, code: 'ORG_NODE_NOT_ENFORCED' });
      expectStatus(await call(request, admin, 'GET', '/api/org-node-types'), 200);
    } finally {
      await tearDown(request, setup, browser);
    }
  });
});
