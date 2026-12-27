/**
 * P5/06 OIDC federation (specs/p5/06-oidc-federation.md §6): the config type `oidc-providers`, its
 * discovery and vault credential, the `oidc` sign-in method, the broker flow to Keycloak, federated
 * identities and their link rules, and every refusal. HTTP through the edge; Keycloak through
 * KEYCLOAK_URL. Kelta Next only. Internal rules (each ID token check, the JWKS cache, the
 * capability's binding, discovery's checks in order) are kn-identity and kn-core integration tests.
 */
import { storedId } from '../../support/wire';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import {
  adminForMutation, Browser, formWith, claimPassword, createUser, optional as authOptional, retireUser, uniqueEmail, type TestUser,
} from '../support/auth';
import {
  atKeycloak, auditWith, callbackUri, claims, confirmForm, deliver, discovered, failedNotice, federatedSignIn, identitiesOf, Keycloak,
  keycloak, methodForm, needsKeycloak, oidcCredential, openSignIn, provider, redeem, start, stateOf, unlink, withParam,
  type IdpUser, type Provider, type ProviderOptions, type Realm,
} from '../support/federation';
import {
  admin, api, attrs, changeRow, codes, createRow, dropRow, env, exportedTree, jsonapi, member, optional, passwordMethod, patchRow,
  planTree, pointers, rowBy, rows, sections, show, signInPage, tenantB, unique, Undo, writeTenantSetting, type Json,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

const TYPE = 'oidc-providers';

test.describe.configure({ mode: 'default' });

test.describe('P5.06 OIDC federation', forSlice('p5/06'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsKeycloak(); });
  test.afterEach(async () => { await undo.run(); });

  async function idp(playwright: PlaywrightWorkerArgs['playwright']): Promise<{ kc: Keycloak; realm: Realm }> {
    const kc = await Keycloak.open(playwright);
    undo.add(() => kc.dispose());
    const realm = await kc.realm(callbackUri('*'));
    undo.add(() => kc.dropRealm(realm));
    return { kc, realm };
  }

  async function browser(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    const b = await Browser.open(playwright);
    undo.add(() => b.dispose());
    return b;
  }

  async function keltaUser(request: APIRequestContext, profile = 'Standard User'): Promise<TestUser> {
    const api = adminForMutation();
    const user = await createUser(request, api, profile);
    undo.add(() => retireUser(request, api, user.id));
    return user;
  }

  /** Keycloak, a provider on it, a Kelta user and an IdP account with the user's verified email. */
  async function linked(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, options: ProviderOptions = {}) {
    const { kc, realm } = await idp(playwright);
    const p = await provider(request, undo, realm, { linkRule: 'verified-email', ...options });
    const user = await keltaUser(request);
    const account = await kc.user(realm, user.email, true);
    return { kc, realm, p, user, account };
  }

  async function signsIn(playwright: PlaywrightWorkerArgs['playwright'], kc: Keycloak, p: Provider, account: IdpUser) {
    const b = await browser(playwright);
    const run = await federatedSignIn(b, kc, p.method, account);
    return { b, run };
  }

  // -------------------------------------------------------------------------------------------
  // The config type
  // -------------------------------------------------------------------------------------------

  test.describe('provider', () => {
    test('the config type is served with its schema', async ({ request }) => {
      const types = await api(request, 'GET', `/api/admin/config/types/${TYPE}`);
      expect(types.status, show(types)).toBe(200);
      const schema = await api(request, 'GET', `/api/collection-definitions/${TYPE}`);
      expect(schema.status, show(schema)).toBe(200);
      const fields = JSON.stringify(schema.body);
      for (const field of ['name', 'displayName', 'issuer', 'clientId', 'credential', 'scopes', 'linkRule', 'emailTrust', 'discoveryStatus']) {
        expect(fields, field).toContain(`"${field}"`);
      }
      expect(fields).not.toContain('"clientSecret"');
    });

    test('saving a provider discovers its endpoints', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const read = attrs((await api(request, 'GET', `/api/${TYPE}/${p.id}`)).body.data as Json);
      expect(read).toMatchObject({
        issuer: realm.issuer, discoveryStatus: 'discovered', discoveryError: null,
        authorizationEndpoint: `${realm.issuer}/protocol/openid-connect/auth`,
        tokenEndpoint: `${realm.issuer}/protocol/openid-connect/token`,
        jwksUri: `${realm.issuer}/protocol/openid-connect/certs`,
        redirectUri: callbackUri(p.name),
      });
      expect(read.idTokenSigningAlgs).toContain('RS256');
      expect(read.idTokenSigningAlgs).not.toContain('HS256');
      expect(read.scopes).toEqual(['email', 'openid', 'profile']);
    });

    test('the client secret is a credential and never a provider attribute', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const refused = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, {
        name: unique('acc-idp'), displayName: 'x', issuer: realm.issuer, clientId: realm.clientId, clientSecret: realm.clientSecret,
      }));
      expect(refused.status, show(refused)).toBe(400);
      expect(pointers(refused)).toContain('/data/attributes/clientSecret');
      const p = await provider(request, undo, realm, { noMethod: true });
      for (const path of [`/api/${TYPE}/${p.id}`, `/api/credentials/${p.credentialId}`, `/api/${TYPE}`]) {
        expect(JSON.stringify((await api(request, 'GET', path)).body), path).not.toContain(realm.clientSecret);
      }
      const other = unique('acc-gh');
      const otherId = await createRow(request, 'credentials', {
        name: other, credentialType: 'github-token', description: 'p5/06 acceptance',
        properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' }, secret: { token: 'not-a-token' },
      });
      undo.add(() => dropRow(request, 'credentials', otherId));
      const wrongType = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, {
        name: unique('acc-idp'), displayName: 'x', issuer: `${realm.issuer}-other`, clientId: realm.clientId, credential: other,
      }));
      expect(wrongType.status, show(wrongType)).toBe(400);
      expect(codes(wrongType)).toContain('OIDC_PROVIDER_CREDENTIAL_TYPE');
      expect(pointers(wrongType)).toContain('/data/attributes/credential');
    });

    test('an issuer that does not answer discovery records the error and is not offered', async ({ request }) => {
      // Keycloak is allow-listed, but it answers 404 for a realm that does not exist.
      const issuer = `${keycloak.issuerOrigin}/realms/${unique('missing')}`;
      const credential = await oidcCredential(request, undo, issuer, 'kelta', 'not-a-secret');
      const id = await createRow(request, TYPE, { name: unique('acc-idp'), displayName: 'Missing', issuer, clientId: 'kelta', credential: credential.name });
      undo.add(() => dropRow(request, TYPE, id));
      const state = await discovered(request, id);
      expect(state).toMatchObject({ discoveryStatus: 'error', discoveryError: 'UNEXPECTED_ANSWER', authorizationEndpoint: null, discoveredAt: null });
      const name = String(attrs((await api(request, 'GET', `/api/${TYPE}/${id}`)).body.data as Json).name);
      const method = await createRow(request, 'auth-methods', { name: unique('acc-sso'), kind: 'oidc', provider: name, position: 50, enabled: true, userTypes: ['INTERNAL'] });
      undo.add(() => dropRow(request, 'auth-methods', method));
      expect(sections(await signInPage(request)).map((s) => s.kind)).not.toContain('oidc');
    });

    test('a private issuer is DESTINATION_BLOCKED', async ({ request }) => {
      const issuer = 'https://10.0.0.1/realms/private';
      const credential = await oidcCredential(request, undo, issuer, 'kelta', 'not-a-secret');
      const id = await createRow(request, TYPE, { name: unique('acc-idp'), displayName: 'Private', issuer, clientId: 'kelta', credential: credential.name });
      undo.add(() => dropRow(request, TYPE, id));
      expect(await discovered(request, id)).toMatchObject({ discoveryStatus: 'error', discoveryError: 'DESTINATION_BLOCKED' });
    });

    test('malformed providers are refused', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const credential = await oidcCredential(request, undo, realm.issuer, realm.clientId, realm.clientSecret);
      const good = { name: unique('acc-idp'), displayName: 'x', issuer: realm.issuer, clientId: realm.clientId, credential: credential.name };
      const cases: Array<[Json, string]> = [
        [{ name: 'Not A Name' }, '/data/attributes/name'],
        [{ issuer: 'http://keycloak:8443/realms/x' }, '/data/attributes/issuer'],
        [{ issuer: 'https://user@keycloak:8443/realms/x' }, '/data/attributes/issuer'],
        [{ issuer: 'https://keycloak:8443/realms/x?q=1' }, '/data/attributes/issuer'],
        [{ issuer: 'https://keycloak:8443/realms/x#f' }, '/data/attributes/issuer'],
        [{ scopes: ['email'] }, '/data/attributes/scopes'],
        [{ linkRule: 'any-email' }, '/data/attributes/linkRule'],
        [{ emailTrust: 'always' }, '/data/attributes/emailTrust'],
        [{ discoveryStatus: 'discovered' }, '/data/attributes/discoveryStatus'],
        [{ tokenEndpoint: 'https://keycloak:8443/x' }, '/data/attributes/tokenEndpoint'],
      ];
      for (const [change, pointer] of cases) {
        const reply = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, { ...good, ...change }));
        expect(reply.status, `${JSON.stringify(change)}: ${show(reply)}`).toBe(400);
        expect(pointers(reply), JSON.stringify(change)).toContain(pointer);
      }
    });

    test('a second provider with the same issuer is a duplicate', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const again = await api(request, 'POST', `/api/${TYPE}`, jsonapi(TYPE, {
        name: unique('acc-idp'), displayName: 'again', issuer: realm.issuer, clientId: 'other', credential: p.credential,
      }));
      expect(again.status, show(again)).toBe(409);
      expect(codes(again)).toContain('OIDC_PROVIDER_DUPLICATE_ISSUER');
    });

    test('a provider a method uses, and the credential a provider uses, cannot be deleted', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm);
      const provider409 = await api(request, 'DELETE', `/api/${TYPE}/${p.id}`);
      expect(provider409.status, show(provider409)).toBe(409);
      const credential409 = await api(request, 'DELETE', `/api/credentials/${p.credentialId}`);
      expect(credential409.status, show(credential409)).toBe(409);
    });

    test('a member cannot read or write providers', async ({ playwright, request }) => {
      test.skip(optional('MEMBER_TOKEN') === null, 'needs MEMBER_TOKEN');
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      expect((await api(request, 'GET', `/api/${TYPE}/${p.id}`, undefined, member())).status).toBe(403);
      const write = await api(request, 'PATCH', `/api/${TYPE}/${p.id}`, jsonapi(TYPE, { displayName: 'mine' }, p.id), member());
      expect(write.status, show(write)).toBe(403);
    });

    test("another tenant's provider is not found", async ({ playwright, request }) => {
      test.skip(optional('TENANT_B_TOKEN') === null || optional('TENANT_B_API_BASE_URL') === null, 'needs TENANT_B_API_BASE_URL and TENANT_B_TOKEN');
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const other = { base: String(optional('TENANT_B_API_BASE_URL')).replace(/\/+$/, ''), token: String(optional('TENANT_B_TOKEN')) };
      expect((await api(request, 'GET', `/api/${TYPE}/${p.id}`, undefined, other)).status).toBe(404);
      expect(rows(await api(request, 'GET', `/api/${TYPE}`, undefined, other)).map((r) => String(r.id))).not.toContain(p.id);
    });

    test('the type round-trips through the config tree without its discovered fields', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const item = (await exportedTree(request)).find((file) => file.path.includes(TYPE) && file.content.includes(p.name));
      expect(item, `the tree holds ${p.name}`).toBeDefined();
      const content = JSON.parse(String(item?.content)) as Json;
      expect(content).toMatchObject({ issuer: realm.issuer, credential: p.credential, linkRule: 'verified-email' });
      for (const field of ['discoveryStatus', 'tokenEndpoint', 'jwksUri', 'discoveredAt', 'redirectUri']) expect(content, field).not.toHaveProperty(field);
    });

    test('changing an access attribute is an access step', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const tree = await exportedTree(request);
      const files = tree.map((file) => (file.path.includes(TYPE) && file.content.includes(p.name)
        ? { ...file, content: JSON.stringify({ ...(JSON.parse(file.content) as Json), linkRule: 'never' }) }
        : file));
      const plan = await planTree(request, files);
      expect(plan.status, show(plan)).toBe(200);
      const access = attrs(plan.body.data as Json).access;
      expect(JSON.stringify(Array.isArray(access) ? access : []), 'linkRule is an access attribute').toContain(TYPE);
    });

    test('rediscovery is an action with a cooldown', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { noMethod: true });
      const body = { data: { type: 'oidc-provider-discoveries', relationships: { provider: { data: { type: TYPE, id: p.id } } } } };
      const first = await api(request, 'POST', '/api/oidc-provider-discoveries', body);
      expect(first.status, show(first)).toBe(202);
      const second = await api(request, 'POST', '/api/oidc-provider-discoveries', body);
      expect(second.status, show(second)).toBe(429);
      expect(codes(second)).toContain('OIDC_DISCOVERY_TOO_SOON');
      expect(second.headers['retry-after']).toBeDefined();
      expect(await discovered(request, p.id)).toMatchObject({ discoveryStatus: 'discovered' });
    });
  });

  // -------------------------------------------------------------------------------------------
  // Sign-in
  // -------------------------------------------------------------------------------------------

  test.describe('sign-in', () => {
    test("the sign-in page offers a ready provider's method as a button", async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm);
      const page = await signInPage(request);
      expect(sections(page)).toContainEqual(expect.objectContaining({ name: p.method, kind: 'oidc' }));
      const form = methodForm(page, p.method);
      expect(form?.action).toBe(`${env.issuer}/federation/start`);
      expect(form?.hidden).toMatchObject({ method: p.method });
      expect(form?.hidden.auth_request).toBeTruthy();
    });

    test('a linked user signs in at Keycloak and gets a code', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      const { run } = await signsIn(playwright, kc, p, account);
      expect(run.code, `a code; the callback answered ${run.callback.status}: ${run.callback.text.slice(0, 200)}`).not.toBeNull();
      const tokens = await redeem(request, run.code as URL, run.start.auth.verifier);
      const token = claims(String(tokens.access_token));
      expect(token.sub).toBe(storedId('usr', user.id));
      expect(token.tenant_id).toBeDefined();
      // The provider's own tokens never reach the client.
      expect(JSON.stringify(tokens)).not.toContain(keycloak.issuerOrigin);
    });

    test('idp_hint starts the method\'s sign-in directly', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm);
      const b = await browser(playwright);
      const { page } = await openSignIn(b, env.issuer, { idp_hint: p.method });
      expect(page.status).toBe(303);
      expect(String(page.location).startsWith(`${realm.issuer}/protocol/openid-connect/auth`)).toBe(true);
    });

    test('an unknown or disabled idp_hint shows the sign-in page', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { method: { enabled: false } });
      for (const hint of ['no-such-method', p.method, '<script>']) {
        const page = await signInPage(request, env.issuer, { idp_hint: hint });
        expect(sections(page).map((s) => s.name), hint).not.toContain(p.method);
        expect(page.text, hint).not.toContain('<script>');
      }
    });

    test('each outcome is audited', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      await signsIn(playwright, kc, p, account);
      const success = await auditWith(request, 'sign-in.succeeded', { method: 'federation', authMethod: p.method, provider: p.name }, user.id);
      expect(JSON.stringify(success)).not.toMatch(/"(code|state|nonce|sub|id_token)"/);
      await auditWith(request, 'federated-identity.linked', { via: 'verified-email', provider: p.name }, user.id);
    });

    test('an unready provider\'s method is not offered, and the guard does not count it', async ({ request }) => {
      const issuer = `${keycloak.issuerOrigin}/realms/${unique('missing')}`;
      const credential = await oidcCredential(request, undo, issuer, 'kelta', 'not-a-secret');
      const name = unique('acc-idp');
      const id = await createRow(request, TYPE, { name, displayName: 'Missing', issuer, clientId: 'kelta', credential: credential.name });
      undo.add(() => dropRow(request, TYPE, id));
      await discovered(request, id);
      const method = await createRow(request, 'auth-methods', { name: unique('acc-sso'), kind: 'oidc', provider: name, position: 50, enabled: true, userTypes: ['INTERNAL'] });
      undo.add(() => dropRow(request, 'auth-methods', method));
      const password = await passwordMethod(request);
      const lockout = await patchRow(request, 'auth-methods', String(password.id), { enabled: false });
      expect(lockout.status, show(lockout)).toBe(409);
      expect(codes(lockout)).toContain('AUTH_METHODS_LOCKOUT');
    });

    test('the only internal method may be a ready oidc method', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      await provider(request, undo, realm);
      // C16: the guard accepts the change (changeRow asserts 200) with the oidc method the only
      // internal one. p5/10 C2/D1: the page shows every enabled method, so the PORTAL-only
      // password method keeps its section beside the oidc one.
      undo.add(await changeRow(request, 'auth-methods', await passwordMethod(request), { userTypes: ['PORTAL'] }));
      const page = await signInPage(request);
      expect(sections(page).map((s) => s.kind)).toContain('oidc');
    });

    test('a disabled password method is refused at the post', async ({ playwright, request }) => {
      // p5/02 review finding 17, carried here: a form rendered before the change is refused after it.
      const { realm } = await idp(playwright);
      await provider(request, undo, realm);
      const b = await browser(playwright);
      const { page } = await openSignIn(b);
      const form = formWith(page, 'password');
      expect(form, 'the password form before the change').not.toBeNull();
      undo.add(await changeRow(request, 'auth-methods', await passwordMethod(request), { enabled: false }));
      const posted = await b.postForm(String(form?.action), { ...form?.hidden, username: env.username, password: env.password });
      expect([302, 303], 'no redirect to the client').not.toContain(posted.status);
      // The disabled method is no longer in the sign-in data, so its name is not known (C17: `authMethod` when known).
      await auditWith(request, 'sign-in.failed', { reason: 'method-not-offered', authMethod: null });
    });

    test("a method's profiles limit who may use it", async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request, { method: { profiles: ['System Administrator'] } });
      const { run } = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(failedNotice(run.callback), run.callback.text.slice(0, 200)).toBe(true);
      await auditWith(request, 'sign-in.failed', { reason: 'method-not-offered', provider: p.name });
    });

    test('a write that leaves no method for MANAGE_USERS is a lockout', async ({ playwright, request }) => {
      const { realm } = await idp(playwright);
      await provider(request, undo, realm, { method: { profiles: ['Standard User'] } });
      const password = await passwordMethod(request);
      const lockout = await patchRow(request, 'auth-methods', String(password.id), { enabled: false });
      expect(lockout.status, show(lockout)).toBe(409);
      expect(codes(lockout)).toContain('AUTH_METHODS_LOCKOUT');
      const limited = await patchRow(request, 'auth-methods', String(password.id), { profiles: ['Standard User'] });
      expect(limited.status, show(limited)).toBe(409);
      expect(codes(limited)).toContain('AUTH_METHODS_LOCKOUT');
      const unknown = await patchRow(request, 'auth-methods', String(password.id), { profiles: ['No Such Profile'] });
      expect(unknown.status, show(unknown)).toBe(400);
      expect(pointers(unknown)).toContain('/data/attributes/profiles/0');
    });
  });

  // -------------------------------------------------------------------------------------------
  // Linking
  // -------------------------------------------------------------------------------------------

  test.describe('linking', () => {
    test('verified-email links on the first sign-in', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      const { run } = await signsIn(playwright, kc, p, account);
      expect(run.code).not.toBeNull();
      const links = await identitiesOf(request, user.id);
      expect(links.map(attrs)).toEqual([expect.objectContaining({ provider: p.name, linkedVia: 'verified-email', emailAtLink: user.email })]);
      expect(JSON.stringify(links)).not.toContain(account.id);
    });

    test('a linked identity stays linked when its email changes at the IdP', async ({ playwright, request }) => {
      const { kc, realm, p, user, account } = await linked(playwright, request);
      expect((await signsIn(playwright, kc, p, account)).run.code).not.toBeNull();
      await kc.changeEmail(realm, account, uniqueEmail('changed'));
      const again = await signsIn(playwright, kc, p, account);
      expect(again.run.code).not.toBeNull();
      expect(claims(String((await redeem(request, again.run.code as URL, again.run.start.auth.verifier)).access_token)).sub).toBe(storedId('usr', user.id));
    });

    test('an unverified email never links', async ({ playwright, request }) => {
      const { kc, realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { linkRule: 'verified-email' });
      const user = await keltaUser(request);
      const account = await kc.user(realm, user.email, false);
      const { run } = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(failedNotice(run.callback)).toBe(true);
      expect(await identitiesOf(request, user.id)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'email-unverified', provider: p.name });
    });

    test('emailTrust asserted links an address the IdP did not verify', async ({ playwright, request }) => {
      const { kc, realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { linkRule: 'verified-email', emailTrust: 'asserted' });
      const user = await keltaUser(request);
      const account = await kc.user(realm, user.email, false);
      expect((await signsIn(playwright, kc, p, account)).run.code).not.toBeNull();
    });

    test('link rule never refuses an unlinked identity', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request, { linkRule: 'never' });
      const { run } = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(await identitiesOf(request, user.id)).toEqual([]);
      await auditWith(request, 'sign-in.failed', { reason: 'link-not-allowed', provider: p.name }, user.id);
    });

    test("confirm-password links only after the user's password", async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request, { linkRule: 'confirm-password' });
      const password = await claimPassword(playwright, request, adminForMutation(), user);
      const { b, run } = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      const form = confirmForm(run.callback);
      expect(form, `the confirmation page: ${run.callback.text.slice(0, 200)}`).not.toBeNull();
      expect(form?.action).toBe(`${env.issuer}/federation/confirm`);
      expect(run.callback.text).not.toContain(user.email);
      const wrong = await b.postForm(String(form?.action), { ...form?.hidden, password: 'Wrong-password-1!' });
      expect(confirmForm(wrong), 'a wrong password shows the page again').not.toBeNull();
      expect(await identitiesOf(request, user.id)).toEqual([]);
      const again = confirmForm(wrong) ?? form;
      const done = await b.postForm(String(again?.action), { ...again?.hidden, password });
      expect([302, 303]).toContain(done.status);
      expect((await identitiesOf(request, user.id)).map(attrs)).toEqual([expect.objectContaining({ linkedVia: 'confirm-password' })]);
      await auditWith(request, 'sign-in.failed', { reason: 'link-confirm-failed', provider: p.name }, user.id);
    });

    test('a confirmation from another browser is refused', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request, { linkRule: 'confirm-password' });
      const password = await claimPassword(playwright, request, adminForMutation(), user);
      const { run } = await signsIn(playwright, kc, p, account);
      const form = confirmForm(run.callback);
      expect(form).not.toBeNull();
      const intruder = await browser(playwright);
      const refused = await intruder.postForm(String(form?.action), { ...form?.hidden, password });
      expect(refused.status).toBe(400);
      expect(await identitiesOf(request, user.id)).toEqual([]);
    });

    test('a confirmation is single use', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request, { linkRule: 'confirm-password' });
      const password = await claimPassword(playwright, request, adminForMutation(), user);
      const { b, run } = await signsIn(playwright, kc, p, account);
      const form = confirmForm(run.callback);
      expect(form).not.toBeNull();
      const wrong = await b.postForm(String(form?.action), { ...form?.hidden, password: 'Wrong-password-1!' });
      expect(confirmForm(wrong)?.hidden.link_request, 'a new link_request').not.toBe(form?.hidden.link_request);
      const replay = await b.postForm(String(form?.action), { ...form?.hidden, password });
      expect(replay.status, 'the spent link_request').toBe(400);
      expect(await identitiesOf(request, user.id)).toEqual([]);
    });

    test('a grant holder never signs in by federation', async ({ playwright, request }) => {
      const email = authOptional('GRANT_HOLDER_EMAIL');
      test.skip(email === null, 'needs GRANT_HOLDER_EMAIL: a tenant A user with a platform-admin grant');
      for (const linkRule of ['verified-email', 'confirm-password'] as const) {
        const { kc, realm } = await idp(playwright);
        const p = await provider(request, undo, realm, { linkRule });
        const account = await kc.user(realm, String(email), true);
        const { run } = await signsIn(playwright, kc, p, account);
        expect(run.code, linkRule).toBeNull();
        expect(confirmForm(run.callback), `${linkRule}: no confirmation page either`).toBeNull();
        expect(failedNotice(run.callback), linkRule).toBe(true);
        await auditWith(request, 'sign-in.failed', { reason: 'grant-holder', provider: p.name });
      }
    });

    test('an identity with no account is refused', async ({ playwright, request }) => {
      const { kc, realm } = await idp(playwright);
      const p = await provider(request, undo, realm, { linkRule: 'verified-email' });
      const account = await kc.user(realm, uniqueEmail('nobody'), true);
      const { run } = await signsIn(playwright, kc, p, account);
      expectNoCode(run.code);
      expect(failedNotice(run.callback)).toBe(true);
      await auditWith(request, 'sign-in.failed', { reason: 'no-account', provider: p.name });
    });

    test('one identity per user per provider', async ({ playwright, request }) => {
      const { kc, realm, p, user, account } = await linked(playwright, request);
      expect((await signsIn(playwright, kc, p, account)).run.code).not.toBeNull();
      const second = await kc.user(realm, user.email, true);
      const { run } = await signsIn(playwright, kc, p, second);
      expectNoCode(run.code);
      expect(await identitiesOf(request, user.id)).toHaveLength(1);
      await auditWith(request, 'sign-in.failed', { reason: 'already-linked', provider: p.name }, user.id);
    });

    test("an admin lists and unlinks a user's identities", async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      await signsIn(playwright, kc, p, account);
      const [link] = await identitiesOf(request, user.id);
      expect(await unlink(request, String(link.id))).toBe(204);
      expect(await identitiesOf(request, user.id)).toEqual([]);
      await auditWith(request, 'federated-identity.unlinked', { reason: 'admin', provider: p.name }, user.id);
      const missing = await api(request, 'GET', `${env.issuer}/federated-identities`, undefined, { ...admin(), base: '' });
      expect(missing.status, 'filter[user] is required').toBe(400);
    });

    test('unlinking ends the sessions the identity opened', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      const { b, run } = await signsIn(playwright, kc, p, account);
      expect(run.code).not.toBeNull();
      const [link] = await identitiesOf(request, user.id);
      expect(await unlink(request, String(link.id))).toBe(204);
      // The session is gone: a new authorization in the same browser shows the sign-in page.
      const { page } = await openSignIn(b);
      expect(page.status).toBe(200);
      expect(page.text).toContain(`id="method-${p.method}"`);
    });

    test("a member cannot list or unlink another user's identities", async ({ playwright, request }) => {
      test.skip(optional('MEMBER_TOKEN') === null, 'needs MEMBER_TOKEN');
      const { kc, p, user, account } = await linked(playwright, request);
      await signsIn(playwright, kc, p, account);
      const [link] = await identitiesOf(request, user.id);
      const listed = await api(request, 'GET', `${env.issuer}/federated-identities?filter[user]=${storedId('usr', user.id)}`, undefined, { ...member(), base: '' });
      // A refusal of core's FEDERATED_IDENTITY admission lists nothing (kn-dev spec p9/07 R25).
      expect(listed.status, JSON.stringify(listed.body)).toBe(200);
      expect((listed.body as { data?: unknown[] }).data ?? [], 'no link of another user is listed').toEqual([]);
      expect(await unlink(request, String(link.id), member())).toBe(404);
    });

    test("another tenant cannot see a tenant's identity", async ({ playwright, request }) => {
      const b2 = optional('TENANT_B_ISSUER');
      test.skip(b2 === null || optional('TENANT_B_TOKEN') === null, 'needs TENANT_B_ISSUER and TENANT_B_TOKEN');
      const { kc, p, user, account } = await linked(playwright, request);
      await signsIn(playwright, kc, p, account);
      const [link] = await identitiesOf(request, user.id);
      const other = tenantB();
      expect(await unlink(request, String(link.id), other, other.issuer)).toBe(404);
      expect(await identitiesOf(request, user.id)).toHaveLength(1);
    });
  });

  // -------------------------------------------------------------------------------------------
  // Refusals
  // -------------------------------------------------------------------------------------------

  test.describe('refusals', () => {
    test('a replayed callback is refused', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      expect((await deliver(b, callback)).code).not.toBeNull();
      const replay = await deliver(b, callback);
      expectNoCode(replay.code);
      expect(replay.callback.status).toBe(400);
      await auditWith(request, 'sign-in.failed', { reason: 'federation-state-invalid' });
    });

    test('a callback in another browser is refused and does not spend the state', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const intruder = await browser(playwright);
      const forged = await deliver(intruder, callback);
      expectNoCode(forged.code);
      expect(forged.callback.status).toBe(400);
      expect((await deliver(b, callback)).code, 'the real browser still completes').not.toBeNull();
    });

    test("a callback at another tenant's issuer is refused", async ({ playwright, request }) => {
      const b2 = optional('TENANT_B_ISSUER');
      test.skip(b2 === null, 'needs TENANT_B_ISSUER');
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const elsewhere = callback.replace(`${env.issuer}/`, `${String(b2).replace(/\/+$/, '')}/`);
      const refused = await deliver(b, elsewhere);
      expectNoCode(refused.code);
      expect(refused.callback.status).toBe(400);
      expect((await deliver(b, callback)).code, 'the state was not spent').not.toBeNull();
    });

    test('a tampered state is refused', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const tampered = await deliver(b, withParam(callback, 'state', `${stateOf(s)}x`));
      expectNoCode(tampered.code);
      expect(tampered.callback.status).toBe(400);
      expect((await deliver(b, withParam(callback, 'state', null))).callback.status).toBe(400);
    });

    test('a second start in the same browser replaces the first', async ({ playwright, request }) => {
      // One start per browser and tenant (C6): the second start's cookie replaces the first's.
      // Code injection with a valid binding is kn-identity's KI-it case.
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const first = await start(b, p.method);
      const second = await start(b, p.method);
      const firstCallback = await atKeycloak(kc, first.idp, account);
      const stale = await deliver(b, firstCallback);
      expectNoCode(stale.code);
      expect(stale.callback.status).toBe(400);
      expect((await deliver(b, await atKeycloak(kc, second.idp, account))).code, 'the second start completes').not.toBeNull();
    });

    test("a callback at another provider's redirect URI is refused", async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const other = await idp(playwright);
      const q = await provider(request, undo, other.realm);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const elsewhere = callback.replace(`/federation/callback/${p.name}`, `/federation/callback/${q.name}`);
      const refused = await deliver(b, elsewhere);
      expectNoCode(refused.code);
      expect(refused.callback.status).toBe(400);
      expect((await deliver(b, callback)).code, 'the state was not spent').not.toBeNull();
    });

    test('an iss parameter of another issuer is refused', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      expect(new URL(callback).searchParams.get('iss'), 'Keycloak sends iss (RFC 9207)').not.toBeNull();
      const mixed = await deliver(b, withParam(callback, 'iss', `${keycloak.issuerOrigin}/realms/other`));
      expectNoCode(mixed.code);
      expect(failedNotice(mixed.callback)).toBe(true);
      await auditWith(request, 'sign-in.failed', { reason: 'idp-mix-up', provider: p.name });
    });

    test('an IdP error answer shows the failure notice and is audited', async ({ playwright, request }) => {
      const { realm, p } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const url = new URL(callbackUri(p.name));
      url.searchParams.set('error', 'access_denied');
      url.searchParams.set('error_description', '<b>leaked text</b>');
      url.searchParams.set('state', stateOf(s));
      url.searchParams.set('iss', realm.issuer);
      const answer = await deliver(b, url.toString());
      expectNoCode(answer.code);
      expect(failedNotice(answer.callback)).toBe(true);
      expect(answer.callback.text).not.toContain('leaked text');
      const entry = await auditWith(request, 'sign-in.failed', { reason: 'idp-error', idpError: 'access_denied', provider: p.name });
      expect(JSON.stringify(entry)).not.toContain('leaked text');
    });

    test('a suspended user cannot sign in with a linked identity, and a reactivated one can', async ({ playwright, request }) => {
      const { kc, p, user, account } = await linked(playwright, request);
      expect((await signsIn(playwright, kc, p, account)).run.code).not.toBeNull();
      const row = await rowBy(request, 'users', 'email', user.email);
      undo.add(await changeRow(request, 'users', row as Json, { status: 'INACTIVE' }));
      const refused = await signsIn(playwright, kc, p, account);
      expectNoCode(refused.run.code);
      await auditWith(request, 'sign-in.failed', { reason: 'user-not-active', provider: p.name }, user.id);
      const back = await patchRow(request, 'users', user.id, { status: 'ACTIVE' });
      expect(back.status, show(back)).toBe(200);
      expect((await signsIn(playwright, kc, p, account)).run.code).not.toBeNull();
    });

    test('a method disabled after the start is refused at the callback', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const method = await rowBy(request, 'auth-methods', 'name', p.method);
      undo.add(await changeRow(request, 'auth-methods', method as Json, { enabled: false }));
      const refused = await deliver(b, callback);
      expectNoCode(refused.code);
      await auditWith(request, 'sign-in.failed', { reason: 'method-not-offered', provider: p.name });
    });

    test('an inactive credential is provider-unavailable at the callback', async ({ playwright, request }) => {
      const { kc, p, account } = await linked(playwright, request);
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      const credential = await rowBy(request, 'credentials', 'name', p.credential);
      undo.add(await changeRow(request, 'credentials', credential as Json, { active: false }));
      const refused = await deliver(b, callback);
      expectNoCode(refused.code);
      expect(failedNotice(refused.callback)).toBe(true);
      await auditWith(request, 'sign-in.failed', { reason: 'provider-unavailable', provider: p.name });
    });

    test('an expired start is refused', async ({ playwright, request }) => {
      test.setTimeout(240_000);
      const { kc, p, account } = await linked(playwright, request);
      undo.add(await writeTenantSetting(request, 'identity.federation.state-ttl-seconds', 60));
      const b = await browser(playwright);
      const s = await start(b, p.method);
      const callback = await atKeycloak(kc, s.idp, account);
      await new Promise((resolve) => setTimeout(resolve, 65_000));
      const expired = await deliver(b, callback);
      expectNoCode(expired.code);
      expect(expired.callback.status).toBe(400);
    });

    test('a start from another browser is refused', async ({ playwright, request }) => {
      const { p } = await linked(playwright, request);
      const b = await browser(playwright);
      const { page } = await openSignIn(b);
      const form = methodForm(page, p.method);
      expect(form).not.toBeNull();
      const intruder = await browser(playwright);
      const answer = await intruder.postForm(String(form?.action), form?.hidden ?? {});
      expect(answer.status, 'the pending request is bound to its browser').toBe(400);
      expect(answer.location).toBeNull();
    });
  });
});
