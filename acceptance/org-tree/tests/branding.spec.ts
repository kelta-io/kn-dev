/**
 * P9.08 — branding by node: what a caller bound at a node loads, and kn-identity's pages branded
 * by `kn_org_node` (spec: kn-dev/specs/p9/08-node-settings-and-branding.md → Signed-in callers,
 * Identity pages: R10–R12, R14–R16, R23, C11). Kelta Next suite, black-box.
 * Environment: support/org-tree.ts and support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID and
 * OIDC_REDIRECT_URI open every case; TENANT_B_BASE_URL and TENANT_B_TOKEN the foreign-node part).
 * Mail (R17–R21) has no black-box case: kn-identity's, kn-core's and kn-notify's DB tests cover it
 * (spec §6).
 */
import { expectNoCode } from '../../support/no-code';
import { randomUUID } from 'node:crypto';

import { test, expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import {
  admin,
  call,
  checkHeadroom,
  cleanUp,
  createNode,
  createShapeTypes,
  ownRootNodeId,
  RUN,
  shapeTypeNames,
  shapeTypes,
  tenantB,
  until,
  type Shape,
} from '../support/org-tree';
import {
  ADMIN_PROFILE,
  BRAND_NAME,
  createSetMessage,
  createTheme,
  dropMessages,
  dropTheme,
  dropValues,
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
  valuesAt,
} from '../support/branding';
import {
  asBearer,
  assign,
  assignmentsOf,
  authorizeUrl,
  Browser,
  claimId,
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
  type Person,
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
  const root = await ownRootNodeId(request, admin);
  const resellerA = await createNode(request, admin, `reseller ${tag}a ${RUN}`, types.reseller, root);
  const customerA = await createNode(request, admin, `customer ${tag}a ${RUN}`, types.customer, resellerA);
  const resellerB = await createNode(request, admin, `reseller ${tag}b ${RUN}`, types.reseller, root);
  return { types, root, resellerA, customerA, resellerB };
}

async function tearDownTree(request: APIRequestContext, tree: Tree): Promise<void> {
  await cleanUp(request, admin, [tree.customerA, tree.resellerA, tree.resellerB], shapeTypeNames(tree.types));
}

/** The sign-in page of a fresh authorization request with `extra` parameters, unauthenticated. */
async function oneSignInPage(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, extra: Record<string, string>): Promise<Page> {
  const browser = await Browser.open(playwright);
  try {
    const { url } = await authorizeUrl(request, signInClient(), extra);
    const stop = await follow(browser, url, signInClient(), null);
    expectNoCode(stop.callback, 'an unauthenticated request stops at the sign-in page');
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

/**
 * The sign-in page, read until `accept` holds or SETTLE_MS passes (spec §9 S10): the write that
 * branded the node may not have reached the core replica that answers kn-identity yet.
 */
async function signInPage(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  extra: Record<string, string>,
  accept: (page: Page) => boolean = () => true,
): Promise<Page> {
  return until(() => oneSignInPage(playwright, request, extra), accept);
}

function heading(page: Page): string {
  return page.text.match(/<h1\b[^>]*>([^<]*)<\/h1>/i)?.[1]?.trim() ?? '';
}

/**
 * A person with a root assignment (Standard User) and one at `nodeId` (`profile`). The user's id
 * goes into `owned` as soon as it exists, so the case's `finally` retires it even if a later step
 * fails (spec §9 N13).
 */
async function personAt(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  nodeId: string,
  owned: string[],
  profile = OTHER_PROFILE,
): Promise<{ person: Person; atRoot: string; atNode: string }> {
  const person = await newPerson(playwright, request, 'Standard User');
  owned.push(person.id);
  const [rootRow] = await assignmentsOf(request, person.id);
  const atNode = await assign(request, person.id, nodeId, await profileIdOf(request, profile));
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
    const brand = `Brand br1 ${RUN}`;
    const values: string[] = [];
    let theme: string | null = null;
    try {
      theme = await createTheme(request, themeName, NODE_PRIMARY);
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerA, brand));
      const branded = await signInPage(playwright, request, { kn_org_node: tree.customerA }, (page) => (page.title ?? '').includes(brand));
      expect(branded.title ?? '', 'the title is the brand name').toContain(brand);
      expect(themeStyle(branded), "the node's theme colors").toContain(NODE_PRIMARY);
      const plain = await signInPage(playwright, request, {});
      expect(plain.title ?? '', 'no hint: the tenant page').not.toContain(brand);
      expect(themeStyle(plain)).not.toContain(NODE_PRIMARY);
      const sibling = await signInPage(playwright, request, { kn_org_node: tree.resellerB });
      expect(sibling.title ?? '', "a sibling never wears A's brand").not.toContain(brand);
    } finally {
      await dropValues(request, values);
      if (theme !== null) {
        await dropTheme(request, theme);
      }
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
    const values: string[] = [];
    let resellerB: string | null = null;
    try {
      await createShapeTypes(request, other, types);
      const rootB = await ownRootNodeId(request, other);
      resellerB = await createNode(request, other, `reseller br2 ${RUN}`, types.reseller, rootB);
      const written = await postNodeValue(request, other, BRAND_NAME, resellerB, `Foreign ${RUN}`);
      expect(written.status, JSON.stringify(written.body)).toBe(201);
      values.push(String((written.body.data as { id: string }).id));
      const page = await signInPage(playwright, request, { kn_org_node: resellerB });
      expect(page.title ?? '', "tenant B's node never brands tenant A's page").not.toContain(`Foreign ${RUN}`);
    } finally {
      for (const id of values) {
        await call(request, other, 'DELETE', `/api/admin/setting-values/${id}`);
      }
      await cleanUp(request, other, resellerB === null ? [] : [resellerB], shapeTypeNames(types));
    }
  });

  test("the picker keeps the request's node", async ({ playwright, request }) => {
    // R15 (b): every page of the authorization request is branded by its kn_org_node
    const tree = await buildTree(request, 'br3');
    const themeName = `p908-br3-${RUN}`;
    const values: string[] = [];
    const people: string[] = [];
    let theme: string | null = null;
    const browser = await Browser.open(playwright);
    try {
      theme = await createTheme(request, themeName, NODE_PRIMARY);
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      const { person } = await personAt(playwright, request, tree.customerA, people);
      await signInPage(playwright, request, { kn_org_node: tree.customerA }, (page) => themeStyle(page).includes(NODE_PRIMARY));
      const { stop } = await signIn(browser, signInClient(), person, { prompt: 'select_account', kn_org_node: tree.customerA });
      expect(pickerOf(stop.page), 'the picker').not.toBeNull();
      expect(themeStyle(stop.page), "the picker wears the request's node").toContain(NODE_PRIMARY);
    } finally {
      await browser.dispose();
      await retire(request, people);
      await dropValues(request, values);
      if (theme !== null) {
        await dropTheme(request, theme);
      }
      await tearDownTree(request, tree);
    }
  });

  test("the node's hint picks no assignment", async ({ playwright, request }) => {
    // R16, §9 S8: a person at the root and at customer A, last used at the root, signs in with A's hint: bound at the root
    const tree = await buildTree(request, 'br4');
    const people: string[] = [];
    const browser = await Browser.open(playwright);
    try {
      const { person, atRoot } = await personAt(playwright, request, tree.customerA, people);
      // Bind once at the root, so the root assignment is the one used last (p9/02 R11 (b), R16).
      await tokenAt(playwright, request, person, atRoot);
      const { stop, flow } = await signIn(browser, signInClient(), person, { kn_org_node: tree.customerA });
      expect(stop.callback, `the last used assignment, no picker: ${stop.page.text.slice(0, 300)}`).not.toBeNull();
      const claims = claimsOf((await redeem(request, stop, flow)).accessToken);
      expect(claims.org_assignment, 'bound at the last used assignment, whatever the hint').toBe(claimId(atRoot));
      expect(claims.org_node).toBe(claimId(tree.root));
      expect(JSON.stringify(claims), 'the hint never reaches the token').not.toContain(tree.customerA);
    } finally {
      await browser.dispose();
      await retire(request, people);
      await tearDownTree(request, tree);
    }
  });

  test('an administrator bound at a node writes no value above it', async ({ playwright, request }) => {
    // R6, §9 S9, as p9/07 R29 changed it: a System Administrator assignment at customer A may brand
    // customer A (node-admin.spec.ts), but its reseller and the tenant scope are refused; no row is written
    const tree = await buildTree(request, 'br8');
    const people: string[] = [];
    try {
      const { person, atNode } = await personAt(playwright, request, tree.customerA, people, ADMIN_PROFILE);
      const nodeAdmin = asBearer(await tokenAt(playwright, request, person, atNode), 'administrator bound at customer A');
      const above = await postNodeValue(request, nodeAdmin, BRAND_NAME, tree.resellerA, `Above ${RUN}`);
      expect(above.status, JSON.stringify(above.body)).toBe(400);
      const tenant = await postNodeValue(request, nodeAdmin, BRAND_NAME, null, `Tenant ${RUN}`, 'tenant');
      expect(tenant.status, JSON.stringify(tenant.body)).toBe(403);
      expect(await valuesAt(request, tree.resellerA), 'nothing was written').toEqual([]);
    } finally {
      await retire(request, people);
      await tearDownTree(request, tree);
    }
  });

  test("a caller bound at a node loads its node's values", async ({ playwright, request }) => {
    // R10, R23, §9 S4: /api/me/settings at customer A shows reseller A's value, never B's, with no ancestor id
    const tree = await buildTree(request, 'br5');
    const values: string[] = [];
    const people: string[] = [];
    try {
      const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA, people);
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerA, `A br5 ${RUN}`));
      values.push(await setNodeValue(request, BRAND_NAME, tree.resellerB, `B br5 ${RUN}`));
      const atCustomer = asBearer(await tokenAt(playwright, request, person, atNode));
      const fromCustomer = (
        await until(
          () => mySettings(request, atCustomer, [BRAND_NAME]),
          (seen) => seen.get(BRAND_NAME)?.value === `A br5 ${RUN}`,
        )
      ).get(BRAND_NAME);
      expect(fromCustomer?.value).toBe(`A br5 ${RUN}`);
      expect(fromCustomer?.source.scope).toBe(ORG_NODE_SCOPE);
      expect(fromCustomer?.source.scopeId, "a caller never learns its ancestor's id").toBeUndefined();
      const fromRoot = (await mySettings(request, asBearer(await tokenAt(playwright, request, person, atRoot)), [BRAND_NAME])).get(BRAND_NAME);
      expect(fromRoot?.source.scope, 'a root binding resolves no node value').not.toBe(ORG_NODE_SCOPE);
      expect([`A br5 ${RUN}`, `B br5 ${RUN}`]).not.toContain(fromRoot?.value);
    } finally {
      await retire(request, people);
      await dropValues(request, values);
      await tearDownTree(request, tree);
    }
  });

  test("the manifest's theme and home are the node's", async ({ playwright, request }) => {
    // R10, R12: a caller bound under reseller A gets A's theme and home route; the root binding does not
    const tree = await buildTree(request, 'br6');
    const themeName = `p908-br6-${RUN}`;
    const values: string[] = [];
    const people: string[] = [];
    let theme: string | null = null;
    try {
      theme = await createTheme(request, themeName, NODE_PRIMARY);
      const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA, people);
      values.push(await setNodeValue(request, THEME, tree.resellerA, themeName));
      values.push(await setNodeValue(request, HOME_ROUTE, tree.resellerA, HOME));
      const atCustomer = asBearer(await tokenAt(playwright, request, person, atNode));
      const fromCustomer = await until(
        () => manifestOf(request, atCustomer),
        (seen) => seen.theme === themeName && seen.home === HOME,
      );
      expect(fromCustomer.theme, "the node's theme").toBe(themeName);
      expect(fromCustomer.home, "the node's home route").toBe(HOME);
      const fromRoot = await manifestOf(request, asBearer(await tokenAt(playwright, request, person, atRoot)));
      expect(fromRoot.theme).not.toBe(themeName);
      // Today's rule for an INTERNAL user is `core.app` (spec p5/10 C15), unless the tenant set a home.
      expect(fromRoot.home).not.toBe(HOME);
    } finally {
      await retire(request, people);
      await dropValues(request, values);
      if (theme !== null) {
        await dropTheme(request, theme);
      }
      await tearDownTree(request, tree);
    }
  });

  test("a node's message set overrides the base copy", async ({ playwright, request }) => {
    // R11, R14: the set reaches the shell's catalog at the node and kn-identity's page for the node; elsewhere the base
    const tree = await buildTree(request, 'br7');
    const set = `p908-br7-${RUN}`;
    const appKey = `tenant.acceptance.p908${RUN}`;
    const welcome = `Welcome br7 ${RUN}`;
    const messages: string[] = [];
    const values: string[] = [];
    const people: string[] = [];
    try {
      const { person, atRoot, atNode } = await personAt(playwright, request, tree.customerA, people);
      messages.push(await createSetMessage(request, set, appKey, 'app', `Set copy ${RUN}`));
      messages.push(await createSetMessage(request, set, HEADING_KEY, 'identity', welcome));
      values.push(await setNodeValue(request, MESSAGE_SET, tree.resellerA, set));
      const atCustomer = asBearer(await tokenAt(playwright, request, person, atNode));
      const fromCustomer = await until(
        () => messagesOf(request, atCustomer),
        (seen) => seen[appKey] === `Set copy ${RUN}`,
      );
      expect(fromCustomer[appKey], "the node's set").toBe(`Set copy ${RUN}`);
      const fromRoot = await messagesOf(request, asBearer(await tokenAt(playwright, request, person, atRoot)));
      expect(fromRoot[appKey], 'no set at the root: the key has no base row').toBeUndefined();
      const page = await signInPage(playwright, request, { kn_org_node: tree.customerA }, (seen) => heading(seen) === welcome);
      expect(heading(page), "the identity page's set copy").toBe(welcome);
      expect(heading(await signInPage(playwright, request, {}))).not.toBe(welcome);
    } finally {
      await retire(request, people);
      await dropValues(request, values);
      await dropMessages(request, messages);
      await tearDownTree(request, tree);
    }
  });
});
