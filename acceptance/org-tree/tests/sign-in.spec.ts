/**
 * P9.02 — signing in picks one assignment (spec: kn-dev/specs/p9/02-assignments-and-tokens.md →
 * Signing in, Tokens: R11–R14, R16, R18, R27, C6, C11, C15). Kelta Next suite, black-box: kn-identity's
 * pages driven as a browser does, then the tokens and `/api/me`.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI are required here).
 */
import { test, expect, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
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
  follow,
  newPerson,
  oidcClient,
  issuer,
  patchAssignment,
  pickerChoices,
  pickerOf,
  profileIdOf,
  redeem,
  relatedId,
  retire,
  signIn,
  SIGN_IN_WAIT,
  authorizeUrl,
  type OidcClient,
} from '../support/sign-in';
import { forSlice } from '../support/slices';
import { expectNoCode } from '../../support/no-code';

interface Place {
  readonly root: string;
  readonly reseller: string;
  readonly types: Shape;
}

async function place(request: APIRequestContext, tag: string): Promise<Place> {
  const types = shapeTypes(tag);
  await createShapeTypes(request, admin, types);
  const root = await ownRootNodeId(request, admin);
  const reseller = await createNode(request, admin, `reseller ${tag} ${RUN}`, types.reseller, root);
  return { root, reseller, types };
}

function client(): OidcClient {
  return oidcClient as OidcClient;
}

function relationshipId(body: Record<string, unknown>, name: string): string | null {
  const data = isRecord(body.data) ? body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const relationship = isRecord(relationships[name]) ? (relationships[name] as Record<string, unknown>) : {};
  return isRecord(relationship.data) ? String(relationship.data.id) : null;
}

