/**
 * P9.02 — the switch, an RFC 8693 token exchange that rebinds the grant (spec:
 * kn-dev/specs/p9/02-assignments-and-tokens.md → Tokens, Requests: R19–R21, R27, R28, C9, C10,
 * C12). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required; OIDC_REFRESH_CLIENT_ID and OIDC_REFRESH_REDIRECT_URI open the refresh
 * and foreign-client cases).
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
  ownTenantId,
  RUN,
  shapeTypeNames,
  shapeTypes,
  type Shape,
} from '../support/org-tree';
import {
  ACCESS_TOKEN_TYPE,
  assign,
  assignmentsOf,
  asBearer,
  Browser,
  choose,
  claimsOf,
  discovery,
  exchange,
  issuer,
  newPerson,
  oidcClient,
  patchAssignment,
  pickerOf,
  profileIdOf,
  redeem,
  refreshClient,
  retire,
  signIn,
  SIGN_IN_WAIT,
  statusOf,
  tokenRequest,
  within,
  type OidcClient,
  type Person,
  type Tokens,
  userinfoStatus,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

interface Setup {
  readonly person: Person;
  readonly root: string;
  readonly atRoot: string;
  readonly atReseller: string;
  readonly reseller: string;
  readonly types: Shape;
}

/** A person with a root assignment and one at a reseller, signed in at the root. */
async function setUp(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  tag: string,
  oidc: OidcClient,
): Promise<{ setup: Setup; tokens: Tokens; browser: Browser }> {
  const types = shapeTypes(tag);
  await createShapeTypes(request, admin, types);
  const root = await ownTenantId(request, admin);
  const reseller = await createNode(request, admin, `reseller ${tag} ${RUN}`, types.reseller, root);
  const person = await newPerson(playwright, request, 'Standard User');
  const [rootRow] = await assignmentsOf(request, person.id);
  const atReseller = await assign(request, person.id, reseller, await profileIdOf(request, 'Read Only'));
  const browser = await Browser.open(playwright);
  const { stop: picker, flow } = await signIn(browser, oidc, person);
  expect(pickerOf(picker.page), 'the picker').not.toBeNull();
  const tokens = await redeem(request, await choose(browser, picker.page, oidc, rootRow.id), flow);
  return { setup: { person, root, atRoot: rootRow.id, atReseller, reseller, types }, tokens, browser };
}

async function tearDown(request: APIRequestContext, setup: Setup, browser: Browser): Promise<void> {
  await browser.dispose();
  await retire(request, [setup.person.id]);
  await cleanUp(request, admin, [setup.reseller], shapeTypeNames(setup.types));
}

