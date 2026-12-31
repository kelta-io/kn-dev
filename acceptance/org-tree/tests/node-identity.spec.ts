/**
 * P9.09 — customer-brought identity at sign-in: providers bound to a node, the domain rule, JIT
 * into a node, home-realm discovery, and sign-in policy per node (spec:
 * kn-dev/specs/p9/09-customer-identity.md → Providers bound to a node, Home-realm discovery,
 * Sign-in policy per node: R12, R14–R16, R18, R20–R24, R26–R29). Kelta Next suite, black-box.
 *
 * Environment: support/org-tree.ts, support/sign-in.ts (OIDC_ISSUER, OIDC_CLIENT_ID,
 * OIDC_REDIRECT_URI; OIDC_SWITCH_* for the switch) and support/node-identity.ts (Keycloak and
 * DNS_STAND_IN_URL). A case that needs what is unset skips with the reason.
 *
 * The world of a federation case: root → reseller → customer (→ department), and a sibling
 * customer; a Keycloak realm; a provider and its `oidc` method bound to the customer; and the
 * email domain `<tag>-<run>.mail.example.test` ACTIVE at the customer, discovering that method.
 */
import { expectNoCode } from '../../support/no-code';
import { randomInt } from 'node:crypto';

import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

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
  ownRootNodeId,
  resourceOf,
  RUN,
  shapeTypeNames,
  shapeTypes,
} from '../support/org-tree';
import { clearProofs } from '../support/domains';
import { createProfile, grantSystem, usersWithEmail } from '../support/node-admin';
import {
  addEmailDomain,
  ALLOWED_METHODS,
  callbackPattern,
  changePassword,
  createRow,
  dropEmailDomains,
  dropNodePolicies,
  dropRow,
  emailAt,
  hasId,
  homeRealmForm,
  issuerOrigin,
  Keycloak,
  keycloak,
  MIN_LENGTH,
  NODE_MFA,
  needsKeycloakAndDns,
  checkEmailDomainHeadroom,
  otherLink,
  KEYCLOAK_WAIT,
  nodeProvider,
  nodeRelationship,
  offers,
  passwordMethodName,
  personWithEmail,
  postEmailDomain,
  postNodePolicy,
  rowDisabled,
  setNodePolicy,
  settle,
  testDomain,
  Undo,
  unique,
  usernameValue,
  verifyEmailDomain,
  type IdpUser,
  type NodeProvider,
  type Realm,
} from '../support/node-identity';
import {
  assign,
  assignmentsOf,
  authorizeUrl,
  Browser,
  choose,
  claimId,
  claimsOf,
  follow,
  formWith,
  issuer,
  oidcClient,
  pickerOf,
  profileIdOf,
  redeem,
  relatedId,
  retire,
  SIGN_IN_WAIT,
  signIn,
  switchClient,
  switchTo,
  SWITCH_WAIT,
  type Flow,
  type Form,
  type OidcClient,
  type Page,
  type Person,
  type Stop,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

const MEMBER_PROFILE = 'Standard User';
const SIGN_IN_FAILURE = 'Invalid email or password. Please try again.';

type Playwright = PlaywrightWorkerArgs['playwright'];

function client(): OidcClient {
  return oidcClient as OidcClient;
}

function needsSignIn(): void {
  test.skip(oidcClient === null || issuer === null, SIGN_IN_WAIT);
}

// ---------------------------------------------------------------------------------------------
// The world.
// ---------------------------------------------------------------------------------------------

interface Nodes {
  readonly types: ReturnType<typeof shapeTypes>;
  readonly root: string;
  readonly reseller: string;
  readonly customer: string;
  readonly department: string;
  readonly sibling: string;
}

async function buildNodes(request: APIRequestContext, tag: string): Promise<Nodes> {
  const types = shapeTypes(tag);
  await createShapeTypes(request, admin, types);
  const root = await ownRootNodeId(request, admin);
  const reseller = await createNode(request, admin, `reseller ${tag} ${RUN}`, types.reseller, root);
  const customer = await createNode(request, admin, `customer ${tag} ${RUN}`, types.customer, reseller);
  const department = await createNode(request, admin, `department ${tag} ${RUN}`, types.department, customer);
  const sibling = await createNode(request, admin, `sibling ${tag} ${RUN}`, types.customer, reseller);
  return { types, root, reseller, customer, department, sibling };
}

async function dropNodes(request: APIRequestContext, nodes: Nodes): Promise<void> {
  await cleanUp(request, admin, [nodes.department, nodes.customer, nodes.sibling, nodes.reseller], shapeTypeNames(nodes.types));
}

interface World extends Nodes {
  readonly kc: Keycloak;
  readonly realm: Realm;
  readonly provider: NodeProvider;
  /** The email domain ACTIVE at the customer, discovering the provider's method. */
  readonly domain: string;
  readonly undo: Undo;
  readonly emailDomains: string[];
  readonly proofs: string[];
  readonly users: string[];
}

/**
 * Nodes, a realm, a provider and method bound to `providerNode` (the customer by default), and an
 * ACTIVE email domain at the customer naming the method.
 */
async function buildWorld(
  playwright: Playwright,
  request: APIRequestContext,
  tag: string,
  providerAttributes: Record<string, unknown> = {},
  providerAt: (nodes: Nodes) => string = (nodes) => nodes.customer,
): Promise<World> {
  const nodes = await buildNodes(request, tag);
  const kc = await Keycloak.open(playwright);
  const undo = new Undo();
  const emailDomains: string[] = [];
  const proofs: string[] = [];
  const realm = await kc.realm(callbackPattern(issuer as string));
  undo.add(() => kc.dropRealm(realm));
  const provider = await nodeProvider(request, undo, realm, providerAt(nodes), providerAttributes);
  const domain = testDomain(tag);
  await verifyEmailDomain(request, domain, nodes.customer, emailDomains, proofs, provider.method);
  return { ...nodes, kc, realm, provider, domain, undo, emailDomains, proofs, users: [] };
}

async function dropWorld(request: APIRequestContext, world: World | null): Promise<void> {
  if (world === null) {
    return;
  }
  await dropEmailDomains(request, world.emailDomains);
  await retire(request, world.users);
  await world.undo.run();
  await dropNodes(request, world);
  await clearProofs(world.proofs);
  await world.kc.dispose();
}

/** A Kelta person at `email` (root assignment only with `rootProfile`) and a Keycloak user with the same email. */
async function twin(
  playwright: Playwright,
  request: APIRequestContext,
  world: World,
  email: string,
  rootProfile: string | null,
): Promise<{ person: Person; idp: IdpUser }> {
  const person = await personWithEmail(playwright, request, email, rootProfile);
  world.users.push(person.id);
  return { person, idp: await world.kc.user(world.realm, email) };
}

// ---------------------------------------------------------------------------------------------
// The flows.
// ---------------------------------------------------------------------------------------------

/** The sign-in page of a fresh authorization request; `node` is the `kn_org_node` hint (08 R15). */
async function openPage(browser: Browser, node: string | null, extra: Record<string, string> = {}) {
  const hint: Record<string, string> = node === null ? {} : { kn_org_node: node };
  const { stop, flow } = await signIn(browser, client(), null, { ...hint, ...extra });
  expectNoCode(stop.callback, 'a fresh browser stops on the sign-in page');
  return { page: stop.page, flow };
}

/** Completes a start whose answer redirects to Keycloak: signs `user` in there and follows Kelta's callback. */
async function atProvider(browser: Browser, world: World, started: Page, user: IdpUser, c: OidcClient = client()): Promise<Stop> {
  expect(started.location, `the start redirects to the provider: ${started.status} ${started.text.slice(0, 200)}`).not.toBeNull();
  expect((started.location as string).startsWith(world.realm.issuer), started.location as string).toBe(true);
  const callback = await world.kc.signIn(started.location as string, user);
  return follow(browser, callback, c, null);
}

/**
 * A federated sign-in through the world's method, started by `idp_hint` (p5/06 R6): the
 * `kn_org_node` hint never puts a node-bound button on the page (spec R20).
 */
async function federate(
  browser: Browser,
  world: World,
  user: IdpUser,
  c: OidcClient = client(),
  extra: Record<string, string> = {},
): Promise<{ stop: Stop; flow: Flow }> {
  const { url, flow } = await authorizeUrl(browser.request, c, { idp_hint: world.provider.method, ...extra });
  const started = await settle(browser, await browser.get(url), issuerOrigin() as string);
  return { stop: await atProvider(browser, world, started, user, c), flow };
}

async function assignmentAt(request: APIRequestContext, userId: string, nodeId: string): Promise<string> {
  const row = (await assignmentsOf(request, userId)).find((a) => relatedId(a, 'orgNode') === nodeId);
  expect(row, `an assignment of ${userId} at ${nodeId}`).toBeDefined();
  return (row as { id: string }).id;
}

async function dropProfiles(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of [...ids].reverse()) {
    const result = await call(request, admin, 'DELETE', `/api/profiles/${encodeURIComponent(id)}`);
    expect([204, 404], `clean up profile ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

/** A member profile, a profile above it, and a ceiling that lists only the member (07 R6). */
async function ceilingProfiles(request: APIRequestContext, tag: string): Promise<{ member: string; over: string; ceiling: string; ids: string[] }> {
  const member = `Acc p909 member ${tag} ${RUN}`;
  const over = `Acc p909 over ${tag} ${RUN}`;
  const ceiling = `Acc p909 ceiling ${tag} ${RUN}`;
  const ids: string[] = [];
  ids.push(await createProfile(request, member));
  await grantSystem(request, ids[0], 'API_ACCESS');
  ids.push(await createProfile(request, over));
  await grantSystem(request, ids[1], 'API_ACCESS');
  await grantSystem(request, ids[1], 'MODIFY_ALL_DATA');
  ids.push(await createProfile(request, ceiling, { assignableProfiles: [member] }));
  await grantSystem(request, ids[2], 'API_ACCESS');
  return { member, over, ceiling, ids };
}

// ---------------------------------------------------------------------------------------------
// The cases.
// ---------------------------------------------------------------------------------------------

test.describe('P9.09 customer-brought identity', forSlice('p9/09'), () => {
  test.beforeAll(async ({ request }) => {
    await checkHeadroom(request);
    await checkEmailDomainHeadroom(request);
  });

  test('a provider and its method are bound to one node', async ({ playwright, request }) => {
    // R12: never the root; a method names its provider's node; immutable; a bound node is kept (IN_USE)
    test.skip(keycloak.admin === null || keycloak.adminPassword === null, KEYCLOAK_WAIT);
    needsSignIn();
    const nodes = await buildNodes(request, 'n1');
    const kc = await Keycloak.open(playwright);
    const undo = new Undo();
    try {
      const realm = await kc.realm(callbackPattern(issuer as string));
      undo.add(() => kc.dropRealm(realm));
      const provider = await nodeProvider(request, undo, realm, nodes.customer);
      const atRoot = await call(request, admin, 'POST', '/api/oidc-providers', {
        data: {
          type: 'oidc-providers',
          attributes: { name: unique('acc-idp-root'), displayName: 'root', issuer: realm.issuer, clientId: realm.clientId, credential: provider.credential },
          relationships: nodeRelationship(nodes.root),
        },
      });
      if (atRoot.status === 201) {
        undo.add(() => dropRow(request, 'oidc-providers', resourceOf(atRoot).id));
      }
      expectError(atRoot, 400, 'orgNodeIsRoot', '/data/relationships/orgNodeId');
      for (const relationships of [nodeRelationship(nodes.sibling), {}]) {
        const method = await call(request, admin, 'POST', '/api/auth-methods', {
          data: {
            type: 'auth-methods',
            attributes: { name: unique('acc-sso-bad'), kind: 'oidc', provider: provider.name, position: 60, enabled: false, userTypes: ['INTERNAL'] },
            relationships,
          },
        });
        if (method.status === 201) {
          undo.add(() => dropRow(request, 'auth-methods', resourceOf(method).id));
        }
        expectError(method, 400, 'methodNodeMismatch', '/data/relationships/orgNodeId');
      }
      const moved = await call(request, admin, 'PATCH', `/api/oidc-providers/${provider.id}`, {
        data: { type: 'oidc-providers', id: provider.id, relationships: nodeRelationship(nodes.sibling) },
      });
      expectError(moved, 400, 'immutable', '/data/relationships/orgNodeId');
      const methodMoved = await call(request, admin, 'PATCH', `/api/auth-methods/${provider.methodId}`, {
        data: { type: 'auth-methods', id: provider.methodId, relationships: nodeRelationship(nodes.sibling) },
      });
      expectError(methodMoved, 400, 'immutable', '/data/relationships/orgNodeId');
      expectStatus(await deleteNode(request, admin, nodes.department), 204);
      const kept = expectError(await deleteNode(request, admin, nodes.customer), 409, 'IN_USE');
      // G2's dependants name a config item by its natural key (p2/08)
      expect(kept.meta?.dependants).toEqual(expect.arrayContaining([
        expect.objectContaining({ type: 'oidc-providers', key: provider.name }),
        expect.objectContaining({ type: 'auth-methods', key: provider.method }),
      ]));
    } finally {
      await undo.run();
      await dropNodes(request, nodes);
      await kc.dispose();
    }
  });

  test('provisioning on a node-bound provider needs a ceiling', async ({ request }) => {
    // R14: no ceiling → OIDC_PROVIDER_CEILING_REQUIRED; a profile above it → OIDC_PROVIDER_PROFILE_ABOVE_CEILING
    // (meta.reason); emailDomains on a node-bound provider and a ceiling on a tenant-wide one → notApplicable.
    // Refused before discovery.
    const nodes = await buildNodes(request, 'n2');
    const profiles = await ceilingProfiles(request, 'n2');
    const undo = new Undo();
    try {
      const credential = unique('acc-oidc');
      const credentialId = await createRow(request, 'credentials', {
        name: credential,
        credentialType: 'oidc-client',
        description: 'p9/09 acceptance',
        properties: { issuer: `https://idp-${RUN}.example.test/realms/n2`, clientId: 'kelta' },
        secret: { clientSecret: unique('secret') },
      });
      undo.add(() => dropRow(request, 'credentials', credentialId));
      const post = async (provisioning: Record<string, unknown>, node: string | null) => {
        const result = await call(request, admin, 'POST', '/api/oidc-providers', {
          data: {
            type: 'oidc-providers',
            attributes: {
              name: unique('acc-idp'),
              displayName: 'n2',
              issuer: `https://idp-${RUN}.example.test/realms/n2`,
              clientId: 'kelta',
              credential,
              linkRule: 'verified-email',
              emailTrust: 'claim',
              provisioning,
            },
            relationships: node === null ? {} : nodeRelationship(node),
          },
        });
        if (result.status === 201) {
          undo.add(() => dropRow(request, 'oidc-providers', resourceOf(result).id));
        }
        return result;
      };
      expectError(
        await post({ create: true, reapply: false, profile: { default: profiles.member } }, nodes.customer),
        400,
        'OIDC_PROVIDER_CEILING_REQUIRED',
        '/data/attributes/provisioning/ceiling',
      );
      const above = expectError(
        await post({ create: true, reapply: false, ceiling: profiles.ceiling, profile: { default: profiles.over } }, nodes.customer),
        400,
        'OIDC_PROVIDER_PROFILE_ABOVE_CEILING',
        '/data/attributes/provisioning/profile/default',
      );
      expect(above.meta?.reason).toBe('not-listed');
      expectError(
        await post(
          { create: true, reapply: false, ceiling: profiles.ceiling, emailDomains: [`n2-${RUN}.example.test`], profile: { default: profiles.member } },
          nodes.customer,
        ),
        400,
        'notApplicable',
        '/data/attributes/provisioning/emailDomains',
      );
      expectError(
        await post(
          { create: true, reapply: false, ceiling: profiles.ceiling, emailDomains: [`n2-${RUN}.example.test`], profile: { default: profiles.member } },
          null,
        ),
        400,
        'notApplicable',
        '/data/attributes/provisioning/ceiling',
      );
    } finally {
      await undo.run();
      await dropProfiles(request, profiles.ids);
      await dropNodes(request, nodes);
    }
  });

  test("a node-bound provider signs in a verified domain's person", async ({ playwright, request }) => {
    // R15, R18: the email's domain is ACTIVE at the provider's node; the grant binds the customer assignment
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    const browser = await Browser.open(playwright);
    try {
      world = await buildWorld(playwright, request, 'n3');
      const { person, idp } = await twin(playwright, request, world, emailAt(world.domain), null);
      const assignment = await assign(request, person.id, world.customer, await profileIdOf(request, MEMBER_PROFILE));
      const { stop, flow } = await federate(browser, world, idp);
      const claims = claimsOf((await redeem(request, stop, flow)).accessToken);
      expect(claims.org_assignment).toBe(claimId(assignment));
      expect(claims.org_node).toBe(claimId(world.customer));
    } finally {
      await browser.dispose();
      await dropWorld(request, world);
    }
  });

  test('a node-bound provider refuses an unverified domain', async ({ playwright, request }) => {
    // R15: a PENDING domain at the provider node, and a domain ACTIVE only at a sibling, both fail
    // on the generic failure page, with no code
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    try {
      world = await buildWorld(playwright, request, 'n4');
      const member = await profileIdOf(request, MEMBER_PROFILE);
      const pending = testDomain('n4p');
      await addEmailDomain(request, pending, world.customer, world.emailDomains);
      const siblings = testDomain('n4s');
      await verifyEmailDomain(request, siblings, world.sibling, world.emailDomains, world.proofs);
      for (const [domain, node] of [[pending, world.customer], [siblings, world.sibling]] as const) {
        const { person, idp } = await twin(playwright, request, world, emailAt(domain), null);
        await assign(request, person.id, node, member);
        const browser = await Browser.open(playwright);
        try {
          const { stop } = await federate(browser, world, idp);
          expectNoCode(stop.callback, `${domain}: no code`);
          expect(hasId(stop.page, 'federation-failed'), `${domain}: the generic failure page`).toBe(true);
        } finally {
          await browser.dispose();
        }
      }
    } finally {
      await dropWorld(request, world);
    }
  });

  test("JIT creates the user at the domain's node", async ({ playwright, request }) => {
    // R16: a provider at the reseller, the domain at the customer: one ACTIVE assignment at the
    // customer with the mapped profile, no root assignment
    needsKeycloakAndDns();
    needsSignIn();
    const profiles = await ceilingProfiles(request, 'n5');
    let world: World | null = null;
    let email: string | null = null;
    const browser = await Browser.open(playwright);
    try {
      world = await buildWorld(
        playwright,
        request,
        'n5',
        { provisioning: { create: true, reapply: false, ceiling: profiles.ceiling, profile: { default: profiles.member } } },
        (nodes) => nodes.reseller,
      );
      email = emailAt(world.domain);
      const idp = await world.kc.user(world.realm, email);
      const { stop, flow } = await federate(browser, world, idp);
      const users = await usersWithEmail(request, email);
      expect(users.length, 'one user was created').toBe(1);
      expect(relatedId(users[0], 'profileId'), 'no root assignment').toBeNull();
      const rows = await assignmentsOf(request, users[0].id);
      expect(rows.map((row) => relatedId(row, 'orgNode'))).toEqual([world.customer]);
      expect(relatedId(rows[0], 'profile')).toBe(profiles.ids[0]);
      expect(rows[0].attributes.status).toBe('ACTIVE');
      expect(claimsOf((await redeem(request, stop, flow)).accessToken).org_node).toBe(claimId(world.customer));
    } finally {
      await browser.dispose();
      if (world !== null && email !== null) {
        world.users.push(...(await usersWithEmail(request, email)).map((user) => user.id));
      }
      await dropWorld(request, world);
      await dropProfiles(request, profiles.ids);
    }
  });

  test('a node-bound method binds only within its node', async ({ playwright, request }) => {
    // R18, R26 (b): for the customer's provider the picker disables the root, reseller and sibling
    // rows; posting a disabled id gives no code; the customer row binds. R28: the disabled root row
    // links to another sign-in.
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    try {
      world = await buildWorld(playwright, request, 'n6');
      const member = await profileIdOf(request, MEMBER_PROFILE);
      const { person, idp } = await twin(playwright, request, world, emailAt(world.domain), MEMBER_PROFILE);
      const atCustomer = await assign(request, person.id, world.customer, member);
      const atReseller = await assign(request, person.id, world.reseller, member);
      const atSibling = await assign(request, person.id, world.sibling, member);
      const atRoot = await assignmentAt(request, person.id, world.root);
      const outside = [atRoot, atReseller, atSibling];
      const browser = await Browser.open(playwright);
      try {
        const { stop, flow } = await federate(browser, world, idp, client(), { prompt: 'select_account' });
        expect(pickerOf(stop.page), 'prompt=select_account shows the picker').not.toBeNull();
        for (const id of outside) {
          expect(rowDisabled(stop.page, id), `${id} lies outside the customer's subtree`).toBe(true);
        }
        expect(rowDisabled(stop.page, atCustomer), 'the customer row is not').toBe(false);
        expect(hasId(stop.page, `assignment-other-${claimId(atRoot)}`), 'the disabled row links to another sign-in (R28)').toBe(true);
        const picker = pickerOf(stop.page) as Form;
        const refused = await browser.postForm(picker.action, { ...picker.hidden, org_assignment: claimId(atRoot) });
        const location = refused.location ?? '';
        expect(location.includes('code='), `a disabled row's id gives no code: ${refused.status} ${location}`).toBe(false);
        const done = await choose(browser, stop.page, client(), atCustomer);
        expect(claimsOf((await redeem(request, done, flow)).accessToken).org_assignment).toBe(claimId(atCustomer));
      } finally {
        await browser.dispose();
      }
    } finally {
      await dropWorld(request, world);
    }
  });

  test('a node-bound grant does not switch out of its subtree', async ({ playwright, request }) => {
    // R18, R26 (b), R28: a grant the customer's provider authenticated, bound at the customer,
    // switches to the root or a sibling with 400 insufficient_user_authentication and spends nothing
    needsKeycloakAndDns();
    test.skip(switchClient === null || issuer === null, SWITCH_WAIT);
    let world: World | null = null;
    const browser = await Browser.open(playwright);
    try {
      world = await buildWorld(playwright, request, 'n6s');
      const member = await profileIdOf(request, MEMBER_PROFILE);
      const { person, idp } = await twin(playwright, request, world, emailAt(world.domain), MEMBER_PROFILE);
      const atCustomer = await assign(request, person.id, world.customer, member);
      const atSibling = await assign(request, person.id, world.sibling, member);
      const atRoot = await assignmentAt(request, person.id, world.root);
      const switching = switchClient as OidcClient;
      const { stop, flow } = await federate(browser, world, idp, switching, { prompt: 'select_account' });
      const done = await choose(browser, stop.page, switching, atCustomer);
      const tokens = await redeem(request, done, flow);
      expect(tokens.refreshToken, 'the switch client gets a refresh token').not.toBeNull();
      for (const target of [atRoot, atSibling]) {
        const refused = await switchTo(request, switching, tokens.refreshToken as string, target);
        expect(refused.status, JSON.stringify(refused.json)).toBe(400);
        expect(refused.json.error).toBe('insufficient_user_authentication');
      }
      const same = await switchTo(request, switching, tokens.refreshToken as string, atCustomer);
      expect(same.status, `the refused switches spent nothing: ${JSON.stringify(same.json)}`).toBe(200);
    } finally {
      await browser.dispose();
      await dropWorld(request, world);
    }
  });

  test('the page offers a node-bound method only at a trusted node', async ({ playwright, request }) => {
    // R20, C6: the root page and a page with the kn_org_node hint at the customer do not offer the
    // customer's method (the hint only brands, 08 R16); R28's other-method link for the customer
    // assignment does
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    const values: string[] = [];
    try {
      world = await buildWorld(playwright, request, 'n7');
      for (const node of [null, world.customer, world.department]) {
        const browser = await Browser.open(playwright);
        try {
          const { page } = await openPage(browser, node);
          expect(offers(page, world.provider.method), `with the hint ${node ?? 'absent'}`).toBe(false);
        } finally {
          await browser.dispose();
        }
      }
      await setNodePolicy(request, ALLOWED_METHODS, world.customer, [world.provider.method], values);
      const person = await personWithEmail(playwright, request, emailAt(`other-${RUN}.example.test`), MEMBER_PROFILE);
      world.users.push(person.id);
      const atCustomer = await assign(request, person.id, world.customer, await profileIdOf(request, MEMBER_PROFILE));
      const browser = await Browser.open(playwright);
      try {
        const { stop } = await signIn(browser, client(), person, { prompt: 'select_account' });
        expect(rowDisabled(stop.page, atCustomer), 'the password cannot bind the customer row').toBe(true);
        const link = otherLink(stop.page, atCustomer);
        expect(link, '#assignment-other-<id>').not.toBeNull();
        // the link sets the session aside and redirects to the sign-in page
        const { page } = await follow(browser, link as string, client(), null);
        expect(page.status, page.text.slice(0, 200)).toBe(200);
        expect(offers(page, world.provider.method), "the customer's node shows its method").toBe(true);
      } finally {
        await browser.dispose();
      }
    } finally {
      await dropNodePolicies(request, values);
      await dropWorld(request, world);
    }
  });

  test("the discovery form starts the domain's provider", async ({ playwright, request }) => {
    // R21: the root page has form#home-realm; an email at the domain starts its method with nothing
    // of the email sent; the sign-in completes
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    const browser = await Browser.open(playwright);
    try {
      world = await buildWorld(playwright, request, 'n8');
      const { person, idp } = await twin(playwright, request, world, emailAt(world.domain), null);
      await assign(request, person.id, world.customer, await profileIdOf(request, MEMBER_PROFILE));
      const { page, flow } = await openPage(browser, null);
      expect(offers(page, world.provider.method), 'the root page does not offer the button').toBe(false);
      const form = homeRealmForm(page);
      expect(form, 'form#home-realm').not.toBeNull();
      const started = await browser.postForm((form as Form).action, { ...(form as Form).hidden, email: person.email });
      expect(started.location ?? '', 'the email is not sent to the provider').not.toContain(encodeURIComponent(person.email));
      expect(started.location ?? '').not.toContain(person.email);
      const stop = await atProvider(browser, world, started, idp);
      expect(claimsOf((await redeem(request, stop, flow)).accessToken).org_node).toBe(claimId(world.customer));
    } finally {
      await browser.dispose();
      await dropWorld(request, world);
    }
  });

  test('an unknown domain shows the password form', async ({ playwright, request }) => {
    // R21: an unknown domain, a PENDING domain with a method and an email over 320 characters get the
    // same answer: 200, the notice, #username filled
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    try {
      world = await buildWorld(playwright, request, 'n9');
      const pending = testDomain('n9p');
      await addEmailDomain(request, pending, world.customer, world.emailDomains, world.provider.method);
      for (const email of [`someone@unknown-${RUN}.example.test`, emailAt(pending), `${'a'.repeat(310)}@${world.domain}`]) {
        const browser = await Browser.open(playwright);
        try {
          const { page } = await openPage(browser, null);
          const form = homeRealmForm(page);
          expect(form, 'form#home-realm').not.toBeNull();
          const answer = await browser.postForm((form as Form).action, { ...(form as Form).hidden, email });
          expect(answer.status, email).toBe(200);
          expect(answer.location, email).toBeNull();
          expect(hasId(answer, 'home-realm-none'), `${email}: the notice`).toBe(true);
          expect(usernameValue(answer), `${email}: #username is filled`).toBe(email);
          expect(formWith(answer, 'password'), `${email}: the password form`).not.toBeNull();
        } finally {
          await browser.dispose();
        }
      }
    } finally {
      await dropWorld(request, world);
    }
  });

  test('login_hint at a discovered domain skips the page', async ({ playwright, request }) => {
    // R22: the authorization request goes straight to the provider; a hint that discovers nothing
    // shows the page with #username filled
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    try {
      world = await buildWorld(playwright, request, 'n10');
      const email = emailAt(world.domain);
      const origin = issuerOrigin() as string;
      const browser = await Browser.open(playwright);
      try {
        const { url } = await authorizeUrl(request, client(), { login_hint: email });
        const page = await settle(browser, await browser.get(url), origin);
        expect(page.location, 'redirected off the issuer').not.toBeNull();
        expect((page.location as string).startsWith(world.realm.issuer), page.location as string).toBe(true);
      } finally {
        await browser.dispose();
      }
      const pending = testDomain('n10p');
      await addEmailDomain(request, pending, world.customer, world.emailDomains, world.provider.method);
      for (const hint of [`someone@unknown-${RUN}.example.test`, emailAt(pending)]) {
        const other = await Browser.open(playwright);
        try {
          const { url } = await authorizeUrl(request, client(), { login_hint: hint });
          const page = await settle(other, await other.get(url), origin);
          expect(page.location, `${hint}: the sign-in page`).toBeNull();
          expect(usernameValue(page)).toBe(hint);
        } finally {
          await other.dispose();
        }
      }
    } finally {
      await dropWorld(request, world);
    }
  });

  test('signInMethod may not name a method below the domain', async ({ playwright, request }) => {
    // R23, R5: the customer's method for a domain at the reseller is 400 signInMethodNotAbove, on an add
    // and on a move; at the department it is accepted, and the method it names cannot be deleted
    test.skip(keycloak.admin === null || keycloak.adminPassword === null, KEYCLOAK_WAIT);
    needsSignIn();
    const nodes = await buildNodes(request, 'n11');
    const kc = await Keycloak.open(playwright);
    const undo = new Undo();
    const owned: string[] = [];
    try {
      const realm = await kc.realm(callbackPattern(issuer as string));
      undo.add(() => kc.dropRealm(realm));
      const provider = await nodeProvider(request, undo, realm, nodes.customer);
      const above = await postEmailDomain(request, admin, testDomain('n11'), nodes.reseller, provider.method);
      if (above.status === 201) {
        owned.push(resourceOf(above).id);
      }
      expectError(above, 400, 'signInMethodNotAbove', '/data/attributes/signInMethod');
      const below = await addEmailDomain(request, testDomain('n11b'), nodes.department, owned, provider.method);
      const moved = await call(request, admin, 'PATCH', `/api/org-node-email-domains/${below.id}`, {
        data: { type: 'org-node-email-domains', id: below.id, attributes: {}, relationships: { orgNode: { data: { type: 'org-nodes', id: nodes.reseller } } } },
      });
      expectError(moved, 400, 'signInMethodNotAbove', '/data/relationships/orgNode');
      const inUse = expectError(await call(request, admin, 'DELETE', `/api/auth-methods/${provider.methodId}`), 409, 'IN_USE');
      expect(JSON.stringify(inUse.meta?.dependants)).toContain(below.id);
    } finally {
      await dropEmailDomains(request, owned);
      await undo.run();
      await dropNodes(request, nodes);
      await kc.dispose();
    }
  });

  test('allowed methods and MFA take only the org-node scope', async ({ request }) => {
    // R24: a tenant value of either is SCOPE_NOT_ALLOWED; a root node value is orgNodeIsRoot; a node
    // value of each, and of a password key, is stored
    const nodes = await buildNodes(request, 'n12');
    const values: string[] = [];
    try {
      const password = await passwordMethodName(request);
      for (const [key, value] of [[ALLOWED_METHODS, [password]], [NODE_MFA, true]] as const) {
        const tenant = await postNodePolicy(request, key, null, value, 'tenant');
        if (tenant.status === 201) {
          values.push(resourceOf(tenant).id);
        }
        expectError(tenant, 400, 'SCOPE_NOT_ALLOWED');
        const root = await postNodePolicy(request, key, nodes.root, value);
        if (root.status === 201) {
          values.push(resourceOf(root).id);
        }
        expectError(root, 400, 'orgNodeIsRoot', '/data/relationships/orgNodeId');
        await setNodePolicy(request, key, nodes.customer, value, values);
      }
      await setNodePolicy(request, MIN_LENGTH, nodes.customer, 20, values);
      const unknown = await postNodePolicy(request, ALLOWED_METHODS, nodes.sibling, [`no-such-method-${RUN}`]);
      if (unknown.status === 201) {
        values.push(resourceOf(unknown).id);
      }
      expect(unknown.status, JSON.stringify(unknown.body)).toBe(400);
    } finally {
      await dropNodePolicies(request, values);
      await dropNodes(request, nodes);
    }
  });

  test('a node that allows only its provider refuses the password there', async ({ playwright, request }) => {
    // R26 (c): with the customer's allowed methods [its provider's method], a password session sees
    // the customer row disabled; a person whose only assignment is there fails like a wrong password
    needsKeycloakAndDns();
    needsSignIn();
    let world: World | null = null;
    const values: string[] = [];
    try {
      world = await buildWorld(playwright, request, 'n13');
      await setNodePolicy(request, ALLOWED_METHODS, world.customer, [world.provider.method], values);
      const member = await profileIdOf(request, MEMBER_PROFILE);
      const both = await personWithEmail(playwright, request, emailAt(`both-${RUN}.example.test`), MEMBER_PROFILE);
      world.users.push(both.id);
      const atCustomer = await assign(request, both.id, world.customer, member);
      const atRoot = await assignmentAt(request, both.id, world.root);
      const browser = await Browser.open(playwright);
      try {
        const { stop, flow } = await signIn(browser, client(), both, { prompt: 'select_account' });
        expect(pickerOf(stop.page), 'the picker').not.toBeNull();
        expect(rowDisabled(stop.page, atCustomer), 'the customer row is disabled for the password').toBe(true);
        const done = await choose(browser, stop.page, client(), atRoot);
        expect(claimsOf((await redeem(request, done, flow)).accessToken).org_assignment).toBe(claimId(atRoot));
      } finally {
        await browser.dispose();
      }
      const only = await personWithEmail(playwright, request, emailAt(`only-${RUN}.example.test`), null);
      world.users.push(only.id);
      await assign(request, only.id, world.customer, member);
      const second = await Browser.open(playwright);
      try {
        const { stop } = await signIn(second, client(), only);
        expectNoCode(stop.callback, 'no code');
        expect(stop.page.text, 'the generic failure').toContain(SIGN_IN_FAILURE);
      } finally {
        await second.dispose();
      }
    } finally {
      await dropNodePolicies(request, values);
      await dropWorld(request, world);
    }
  });

  test('a node that requires MFA steps up the pick', async ({ playwright, request }) => {
    // R27, R24: picking the customer assignment runs the MFA step before any code, and so does its
    // department, whose own `false` does not loosen it (C15); the root pick does not
    needsSignIn();
    const nodes = await buildNodes(request, 'n14');
    const values: string[] = [];
    const users: string[] = [];
    try {
      await setNodePolicy(request, NODE_MFA, nodes.customer, true, values);
      await setNodePolicy(request, NODE_MFA, nodes.department, false, values);
      const person = await personWithEmail(playwright, request, emailAt(`mfa-${RUN}.example.test`), MEMBER_PROFILE);
      users.push(person.id);
      const member = await profileIdOf(request, MEMBER_PROFILE);
      const atCustomer = await assign(request, person.id, nodes.customer, member);
      const atDepartment = await assign(request, person.id, nodes.department, member);
      const atRoot = await assignmentAt(request, person.id, nodes.root);
      for (const target of [atCustomer, atDepartment]) {
        const stepped = await Browser.open(playwright);
        try {
          const { stop } = await signIn(stepped, client(), person, { prompt: 'select_account' });
          expect(rowDisabled(stop.page, target), 'a row that needs a second factor is not disabled').toBe(false);
          const done = await choose(stepped, stop.page, client(), target);
          expectNoCode(done.callback, `${target}: no code before the second factor`);
          // p9/02 R33: the pick signs in again for that assignment, and its MFA step follows the password
          expect(formWith(done.page, 'password'), `${target}: the sign-in for the picked assignment`).not.toBeNull();
          const again = await follow(stepped, done.page.url, client(), person);
          expectNoCode(again.callback, `${target}: no code before the second factor`);
          expect(formWith(again.page, 'code'), `${target}: the MFA step (enrolment or challenge)`).not.toBeNull();
        } finally {
          await stepped.dispose();
        }
      }
      const plain = await Browser.open(playwright);
      try {
        const { stop, flow } = await signIn(plain, client(), person, { prompt: 'select_account' });
        const done = await choose(plain, stop.page, client(), atRoot);
        expect(claimsOf((await redeem(request, done, flow)).accessToken).org_assignment).toBe(claimId(atRoot));
      } finally {
        await plain.dispose();
      }
    } finally {
      await dropNodePolicies(request, values);
      await retire(request, users);
      await dropNodes(request, nodes);
    }
  });

  test('a switch to a node that requires MFA is insufficient_user_authentication', async ({ playwright, request }) => {
    // R28: a password grant bound at the root switches to the customer (MFA required) → 400, the refresh token unspent
    test.skip(switchClient === null || issuer === null, SWITCH_WAIT);
    const nodes = await buildNodes(request, 'n15');
    const values: string[] = [];
    const users: string[] = [];
    const browser = await Browser.open(playwright);
    try {
      await setNodePolicy(request, NODE_MFA, nodes.customer, true, values);
      const person = await personWithEmail(playwright, request, emailAt(`switch-${RUN}.example.test`), MEMBER_PROFILE);
      users.push(person.id);
      const atCustomer = await assign(request, person.id, nodes.customer, await profileIdOf(request, MEMBER_PROFILE));
      const atRoot = await assignmentAt(request, person.id, nodes.root);
      const switching = switchClient as OidcClient;
      const { stop, flow } = await signIn(browser, switching, person, { prompt: 'select_account' });
      const done = await choose(browser, stop.page, switching, atRoot);
      const tokens = await redeem(request, done, flow);
      expect(tokens.refreshToken, 'the switch client gets a refresh token').not.toBeNull();
      const refused = await switchTo(request, switching, tokens.refreshToken as string, atCustomer);
      expect(refused.status, JSON.stringify(refused.json)).toBe(400);
      expect(refused.json.error).toBe('insufficient_user_authentication');
      const back = await switchTo(request, switching, tokens.refreshToken as string, atRoot);
      expect(back.status, `the refused switch spent nothing: ${JSON.stringify(back.json)}`).toBe(200);
    } finally {
      await browser.dispose();
      await dropNodePolicies(request, values);
      await retire(request, users);
      await dropNodes(request, nodes);
    }
  });

  test("a password change meets the strictest node's policy", async ({ playwright, request }) => {
    // R29: the customer's minimum length (40) binds a person who works there, above the tenant's
    needsSignIn();
    const nodes = await buildNodes(request, 'n16');
    const values: string[] = [];
    const users: string[] = [];
    const browser = await Browser.open(playwright);
    try {
      await setNodePolicy(request, MIN_LENGTH, nodes.customer, 40, values);
      const person = await personWithEmail(playwright, request, emailAt(`policy-${RUN}.example.test`), null);
      users.push(person.id);
      await assign(request, person.id, nodes.customer, await profileIdOf(request, MEMBER_PROFILE));
      const { stop, flow } = await signIn(browser, client(), person);
      const token = (await redeem(request, stop, flow)).accessToken;
      const short = `Kq7${Array.from({ length: 32 }, () => randomInt(10)).join('')}x`;
      const refused = await changePassword(request, token, person.password, short);
      expect(refused.status, 'a 36-character password is under the node minimum').toBe(400);
      expect(refused.code).toBe('VALIDATION_FAILED');
      const long = `${short}${Array.from({ length: 5 }, () => randomInt(10)).join('')}`;
      expect((await changePassword(request, token, person.password, long)).status, 'a 41-character password meets it').toBe(201);
    } finally {
      await browser.dispose();
      await dropNodePolicies(request, values);
      await retire(request, users);
      await dropNodes(request, nodes);
    }
  });
});