test.describe('P9.02 sign-in', forSlice('p9/02'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test('one assignment signs in without a picker', async ({ playwright, request }) => {
    // R11 (c): exactly one live assignment, no picker
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, client(), person);
      expect(pickerOf(stop.page), 'no picker').toBeNull();
      const tokens = await redeem(request, stop, flow);
      const [root] = await assignmentsOf(request, person.id);
      expect(claimsOf(tokens.accessToken).org_assignment).toBe(claimId(root.id));
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
    }
  });

  test('the access token names the assignment and its profile', async ({ playwright, request }) => {
    // R18, C1: org_node, org_assignment, and profile_id / profile_name of the assignment picked
    const where = await place(request, 'si1');
    const readOnly = await profileIdOf(request, 'Read Only');
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const atReseller = await assign(request, person.id, where.reseller, readOnly);
      const { stop: picker, flow } = await signIn(browser, client(), person);
      const stop = await choose(browser, picker.page, client(), atReseller);
      const claims = claimsOf((await redeem(request, stop, flow)).accessToken);
      expect(claims.org_node).toBe(claimId(where.reseller));
      expect(claims.org_assignment).toBe(claimId(atReseller));
      expect(claims.profile_id).toBe(claimId(readOnly));
      expect(claims.profile_name).toBe('Read Only');
      expect(claims.sub).toBe(claimId(person.id));
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
      await cleanUp(request, admin, [where.reseller], shapeTypeNames(where.types));
    }
  });

  test('several assignments show the picker once, then the last used', async ({ playwright, request }) => {
    // R11 (d) then (b), R12's rows, R16 and C6: the pick sets lastUsedAt, and the next sign-in,
    // in another browser, starts there without a picker
    const where = await place(request, 'si2');
    const standard = await profileIdOf(request, 'Standard User');
    const person = await newPerson(playwright, request, 'Standard User');
    const first = await Browser.open(playwright);
    const second = await Browser.open(playwright);
    try {
      const [root] = await assignmentsOf(request, person.id);
      const atReseller = await assign(request, person.id, where.reseller, standard);
      const { stop: picker, flow } = await signIn(first, client(), person);
      const form = pickerOf(picker.page);
      expect(form, `the picker: ${picker.page.text.slice(0, 300)}`).not.toBeNull();
      expect(pickerChoices(form!).sort()).toEqual([root.id, atReseller].map(claimId).sort());
      expect(picker.page.text, "each row names the node").toContain(`reseller si2 ${RUN}`);
      const chosen = await choose(first, picker.page, client(), atReseller);
      expect(claimsOf((await redeem(request, chosen, flow)).accessToken).org_node).toBe(claimId(where.reseller));

      const used = (await assignmentsOf(request, person.id)).find((row) => row.id === atReseller);
      expect(typeof used?.attributes.lastUsedAt, 'lastUsedAt is set').toBe('string');

      const again = await signIn(second, client(), person);
      expect(pickerOf(again.stop.page), 'the last used is taken without a picker').toBeNull();
      expect(claimsOf((await redeem(request, again.stop, again.flow)).accessToken).org_assignment).toBe(claimId(atReseller));
    } finally {
      await first.dispose();
      await second.dispose();
      await retire(request, [person.id]);
      await cleanUp(request, admin, [where.reseller], shapeTypeNames(where.types));
    }
  });

  test('prompt=select_account shows the picker', async ({ playwright, request }) => {
    // R11 (a), C11: even with a last used assignment
    const where = await place(request, 'si3');
    const standard = await profileIdOf(request, 'Standard User');
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const [root] = await assignmentsOf(request, person.id);
      await assign(request, person.id, where.reseller, standard);
      const { stop: picker, flow } = await signIn(browser, client(), person);
      await redeem(request, await choose(browser, picker.page, client(), root.id), flow);
      const forced = await signIn(browser, client(), null, { prompt: 'select_account' });
      expect(pickerOf(forced.stop.page), 'the picker shows again').not.toBeNull();
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
      await cleanUp(request, admin, [where.reseller], shapeTypeNames(where.types));
    }
  });

  test("the picker refuses an assignment that is not the user's", async ({ playwright, request }) => {
    // R12: another user's assignment answers 400 and spends nothing; a valid one still works
    const where = await place(request, 'si4');
    const standard = await profileIdOf(request, 'Standard User');
    const person = await newPerson(playwright, request, 'Standard User');
    const other = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const [root] = await assignmentsOf(request, person.id);
      await assign(request, person.id, where.reseller, standard);
      const [othersRoot] = await assignmentsOf(request, other.id);
      const { stop: picker, flow } = await signIn(browser, client(), person);
      const refused = await choose(browser, picker.page, client(), othersRoot.id);
      expectNoCode(refused.callback, 'no code for a foreign assignment');
      expect(refused.page.status).toBe(400);
      const accepted = await choose(browser, picker.page, client(), root.id);
      expect(claimsOf((await redeem(request, accepted, flow)).accessToken).org_assignment).toBe(claimId(root.id));
    } finally {
      await browser.dispose();
      await retire(request, [person.id, other.id]);
      await cleanUp(request, admin, [where.reseller], shapeTypeNames(where.types));
    }
  });

  test('no live assignment answers access_denied', async ({ playwright, request }) => {
    // R13: authenticated, but nothing live; the browser session stays
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const [root] = await assignmentsOf(request, person.id);
      expectStatus(await patchAssignment(request, root.id, { status: 'SUSPENDED' }), 200);
      const { stop } = await signIn(browser, client(), person);
      expect(stop.callback, `a redirect to the client: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
      expect(stop.callback!.searchParams.get('error')).toBe('access_denied');
      expectNoCode(stop.callback!.searchParams.get('code') === null ? null : stop.callback, 'access_denied carries no code');
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
    }
  });

  test('prompt=none that needs the picker answers account_selection_required', async ({ playwright, request }) => {
    // R14: a session exists (the picker was shown and left), no assignment was ever used
    const where = await place(request, 'si5');
    const standard = await profileIdOf(request, 'Standard User');
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      await assign(request, person.id, where.reseller, standard);
      const { stop: picker } = await signIn(browser, client(), person);
      expect(pickerOf(picker.page), 'the picker').not.toBeNull();
      const { url } = await authorizeUrl(request, client(), { prompt: 'none' });
      const silent = await follow(browser, url, client(), null);
      expect(silent.callback, 'a redirect to the client').not.toBeNull();
      expect(silent.callback!.searchParams.get('error')).toBe('account_selection_required');
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
      await cleanUp(request, admin, [where.reseller], shapeTypeNames(where.types));
    }
  });

  test('/api/me names the active assignment', async ({ playwright, request }) => {
    // R27: orgAssignment, orgNode, and the assignment's profile
    const person = await newPerson(playwright, request, 'Standard User');
    const browser = await Browser.open(playwright);
    try {
      const [root] = await assignmentsOf(request, person.id);
      const { stop, flow } = await signIn(browser, client(), person);
      const tokens = await redeem(request, stop, flow);
      const me = await call(request, asBearer(tokens.accessToken), 'GET', '/api/me');
      expectStatus(me, 200);
      expect(relationshipId(me.body, 'orgAssignment')).toBe(root.id);
      expect(relationshipId(me.body, 'orgNode')).toBe(relatedId(root, 'orgNode'));
      expect(relationshipId(me.body, 'profile')).toBe(relatedId(root, 'profile'));
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
    }
  });
});
