/**
 * P9.02 — ending access when an assignment or a node changes (spec:
 * kn-dev/specs/p9/02-assignments-and-tokens.md → Ending access: R29–R31, C7). Kelta Next suite,
 * black-box: a token is signed in for, then the edge refuses it within the revocation bound
 * (REVOCATION_BOUND_MS, spec p1/09b's 1 s p99 plus a poll).
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI required).
 */
import { test, expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  expectStatus,
  isRecord,
  ownTenantId,
  patchNode,
  RUN,
  shapeTypeNames,
  shapeTypes,
  until,
} from '../support/org-tree';
import {
  assign,
  assignmentsOf,
  asBearer,
  Browser,
  choose,
  claimsOf,
  deleteAssignment,
  exchange,
  issuer,
  newPerson,
  oidcClient,
  patchAssignment,
  pickerOf,
  profileIdOf,
  redeem,
  retire,
  signIn,
  SIGN_IN_WAIT,
  statusOf,
  within,
  type OidcClient,
  type Person,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

function client(): OidcClient {
  return oidcClient as OidcClient;
}

/** Signs `person` in; picks `assignmentId` when the picker shows. Returns the access token. */
async function tokenFor(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, person: Person, assignmentId: string): Promise<string> {
  const browser = await Browser.open(playwright);
  try {
    const { stop, flow } = await signIn(browser, client(), person);
    const done = pickerOf(stop.page) === null ? stop : await choose(browser, stop.page, client(), assignmentId);
    const token = (await redeem(request, done, flow)).accessToken;
    expect(claimsOf(token).org_assignment, 'bound where the case expects').toBe(assignmentId);
    return token;
  } finally {
    await browser.dispose();
  }
}

async function refusedWithinBound(request: APIRequestContext, token: string): Promise<boolean> {
  return within(async () => (await statusOf(request, token, '/api/me')) === 401);
}

test.describe('P9.02 ending access', forSlice('p9/02'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('removing an assignment ends its tokens', async ({ playwright, request }) => {
    // R29: a token bound to the removed assignment; the user's other assignment is untouched
    const types = shapeTypes('rv1');
    await createShapeTypes(request, admin, types);
    const root = await ownTenantId(request, admin);
    const reseller = await createNode(request, admin, `reseller rv1 ${RUN}`, types.reseller, root);
    const person = await newPerson(playwright, request, 'Standard User');
    try {
      const [atRoot] = await assignmentsOf(request, person.id);
      const atReseller = await assign(request, person.id, reseller, await profileIdOf(request, 'Read Only'));
      const rootToken = await tokenFor(playwright, request, person, atRoot.id);
      const switched = await exchange(request, client(), rootToken, atReseller);
      expect(switched.status, JSON.stringify(switched.json)).toBe(200);
      const resellerToken = String(switched.json.access_token);
      const otherToken = await tokenFor(playwright, request, person, atRoot.id);
      expect(await statusOf(request, resellerToken, '/api/me')).toBe(200);
      expectStatus(await deleteAssignment(request, atReseller), 204);
      expect(await refusedWithinBound(request, resellerToken), 'the removed assignment is refused').toBe(true);
      expect(await statusOf(request, otherToken, '/api/me'), 'the root binding keeps working').toBe(200);
    } finally {
      await retire(request, [person.id]);
      await cleanUp(request, admin, [reseller], shapeTypeNames(types));
    }
  });

  test('suspending an assignment ends its tokens', async ({ playwright, request }) => {
    // R29: and returning it to ACTIVE does not bring the token back
    const person = await newPerson(playwright, request, 'Standard User');
    try {
      const [atRoot] = await assignmentsOf(request, person.id);
      const token = await tokenFor(playwright, request, person, atRoot.id);
      expect(await statusOf(request, token, '/api/me')).toBe(200);
      expectStatus(await patchAssignment(request, atRoot.id, { status: 'SUSPENDED' }), 200);
      expect(await refusedWithinBound(request, token), 'the suspended assignment is refused').toBe(true);
      expectStatus(await patchAssignment(request, atRoot.id, { status: 'ACTIVE' }), 200);
      expect(await statusOf(request, token, '/api/me'), 'still refused: it was revoked').toBe(401);
    } finally {
      await retire(request, [person.id]);
    }
  });

  test('suspending a node ends the tokens below it', async ({ playwright, request }) => {
    // R30, C7: an assignment at a customer under a suspended reseller; a sibling's stays
    const types = shapeTypes('rv2');
    await createShapeTypes(request, admin, types);
    const root = await ownTenantId(request, admin);
    const reseller = await createNode(request, admin, `reseller rv2 ${RUN}`, types.reseller, root);
    const customer = await createNode(request, admin, `customer rv2 ${RUN}`, types.customer, reseller);
    const sibling = await createNode(request, admin, `reseller rv2b ${RUN}`, types.reseller, root);
    const standard = await profileIdOf(request, 'Standard User');
    const below = await newPerson(playwright, request, null);
    const beside = await newPerson(playwright, request, null);
    try {
      const atCustomer = await assign(request, below.id, customer, standard);
      const atSibling = await assign(request, beside.id, sibling, standard);
      const belowToken = await tokenFor(playwright, request, below, atCustomer);
      const besideToken = await tokenFor(playwright, request, beside, atSibling);
      expectStatus(await patchNode(request, admin, reseller, { status: 'SUSPENDED' }), 200);
      expect(await refusedWithinBound(request, belowToken), 'the subtree is refused').toBe(true);
      expect(await statusOf(request, besideToken, '/api/me'), 'a sibling subtree is untouched').toBe(200);
      expectStatus(await patchNode(request, admin, reseller, { status: 'ACTIVE' }), 200);
      expect(await statusOf(request, belowToken, '/api/me'), 'resuming restores nothing').toBe(401);
    } finally {
      await retire(request, [below.id, beside.id]);
      await cleanUp(request, admin, [customer, reseller, sibling], shapeTypeNames(types));
    }
  });

  test('a profile change applies to the next request and ends nothing', async ({ playwright, request }) => {
    // R31, C1: the server reads the assignment's profile; the token's claim is not read
    const person = await newPerson(playwright, request, 'Standard User');
    try {
      const [atRoot] = await assignmentsOf(request, person.id);
      const token = await tokenFor(playwright, request, person, atRoot.id);
      const readOnly = await profileIdOf(request, 'Read Only');
      expectStatus(await patchAssignment(request, atRoot.id, {}, readOnly), 200);
      const profileNow = async (): Promise<string | null> => {
        const me = await call(request, asBearer(token), 'GET', '/api/me');
        expectStatus(me, 200);
        const data = isRecord(me.body.data) ? me.body.data : {};
        const relationships = isRecord(data.relationships) ? data.relationships : {};
        const profile = isRecord(relationships.profile) ? relationships.profile : {};
        return isRecord(profile.data) ? String(profile.data.id) : null;
      };
      expect(await until(profileNow, (id) => id === readOnly), 'the new profile applies').toBe(readOnly);
      expect(claimsOf(token).profile_name, 'the claim is stale and unread').toBe('Standard User');
    } finally {
      await retire(request, [person.id]);
    }
  });
});