test.describe('P9.02 switch', forSlice('p9/02'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test("a switch answers RFC 8693's shape", async ({ playwright, request }) => {
    // R19, R21, C9: issued_token_type, token_type, expires_in, and a token bound to the target
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw1', oidcClient!);
    try {
      const answer = await exchange(request, oidcClient!, tokens.accessToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      expect(answer.json.issued_token_type).toBe(ACCESS_TOKEN_TYPE);
      expect(['Bearer', 'DPoP']).toContain(answer.json.token_type);
      expect(typeof answer.json.expires_in).toBe('number');
      expect(answer.json.id_token, 'no ID token').toBeUndefined();
      const claims = claimsOf(String(answer.json.access_token));
      expect(claims.org_assignment).toBe(setup.atReseller);
      expect(claims.org_node).toBe(setup.reseller);
      expect(claims.profile_name).toBe('Read Only');
      const discovered = await discovery(request);
      expect(discovered.grant_types_supported).toContain('urn:ietf:params:oauth:grant-type:token-exchange');
      expect(discovered.claims_supported).toEqual(expect.arrayContaining(['org_node', 'org_assignment']));
      const wrongType = await exchange(request, oidcClient!, String(answer.json.access_token), setup.atRoot, {
        requested_token_type: 'urn:ietf:params:oauth:token-type:id_token',
      });
      expect(wrongType.status).toBe(400);
      expect(wrongType.json.error).toBe('invalid_request');
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test("another client's token is not exchanged", async ({ playwright, request }) => {
    // R19: the subject token must be the requesting client's own
    test.skip(refreshClient === null || refreshClient.clientId === oidcClient!.clientId, 'needs OIDC_REFRESH_CLIENT_ID, a second client');
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw2', oidcClient!);
    try {
      const answer = await exchange(request, refreshClient!, tokens.accessToken, setup.atReseller);
      expect(answer.status).toBe(400);
      expect(answer.json.error).toBe('invalid_grant');
      expect(claimsOf(tokens.accessToken).org_assignment, 'the token is untouched').toBe(setup.atRoot);
      expect(await statusOf(request, tokens.accessToken, '/api/me'), 'and still works').toBe(200);
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test("a target that is not the user's live assignment is invalid_target", async ({ playwright, request }) => {
    // R20: another user's, a suspended own one and an unknown id answer the same
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw3', oidcClient!);
    const other = await newPerson(playwright, request, 'Standard User');
    try {
      const [othersRoot] = await assignmentsOf(request, other.id);
      expectStatus(await patchAssignment(request, setup.atReseller, { status: 'SUSPENDED' }), 200);
      const answers = [
        await exchange(request, oidcClient!, tokens.accessToken, othersRoot.id),
        await exchange(request, oidcClient!, tokens.accessToken, setup.atReseller),
        await exchange(request, oidcClient!, tokens.accessToken, '019a0000-0000-7000-8000-000000000000'),
      ];
      for (const answer of answers) {
        expect(answer.status, JSON.stringify(answer.json)).toBe(400);
        expect(answer.json.error).toBe('invalid_target');
      }
      expect(new Set(answers.map((answer) => answer.json.error_description)).size, 'one description for all').toBe(1);
    } finally {
      await retire(request, [other.id]);
      await tearDown(request, setup, browser);
    }
  });

  test('a switch rebinds the grant and ends the old token', async ({ playwright, request }) => {
    // R21, C10: the old access token is revoked (the edge refuses it within the bound); the new
    // one works where a non-root binding may go
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw4', oidcClient!);
    try {
      expect(await statusOf(request, tokens.accessToken, '/api/me')).toBe(200);
      const answer = await exchange(request, oidcClient!, tokens.accessToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      const ended = await within(async () => (await statusOf(request, tokens.accessToken, '/api/me')) === 401);
      expect(ended, 'the old token is refused').toBe(true);
      expect(await statusOf(request, String(answer.json.access_token), '/api/me')).toBe(200);
      const again = await exchange(request, oidcClient!, tokens.accessToken, setup.atRoot);
      expect(again.status, 'the revoked token cannot switch again').toBe(400);
      expect(again.json.error).toBe('invalid_grant');
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test('a refresh after a switch keeps the new assignment', async ({ playwright, request }) => {
    // R21, R23: the refresh family rotates with the switch; the old refresh token is spent
    test.skip(refreshClient === null, 'needs OIDC_REFRESH_CLIENT_ID and OIDC_REFRESH_REDIRECT_URI');
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw5', refreshClient!);
    try {
      expect(tokens.refreshToken, 'the refresh client answers a refresh token').not.toBeNull();
      const answer = await exchange(request, refreshClient!, tokens.accessToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      expect(typeof answer.json.refresh_token, 'a new refresh token').toBe('string');
      const refreshed = await tokenRequest(request, {
        grant_type: 'refresh_token',
        client_id: refreshClient!.clientId,
        refresh_token: String(answer.json.refresh_token),
      });
      expect(refreshed.status, JSON.stringify(refreshed.json)).toBe(200);
      expect(claimsOf(String(refreshed.json.access_token)).org_assignment).toBe(setup.atReseller);
    } finally {
      await tearDown(request, setup, browser);
    }
  });

  test("/api/me/org-assignments lists only the caller's live assignments", async ({ playwright, request }) => {
    // R27: own live assignments only, with node and profile names on include
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw6', oidcClient!);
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
      expect(included.some((row) => row.type === 'profiles' && isRecord(row.attributes) && row.attributes.name === 'Read Only')).toBe(true);
    } finally {
      await tearDown(request, setup, browser);
      await cleanUp(request, admin, [suspendedNode], []);
    }
  });

  test('a non-root binding passes only the allow-list', async ({ playwright, request }) => {
    // R28, C12: userinfo, /api/me and /api/me/org-assignments; anything else is 403
    // ORG_NODE_NOT_ENFORCED at the edge
    const { setup, tokens, browser } = await setUp(playwright, request, 'sw7', oidcClient!);
    try {
      const answer = await exchange(request, oidcClient!, tokens.accessToken, setup.atReseller);
      expect(answer.status, JSON.stringify(answer.json)).toBe(200);
      const token = String(answer.json.access_token);
      const bearer = asBearer(token);
      expectStatus(await call(request, bearer, 'GET', '/api/me'), 200);
      expectStatus(await call(request, bearer, 'GET', '/api/me/org-assignments'), 200);
      const userinfo = String((await discovery(request)).userinfo_endpoint);
      expect(await userinfoStatus(request, userinfo, token)).toBe(200);
      for (const path of ['/api/org-node-types', '/api/users', '/api/me/permissions']) {
        expectError(await call(request, bearer, 'GET', path), 403, 'ORG_NODE_NOT_ENFORCED');
      }
      expectStatus(await call(request, admin, 'GET', '/api/org-node-types'), 200);
    } finally {
      await tearDown(request, setup, browser);
    }
  });
});
