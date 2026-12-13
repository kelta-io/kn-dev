/**
 * P9.08 — branding by node: what a caller bound at a node loads, and kn-identity's pages branded
 * by `kn_org_node` (spec: kn-dev/specs/p9/08-node-settings-and-branding.md → Signed-in callers,
 * Identity pages: R10–R12, R14–R16, R23, C11). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI open every case; TENANT_B_BASE_URL and TENANT_B_TOKEN the foreign-node part).
 * Mail (R17–R21) has no black-box case: kn-identity's, kn-core's and kn-notify's DB tests cover it
 * (spec §6).
 */
import { randomUUID } from 'node:crypto';

import { test, expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  ownTenantId,
  RUN,
  shapeTypeNames,
  shapeTypes,
  tenantB,
  type Shape,
} from '../support/org-tree';
import {
  BRAND_NAME,
  createSetMessage,
  createTheme,
  dropMessages,
  dropTheme,
  dropValues,
  effectiveAt,
  fromNode,
  HOME,
  HOME_ROUTE,
  manifestOf,
  MESSAGE_SET,
  messagesOf,
  mySettings,
  NODE_PRIMARY,
  ORG_NODE_SCOPE,
  postNodeValue,
  setNodeValue,
  signInClient,
  THEME,
  tokenAt,
} from '../support/branding';
import {
  asBearer,
  assign,
  assignmentsOf,
  authorizeUrl,
  Browser,
  claimsOf,
  follow,
  issuer,
  newPerson,
  oidcClient,
  pickerOf,
  profileIdOf,
  redeem,
  retire,
  signIn,
  SIGN_IN_WAIT,
  type Page,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

/** A built-in profile that holds API_ACCESS and is not Standard User (spec p9/02 §6). */
const OTHER_PROFILE = 'Marketing User';

/** The identity copy key of the sign-in page's heading (kn-identity's packaged `ui-messages`). */
const HEADING_KEY = 'module.kn-identity.sign-in.heading';

interface Tree {
  readonly types: Shape;
  readonly root: string;
  readonly resellerA: string;
  readonly customerA: string;
  readonly resellerB: string;
}

/** root → reseller A → customer A, and reseller B beside A. */
async function buildTree(request: APIRequestContext, tag: string): Promise<Tree> {
  const types = shapeTypes(tag);
  await createShapeTypes(request, admin, types);
  const root = await ownTenantId(request, admin);
  const resellerA = await createNode(request, admin, `reseller ${tag}a ${RUN}`, types.reseller, root);
  const customerA = await createNode(request, admin, `customer ${tag}a ${RUN}`, types.customer, resellerA);
  const resellerB = await createNode(request, admin, `reseller ${tag}b ${RUN}`, types.reseller, root);
  return { types, root, resellerA, customerA, resellerB };
}

async function tearDownTree(request: APIRequestContext, tree: Tree): Promise<void> {
  await cleanUp(request, admin, [tree.customerA, tree.resellerA, tree.resellerB], shapeTypeNames(tree.types));
}

/** The sign-in page of a fresh authorization request with `extra` parameters, unauthenticated. */
async function signInPage(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, extra: Record<string, string>): Promise<Page> {
  const browser = await Browser.open(playwright);
  try {
    const { url } = await authorizeUrl(request, signInClient(), extra);
    const stop = await follow(browser, url, signInClient(), null);
    expect(stop.callback, 'an unauthenticated request stops at the sign-in page').toBeNull();
    expect(stop.page.status, stop.page.text.slice(0, 300)).toBe(200);
    return stop.page;
  } finally {
    await browser.dispose();
  }
}

/** The page's `kn-theme` style element (spec p5/02 C8), or ''. */
function themeStyle(page: Page): string {
  return page.text.match(/<style\b[^>]*\bid\s*=\s*["']kn-theme["'][^>]*>([^<]*)<\/style>/i)?.[1] ?? '';
}

function heading(page: Page): string {
  return page.text.match(/<h1\b[^>]*>([^<]*)<\/h1>/i)?.[1]?.trim() ?? '';
}

/** A person with a root assignment (Standard User) and one at `nodeId` (OTHER_PROFILE). */
async function personAt(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  nodeId: string,
): Promise<{ person: Awaited<ReturnType<typeof newPerson>>; atRoot: string; atNode: string }> {
  const person = await newPerson(playwright, request, 'Standard User');
  const [rootRow] = await assignmentsOf(request, person.id);
  const atNode = await assign(request, person.id, nodeId, await profileIdOf(request, OTHER_PROFILE));
  return { person, atRoot: rootRow.id, atNode };
}

test.describe('P9.08 branding by node', forSlice('p9/08'), () => {
  test.skip(issuer === null || oidcClient === null, SIGN_IN_WAIT);

  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
  });

  test("the sign-in page wears the node's brand", async ({ playwright, request }) => {
    // R14, R15 (b), R16: a customer inherits its reseller's theme and brand name; no hint, the tenant's page
    const tree = await buildTree(request, 'br1');
    const themeName = `p908-br1-${RUN}`;
    const theme = await createTheme(request, themeName, NODE_PRIMARY);
    const brand = `Brand br1 ${RUN}`;
    const values: string[] = [];
    try {
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerA, brand));
      await effectiveAt(request, BRAND_NAME, tree.customerA, (seen) => fromNode(seen, tree.resellerA));
      const branded = await signInPage(playwright, request, { kn_org_node: tree.customerA });
      expect(branded.title ?? '', 'the title is the brand name').toContain(brand);
      expect(themeStyle(branded), "the node's theme colors").toContain(NODE_PRIMARY);
      const plain = await signInPage(playwright, request, {});
      expect(plain.title ?? '', 'no hint: the tenant page').not.toContain(brand);
      expect(themeStyle(plain)).not.toContain(NODE_PRIMARY);
      const sibling = await signInPage(playwright, request, { kn_org_node: tree.resellerB });
      expect(sibling.title ?? '', "a sibling never wears A's brand").not.toContain(brand);
    } finally {
      await dropValues(request, values);
      await dropTheme(request, theme);
      await tearDownTree(request, tree);
    }
  });

  test("an unknown or foreign node shows the tenant's page", async ({ playwright, request }) => {
    // R14, R15, R22, C11: an id that names no node of tenant A, or a malformed one, is the root, never an error
    const tenantPage = await signInPage(playwright, request, {});
    for (const hint of [randomUUID(), 'not-a-uuid', '']) {
      const page = await signInPage(playwright, request, { kn_org_node: hint });
      expect(page.title, `hint ${JSON.stringify(hint)}`).toBe(tenantPage.title);
      expect(themeStyle(page)).toBe(themeStyle(tenantPage));
    }
    const other = tenantB;
    if (other === null) {
      return;
    }
    const types = shapeTypes('br2');
    await createShapeTypes(request, other, types);
    const rootB = await ownTenantId(request, other);
    const resellerB = await createNode(request, other, `reseller br2 ${RUN}`, types.reseller, rootB);
    const values: string[] = [];
    try {
      const written = await postNodeValue(request, other, BRAND_NAME, resellerB, `Foreign ${RUN}`);
      expect(written.status, JSON.stringify(written.body)).toBe(201);
      values.push(String((written.body.data as { id: string }).id));
      const page = await signInPage(playwright, request, { kn_org_node: resellerB });
      expect(page.title ?? '', "tenant B's node never brands tenant A's page").not.toContain(`Foreign ${RUN}`);
    } finally {
      for (const id of values) {
        await call(request, other, 'DELETE', `/api/admin/setting-values/${id}`);
      }
      await cleanUp(request, other, [resellerB], shapeTypeNames(types));
    }
  });

  test('the picker keeps the request\'s node', async ({ playwright, request }) => {
    // R15 (b): every page of the authorization request is branded by its kn_org_node
    const tree = await buildTree(request, 'br3');
    const themeName = `p908-br3-${RUN}`;
    const theme = await createTheme(request, themeName, NODE_PRIMARY);
    const values: string[] = [];
    const { person } = await personAt(playwright, request, tree.customerA);
    const browser = await Browser.open(playwright);
    try {
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      await effectiveAt(request, THEME, tree.customerA, (seen) => fromNode(seen, tree.resellerA));
      const { stop } = await signIn(browser, signInClient(), person, { prompt: 'select_account', kn_org_node: tree.customerA });
      expect(pickerOf(stop.page), 'the picker').not.toBeNull();
      expect(themeStyle(stop.page), "the picker wears the request's node").toContain(NODE_PRIMARY);
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
      await dropValues(request, values);
      await dropTheme(request, theme);
      await tearDownTree(request, tree);
    }
  });

  test("the node's hint picks no assignment", async ({ playwright, request }) => {
    // R16: a person whose only live assignment is the root signs in with a customer's hint: bound at the root
    const tree = await buildTree(request, 'br4');
    const person = await newPerson(playwright, request, OTHER_PROFILE);
    const browser = await Browser.open(playwright);
    try {
      const { stop, flow } = await signIn(browser, signInClient(), person, { kn_org_node: tree.customerA });
      expect(stop.callback, `no picker for one live assignment: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
      const claims = claimsOf((await redeem(request, stop, flow)).accessToken);
      expect(claims.org_node, 'bound at the root, whatever the hint').toBe(tree.root);
      expect(JSON.stringify(claims), 'the hint never reaches the token').not.toContain(tree.customerA);
    } finally {
      await browser.dispose();
      await retire(request, [person.id]);
      await tearDownTree(request, tree);
    }
  });

  test("a caller bound at a node loads its node's values", async ({ playwright, request }) => {
    // R10, R23: /api/me/settings at customer A shows reseller A's value, never reseller B's; the root binding shows neither
    const tree = await buildTree(request, 'br5');
    const values: string[] = [];
    const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA);
    try {
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerA, `A br5 ${RUN}`));
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerB, `B br5 ${RUN}`));
      await effectiveAt(request, BRAND_NAME, tree.customerA, (seen) => fromNode(seen, tree.resellerA));
      const atCustomer = (await mySettings(request, asBearer(await tokenAt(playwright, request, person, atNode)), [BRAND_NAME])).get(BRAND_NAME);
      expect(atCustomer?.value).toBe(`A br5 ${RUN}`);
      expect(atCustomer?.source).toEqual({ scope: ORG_NODE_SCOPE, scopeId: tree.resellerA });
      const fromRoot = (await mySettings(request, asBearer(await tokenAt(playwright, request, person, atRoot)), [BRAND_NAME])).get(BRAND_NAME);
      expect(fromRoot?.source.scope, 'a root binding resolves no node value').not.toBe(ORG_NODE_SCOPE);
      expect([`A br5 ${RUN}`, `B br5 ${RUN}`]).not.toContain(fromRoot?.value);
    } finally {
      await retire(request, [person.id]);
      await dropValues(request, values);
      await tearDownTree(request, tree);
    }
  });

  test("the manifest's theme and home are the node's", async ({ playwright, request }) => {
    // R10, R12: a caller bound under reseller A gets A's theme and home route; the root binding does not
    const tree = await buildTree(request, 'br6');
    const themeName = `p908-br6-${RUN}`;
    const theme = await createTheme(request, themeName, NODE_PRIMARY);
    const values: string[] = [];
    const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA);
    try {
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      values.push(await setNodeValue(request, HOME_ROUTE, tree.resellerA, HOME));
      await effectiveAt(request, HOME_ROUTE, tree.customerA, (seen) => fromNode(seen, tree.resellerA));
      const atCustomer = await manifestOf(request, asBearer(await tokenAt(playwright, request, person, atNode)));
      expect(atCustomer.theme, "the node's theme").toBe(themeName);
      expect(atCustomer.home, "the node's home route").toBe(HOME);
      const fromRoot = await manifestOf(request, asBearer(await tokenAt(playwright, request, person, atRoot)));
      expect(fromRoot.theme).not.toBe(themeName);
      // Today's rule for an INTERNAL user is `core.app` (spec p5/10 C15), unless the tenant set a home.
      expect(fromRoot.home).not.toBe(HOME);
    } finally {
      await retire(request, [person.id]);
      await dropValues(request, values);
      await dropTheme(request, theme);
      await tearDownTree(request, tree);
    }
  });

  test("a node's message set overrides the base copy", async ({ playwright, request }) => {
    // R11, R14: the set reaches the shell's catalog at the node and kn-identity's page for the node; elsewhere the base
    const tree = await buildTree(request, 'br7');
    const set = `p908-br7-${RUN}`;
    const appKey = `tenant.acceptance.p908${RUN}`;
    const messages: string[] = [];
    const values: string[] = [];
    const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA);
    try {
      messages.push(await createSetMessage(request, set, appKey, 'app', `Set copy ${RUN}`));
      messages.push(await createSetMessage(request, set, HEADING_KEY, 'identity', `Welcome br7 ${RUN}`));
      values.push(await setNodeValue(request, MESSAGE_SET, tree.resellerA, set));
      await effectiveAt(request, MESSAGE_SET, tree.customerA, (seen) => fromNode(seen, tree.resellerA));
      const atCustomer = await messagesOf(request, asBearer(await tokenAt(playwright, request, person, atNode)));
      expect(atCustomer[appKey], "the node's set").toBe(`Set copy ${RUN}`);
      const fromRoot = await messagesOf(request, asBearer(await tokenAt(playwright, request, person, atRoot)));
      expect(fromRoot[appKey], 'no set at the root: the key has no base row').toBeUndefined();
      expect(heading(await signInPage(playwright, request, { kn_org_node: tree.customerA })), "the identity page's set copy").toBe(`Welcome br7 ${RUN}`);
      expect(heading(await signInPage(playwright, request, {}))).not.toBe(`Welcome br7 ${RUN}`);
    } finally {
      await retire(request, [person.id]);
      await dropValues(request, values);
      await dropMessages(request, messages);
      await tearDownTree(request, tree);
    }
  });
});
