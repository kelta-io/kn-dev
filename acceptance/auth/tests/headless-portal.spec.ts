/**
 * P5/11 headless portal and self-signup (specs/p5/11-headless-portal.md §6): portal apps, the
 * headless request and its mailed link-code, the link-code at the token endpoint with PKCE and the
 * tokens it gives, self-signup, the bot challenge, invites that land on the frontend, and CORS for
 * portal apps. HTTP through the edge; mail through the disposable MAILPIT_URL sink. Kelta Next only.
 * Internal rules (the failure floor's interval, grant holders, MFA users, the signup cap, core's
 * signup routes, the challenge's vectors) are kn-identity and kn-core tests.
 */
import { storedId } from '../../support/wire';
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { Browser, uniqueEmail } from '../support/auth';
import { appBody, createApp, deleteApp, clientIdOf, patchApp, postApp, refusedSoon } from '../support/connected-apps';
import { auditWith, userByEmail } from '../support/federation';
import {
  INITIATE, LINK_CODE, REDIRECT, appKnown, ask, challengeOf, expectAccepted, issueChallenge, nextCodeMail, portalApp, postAs, preflight,
  redeemCode, refresh, revoke, solve, solved,
} from '../support/headless';
import {
  api as issuerApi, decodeJwt, env as issuerEnv, expectError, jsonApi, mintPat, newVerifier, uniqueName, type Resource, type Result,
} from '../support/issuer';
import {
  autoInvite, continueAndConfirm, continueLink, expiredNotice, invite, magicLinkMethod, mailArrivedWithin, mailIds, needsMailpit, nextSignInMail,
  portalUser, postUser, quotaLimit, setStatus, type PortalUser,
} from '../support/portal';
import { attrs, isRecord, optional, tenantB, Undo, writeTenantSetting, type Json } from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'default' });

test.describe('P5.11 headless portal', forSlice('p5/11'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsMailpit(); });
  test.afterEach(async () => { await undo.run(); });

  async function app(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Resource> {
    const made = await portalApp(request, attributes);
    undo.add(() => deleteApp(request, made));
    return made;
  }

  /** A public code-flow app without `signInLinks`: kn-identity answers it like an unknown client. */
  async function plainApp(request: APIRequestContext): Promise<Resource> {
    const made = await createApp(request, {
      name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code', 'refresh_token'],
      scopes: ['openid', 'email', 'api'], redirectUris: [REDIRECT],
    });
    undo.add(() => deleteApp(request, made));
    return made;
  }

  /** The `errors` of a refusal, without `meta` (its `requestId` differs per request). */
  function errorsOf(result: Result): unknown {
    const errors = result.body.errors;
    if (!Array.isArray(errors)) return errors;
    return errors.map((error: unknown) => {
      if (!isRecord(error)) return error;
      const { meta: _meta, ...rest } = error;
      return rest;
    });
  }

  /** The magic-link method, the automatic invite off (its mail would supersede a case's link), a portal user and a portal app. */
  async function setup(request: APIRequestContext): Promise<{ user: PortalUser; portal: Resource }> {
    await autoInvite(request, undo, false);
    await magicLinkMethod(request, undo);
    const user = await portalUser(request, undo, uniqueEmail('acc-p511'));
    return { user, portal: await app(request) };
  }

  /** Asks for a link-code for `user` and answers it with the request's PKCE verifier. */
  async function mailedCode(request: APIRequestContext, portal: Resource, email: string, signup = false) {
    const before = await mailIds(email);
    const asked = await ask(request, portal, email, { signup });
    expectAccepted(asked);
    const mail = await nextCodeMail(email, before);
    return { asked, mail };
  }

  async function setting(request: APIRequestContext, key: string, value: unknown): Promise<void> {
    undo.add(await writeTenantSetting(request, key, value));
  }

  // -------------------------------------------------------------------------------------------
  // The connected app's portal fields
  // -------------------------------------------------------------------------------------------

  test.describe('app', () => {
    test('signInLinks needs the code flow and a web redirect URI', async ({ request }) => {
      const machine = await postApp(request, { name: uniqueName('acc-p511'), signInLinks: true });
      expectError(machine, 400, 'SIGN_IN_LINKS_NEED_CODE', '/data/attributes/signInLinks');
      const native = await postApp(request, {
        name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'api'],
        redirectUris: ['com.example.portal:/callback'], signInLinks: true,
      });
      expectError(native, 400, 'SIGN_IN_LINKS_NEED_WEB_REDIRECT', '/data/attributes/signInLinks');
      for (const name of ['code', 'state', 'iss']) {
        const colliding = await postApp(request, {
          name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'api'],
          redirectUris: [`${REDIRECT}?${name}=x`], signInLinks: true,
        });
        expectError(colliding, 400, 'SIGN_IN_LINKS_NEED_WEB_REDIRECT', '/data/attributes/signInLinks');
      }
    });

    test('selfSignup needs signInLinks and signupProfile needs selfSignup', async ({ request }) => {
      const base = { clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'api'], redirectUris: [REDIRECT] };
      expectError(await postApp(request, { name: uniqueName('acc-p511'), ...base, selfSignup: true }), 400, 'SIGNUP_NEEDS_SIGN_IN_LINKS', '/data/attributes/selfSignup');
      expectError(
        await postApp(request, { name: uniqueName('acc-p511'), ...base, signInLinks: true, signupProfile: 'Portal User' }),
        400, 'SIGNUP_PROFILE_NEEDS_SIGNUP', '/data/attributes/signupProfile',
      );
    });

    test("initiateLoginUri must share a redirect URI's origin", async ({ request }) => {
      const refused = await postApp(request, {
        name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'api'],
        redirectUris: [REDIRECT], signInLinks: true, initiateLoginUri: 'https://elsewhere.example.test/start',
      });
      expectError(refused, 400, 'INITIATE_LOGIN_URI', '/data/attributes/initiateLoginUri');
    });

    test('a signup profile with a setup-grade permission is refused', async ({ request }) => {
      const refused = await postApp(request, {
        name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'api'],
        redirectUris: [REDIRECT], signInLinks: true, selfSignup: true, signupProfile: 'System Administrator',
      });
      expectError(refused, 400, 'SIGNUP_PROFILE_INVALID', '/data/attributes/signupProfile');
    });

    test('enabling sign-in links needs a signed-in session', async ({ request }) => {
      const made = await plainApp(request);
      const minted = await mintPat(request, issuerEnv.adminToken);
      expect(minted.status).toBe(201);
      const pat = String((isRecord(minted.body.data) && isRecord(minted.body.data.attributes) ? minted.body.data.attributes : {}).token);
      const widen = await issuerApi(request, pat, 'PATCH', `/api/connected-apps/${made.id}`, { data: { type: 'connected-apps', id: made.id, attributes: { signInLinks: true } } });
      expectError(widen, 403, 'CONNECTED_APP_NEEDS_SESSION');
      expect((await patchApp(request, made.id, { signInLinks: true })).status).toBe(200);
      const narrow = await issuerApi(request, pat, 'PATCH', `/api/connected-apps/${made.id}`, { data: { type: 'connected-apps', id: made.id, attributes: { signInLinks: false } } });
      expect(narrow.status, 'turning it off is a kill switch a PAT may use').toBe(200);
    });
  });

  // -------------------------------------------------------------------------------------------
  // The headless request
  // -------------------------------------------------------------------------------------------

  test.describe('request', () => {
    test('the answer is the same 202 for every address', async ({ request }) => {
      const { user, portal } = await setup(request);
      const known = await ask(request, portal, user.email);
      const unknown = await ask(request, portal, uniqueEmail('acc-p511-nobody'));
      for (const asked of [known, unknown]) {
        expectAccepted(asked);
        expect(asked.result.headers['cache-control'] ?? '').toContain('no-store');
        expect(asked.result.headers['set-cookie']).toBeUndefined();
      }
      expect(known.result.body).toEqual(unknown.result.body);
    });

    test('an unregistered redirect URI is refused before any lookup', async ({ request }) => {
      const { user, portal } = await setup(request);
      const before = await mailIds(user.email);
      const refused = await ask(request, portal, user.email, { redirectUri: 'http://127.0.0.1:53683/p511/other' });
      expectError(refused.result, 400, 'INVALID_CLIENT', '/data/attributes/redirectUri');
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
    });

    test('an app without signInLinks answers like an unknown client', async ({ request }) => {
      const { user, portal } = await setup(request);
      const plain = await plainApp(request);
      await new Promise((resolve) => setTimeout(resolve, Number(optional('SETTLE_MS') ?? '2000')));
      const off = await ask(request, plain, user.email);
      const unknown = await ask(request, { ...portal, attributes: { ...portal.attributes, clientId: 'kca_00000000000000000000000000' } }, user.email);
      expectError(off.result, 400, 'INVALID_CLIENT', '/data/attributes/clientId');
      expect(errorsOf(off.result)).toEqual(errorsOf(unknown.result));
    });

    test('another port of the registered loopback URI is refused', async ({ request }) => {
      const { user, portal } = await setup(request);
      const before = await mailIds(user.email);
      const otherPort = new URL(REDIRECT);
      otherPort.port = String(Number(otherPort.port) + 1);
      const refused = await ask(request, portal, user.email, { redirectUri: otherPort.href });
      expectError(refused.result, 400, 'INVALID_CLIENT', '/data/attributes/redirectUri');
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
    });

    test('a form-encoded post is refused', async ({ request }) => {
      for (const path of ['/sign-in-links', '/portal-signups']) {
        expect(await postAs(request, path, 'application/x-www-form-urlencoded', 'email=a%40example.invalid'), path).toBe(415);
        expect(await postAs(request, path, 'text/plain', '{"data":{}}'), path).toBe(415);
      }
    });

    test('a plain code challenge is refused', async ({ request }) => {
      const { user, portal } = await setup(request);
      const refused = await ask(request, portal, user.email, { attributes: { codeChallengeMethod: 'plain' } });
      expectError(refused.result, 400, 'INVALID_PAYLOAD', '/data/attributes/codeChallengeMethod');
    });

    test('the mail links to the redirect URI with code, state and iss in the fragment', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      expect(`${mail.link.origin}${mail.link.pathname}`).toBe(REDIRECT);
      expect(mail.code).toMatch(LINK_CODE);
      expect(mail.fragment.get('state')).toBe(asked.state);
      expect(mail.fragment.get('iss')).toBe(issuerEnv.issuer);
      expect(mail.link.search, 'nothing in the query: the code never reaches a server log').toBe('');
    });

    test('only an eligible portal user gets a link-code', async ({ request }) => {
      const { portal } = await setup(request);
      const staff = uniqueEmail('acc-p511-staff');
      const made = await postUser(request, staff, 'INTERNAL', 'Standard User');
      expect(made.status).toBe(201);
      const staffId = String(isRecord(made.body.data) ? made.body.data.id : '');
      undo.add(() => setStatus(request, staffId, 'INACTIVE').then(() => undefined));
      const inactive = await portalUser(request, undo, uniqueEmail('acc-p511-off'));
      expect((await setStatus(request, inactive.id, 'INACTIVE')).status).toBe(200);
      for (const email of [staff, inactive.email]) {
        const before = await mailIds(email);
        expectAccepted(await ask(request, portal, email));
        expect(await mailArrivedWithin(email, before), `no mail to ${email}`).toBe(false);
      }
      await auditWith(request, 'sign-in.failed', { reason: 'inactive-user' }, inactive.id);
    });
  });

  // -------------------------------------------------------------------------------------------
  // The link-code at the token endpoint
  // -------------------------------------------------------------------------------------------

  test.describe('token', () => {
    test("the link-code redeems for a portal user's app token with PKCE", async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const tokens = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(tokens.status, JSON.stringify(tokens.json)).toBe(200);
      expect(tokens.headers['cache-control'] ?? '').toContain('no-store');
      expect(typeof tokens.json.refresh_token).toBe('string');
      const access = decodeJwt(String(tokens.json.access_token)).claims;
      expect(access).toMatchObject({ sub: storedId('usr', user.id), user_type: 'PORTAL', auth_method: 'app', client_id: clientIdOf(portal) });
      const id = decodeJwt(String(tokens.json.id_token)).claims;
      expect(id.nonce).toBe(asked.nonce);
      expect(id.sid).toBeUndefined();
      const me = await issuerApi(request, String(tokens.json.access_token), 'GET', '/api/me');
      expect(me.status, 'the token reaches the tenant API as the portal user').toBe(200);
    });

    test('portal tokens refresh and the refresh rotates', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const first = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(first.status).toBe(200);
      const next = await refresh(request, clientIdOf(portal), String(first.json.refresh_token));
      expect(next.status, JSON.stringify(next.json)).toBe(200);
      expect(next.json.refresh_token).not.toBe(first.json.refresh_token);
      expect((await refresh(request, clientIdOf(portal), String(first.json.refresh_token))).status, 'the rotated token is spent').toBe(400);
    });

    test('revoking the refresh token ends the access token', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const tokens = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(tokens.status).toBe(200);
      expect(await revoke(request, clientIdOf(portal), String(tokens.json.refresh_token))).toBe(200);
      expect(await refusedSoon(request, String(tokens.json.access_token))).toBe(401);
      expect((await refresh(request, clientIdOf(portal), String(tokens.json.refresh_token))).status).toBe(400);
    });

    test('a link-code works once and a second use revokes its grant', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const first = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(first.status).toBe(200);
      const again = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(again.status).toBe(400);
      expect(again.json.error).toBe('invalid_grant');
      expect(await refusedSoon(request, String(first.json.access_token))).toBe(401);
    });

    test('another client or redirect URI cannot redeem the link-code', async ({ request }) => {
      const { user, portal } = await setup(request);
      const other = await app(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const wrongClient = await redeemCode(request, clientIdOf(other), mail.code, asked.verifier);
      expect(wrongClient.json.error).toBe('invalid_grant');
      const wrongRedirect = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier, 'http://127.0.0.1:53683/p511/other');
      expect(wrongRedirect.json.error).toBe('invalid_grant');
      expect((await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier)).status, 'the right client still redeems it').toBe(200);
    });

    test('a wrong verifier leaves the link open', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const scanner = await redeemCode(request, clientIdOf(portal), mail.code, newVerifier());
      expect(scanner.status).toBe(400);
      expect(scanner.json.error).toBe('invalid_grant');
      expect((await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier)).status).toBe(200);
    });

    test("another tenant's link-code is unknown here", async ({ request }) => {
      const b = tenantB();
      const made = await jsonApi(request, `${b.base}/api/connected-apps`, b.token, 'POST', appBody({
        name: uniqueName('acc-p511'), clientType: 'public', grantTypes: ['authorization_code', 'refresh_token'],
        scopes: ['openid', 'email', 'api'], redirectUris: [REDIRECT], signInLinks: true,
      }));
      expect(made.status, JSON.stringify(made.body).slice(0, 300)).toBe(201);
      const there = (isRecord(made.body.data) ? made.body.data : {}) as unknown as Resource;
      undo.add(() => jsonApi(request, `${b.base}/api/connected-apps/${there.id}`, b.token, 'DELETE').then(() => undefined));
      await appKnown(request, there, b.issuer);
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const refused = await redeemCode(request, clientIdOf(there), mail.code, asked.verifier, REDIRECT, b.issuer);
      expect(refused.status, 'B authenticates its own client, then finds no such code').toBe(400);
      expect(refused.json.error).toBe('invalid_grant');
      expect((await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier)).status, 'the link stays usable at its own issuer').toBe(200);
    });

    test('a link-code is refused once the user is deactivated', async ({ request }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      expect((await setStatus(request, user.id, 'INACTIVE')).status).toBe(200);
      const refused = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(refused.json.error).toBe('invalid_grant');
    });

    test('the hosted landing refuses a link-code', async ({ request, playwright }) => {
      const { user, portal } = await setup(request);
      const { asked, mail } = await mailedCode(request, portal, user.email);
      const b = await Browser.open(playwright);
      undo.add(() => b.dispose());
      const page = await continueLink(b, `${issuerEnv.issuer}/magic-link/continue#${mail.code}`);
      expect(expiredNotice(page), 'the "Link expired" page').toBe(true);
      expect((await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier)).status, 'the landing spent nothing').toBe(200);
    });
  });

  // -------------------------------------------------------------------------------------------
  // Self-signup
  // -------------------------------------------------------------------------------------------

  test.describe('signup', () => {
    async function signupApp(request: APIRequestContext): Promise<Resource> {
      await autoInvite(request, undo, false);
      await magicLinkMethod(request, undo);
      return app(request, { selfSignup: true });
    }

    test('signup off answers the same 202 and creates nobody', async ({ request }) => {
      await autoInvite(request, undo, false);
      await magicLinkMethod(request, undo);
      const portal = await app(request);
      const email = uniqueEmail('acc-p511-off');
      const asked = await ask(request, portal, email, { signup: true });
      expectAccepted(asked);
      await auditWith(request, 'portal-signup.refused', { reason: 'signup-off', clientId: clientIdOf(portal) });
      expect(await mailArrivedWithin(email, [])).toBe(false);
      expect(await userByEmail(request, email)).toBeUndefined();
    });

    test('signup creates a pending portal user and its link activates it verified', async ({ request }) => {
      const portal = await signupApp(request);
      const email = uniqueEmail('acc-p511-new');
      const { asked, mail } = await mailedCode(request, portal, email, true);
      const pending = await userByEmail(request, email);
      expect(pending, 'the signup user exists').toBeDefined();
      const pendingId = String((pending as Json).id);
      undo.add(() => setStatus(request, pendingId, 'INACTIVE').then(() => undefined));
      const before = attrs(pending as Json);
      expect(before).toMatchObject({ userType: 'PORTAL', status: 'PENDING_ACTIVATION', emailVerifiedAt: null, firstName: 'Signup' });
      expect(typeof before.signupPendingUntil).toBe('string');
      const tokens = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(tokens.status, JSON.stringify(tokens.json)).toBe(200);
      expect(decodeJwt(String(tokens.json.access_token)).claims).toMatchObject({ sub: storedId('usr', pendingId), user_type: 'PORTAL' });
      const after = attrs((await userByEmail(request, email)) as Json);
      expect(after.status).toBe('ACTIVE');
      expect(typeof after.emailVerifiedAt).toBe('string');
      expect(after.signupPendingUntil ?? null).toBeNull();
      await auditWith(request, 'portal-signup.completed', { clientId: clientIdOf(portal) }, pendingId);
    });

    test('the signup mail carries no name', async ({ request }) => {
      const portal = await signupApp(request);
      const email = uniqueEmail('acc-p511-name');
      const marker = `Visit-${uniqueName('spam')}`;
      const before = await mailIds(email);
      expectAccepted(await ask(request, portal, email, { signup: true, attributes: { firstName: marker, lastName: marker } }));
      const mail = await nextCodeMail(email, before);
      const pending = await userByEmail(request, email);
      undo.add(() => setStatus(request, String((pending as Json).id), 'INACTIVE').then(() => undefined));
      expect(mail.subject).not.toContain(marker);
      expect(mail.body).not.toContain(marker);
    });

    test("a repeat signup takes the new request's names", async ({ request }) => {
      const portal = await signupApp(request);
      const email = uniqueEmail('acc-p511-again');
      const first = await mailedCode(request, portal, email, true);
      expect(first.mail.code).toMatch(LINK_CODE);
      const pending = await userByEmail(request, email);
      const pendingId = String((pending as Json).id);
      undo.add(() => setStatus(request, pendingId, 'INACTIVE').then(() => undefined));
      expectAccepted(await ask(request, portal, email, { signup: true, attributes: { firstName: 'Second', lastName: 'Request' } }));
      await expect.poll(async () => attrs((await userByEmail(request, email)) as Json).firstName, { timeout: 20_000 }).toBe('Second');
      const again = attrs((await userByEmail(request, email)) as Json);
      expect(again).toMatchObject({ lastName: 'Request', status: 'PENDING_ACTIVATION' });
      expect(String((await userByEmail(request, email) as Json).id), 'the same user, not a second one').toBe(pendingId);
    });

    test('a missing solution is refused whether or not signup is on', async ({ request }) => {
      await autoInvite(request, undo, false);
      await magicLinkMethod(request, undo);
      const off = await app(request);
      const on = await app(request, { selfSignup: true });
      for (const portal of [off, on]) {
        const refused = await ask(request, portal, uniqueEmail('acc-p511-bot'), { signup: true, botChallenge: null });
        expectError(refused.result, 400, 'BOT_CHALLENGE_FAILED', '/data/attributes/botChallenge');
      }
    });

    test('an existing portal user gets a sign-in link', async ({ request }) => {
      const portal = await signupApp(request);
      const user = await portalUser(request, undo, uniqueEmail('acc-p511-has'));
      const { asked, mail } = await mailedCode(request, portal, user.email, true);
      const tokens = await redeemCode(request, clientIdOf(portal), mail.code, asked.verifier);
      expect(tokens.status).toBe(200);
      expect(decodeJwt(String(tokens.json.access_token)).claims.sub, 'the same account, no second user').toBe(storedId('usr', user.id));
    });

    test('a staff address gets nothing', async ({ request }) => {
      const portal = await signupApp(request);
      const staff = uniqueEmail('acc-p511-staff');
      const made = await postUser(request, staff, 'INTERNAL', 'Standard User');
      expect(made.status).toBe(201);
      const staffId = String(isRecord(made.body.data) ? made.body.data.id : '');
      undo.add(() => setStatus(request, staffId, 'INACTIVE').then(() => undefined));
      const before = await mailIds(staff);
      expectAccepted(await ask(request, portal, staff, { signup: true }));
      expect(await mailArrivedWithin(staff, before)).toBe(false);
      await auditWith(request, 'portal-signup.refused', { reason: 'staff-account', clientId: clientIdOf(portal) });
      expect(attrs((await userByEmail(request, staff)) as Json).userType).toBe('INTERNAL');
    });

    test('at the portal seat limit nobody is created', async ({ request }) => {
      const portal = await signupApp(request);
      await portalUser(request, undo, uniqueEmail('acc-p511-seat'));
      const restore = await quotaLimit(request, 'quota.max-portal-users', 1);
      test.skip(restore === null, 'needs PLATFORM_TOKEN');
      undo.add(restore as () => Promise<void>);
      const email = uniqueEmail('acc-p511-full');
      expectAccepted(await ask(request, portal, email, { signup: true }));
      await auditWith(request, 'portal-signup.refused', { reason: 'seat-limit', clientId: clientIdOf(portal) });
      expect(await mailArrivedWithin(email, [])).toBe(false);
      expect(await userByEmail(request, email)).toBeUndefined();
    });

    test('refusals are audit entries', async ({ request }) => {
      const portal = await signupApp(request);
      const staff = uniqueEmail('acc-p511-audit');
      const made = await postUser(request, staff, 'INTERNAL', 'Standard User');
      expect(made.status).toBe(201);
      const staffId = String(isRecord(made.body.data) ? made.body.data.id : '');
      undo.add(() => setStatus(request, staffId, 'INACTIVE').then(() => undefined));
      expectAccepted(await ask(request, portal, staff, { signup: true }));
      const entry = await auditWith(request, 'portal-signup.refused', { reason: 'staff-account', clientId: clientIdOf(portal) });
      expect(JSON.stringify(entry.details ?? {})).not.toContain(staff);
    });
  });

  // -------------------------------------------------------------------------------------------
  // The bot challenge
  // -------------------------------------------------------------------------------------------

  test.describe('challenge', () => {
    test('a challenge is issued in the ALTCHA format', async ({ request }) => {
      const issued = await issueChallenge(request);
      expect(issued.status).toBe(201);
      expect(issued.headers['cache-control'] ?? '').toContain('no-store');
      const c = challengeOf(issued);
      expect(c.algorithm).toBe('SHA-256');
      expect(c.challenge).toMatch(/^[0-9a-f]{64}$/);
      expect(c.signature).toMatch(/^[0-9a-f]{64}$/);
      expect(c.salt).toMatch(/^[0-9a-f]{24}\?expires=[0-9]+$/);
      expect(Number.isInteger(c.maxnumber) && c.maxnumber >= 10_000).toBe(true);
      expect(() => solve(c)).not.toThrow();
    });

    test('a solved challenge passes once', async ({ request }) => {
      const { user, portal } = await setup(request);
      const solution = await solved(request);
      expectAccepted(await ask(request, portal, user.email, { botChallenge: solution }));
      const replayed = await ask(request, portal, user.email, { botChallenge: solution });
      expectError(replayed.result, 400, 'BOT_CHALLENGE_FAILED', '/data/attributes/botChallenge');
    });

    test("another tenant's challenge is refused", async ({ request }) => {
      const tenantB = issuerEnv.tenantBIssuer;
      test.skip(tenantB === null, 'needs TENANT_B_ISSUER');
      const { user, portal } = await setup(request);
      const foreign = await solved(request, String(tenantB));
      const refused = await ask(request, portal, user.email, { botChallenge: foreign });
      expectError(refused.result, 400, 'BOT_CHALLENGE_FAILED', '/data/attributes/botChallenge');
    });

    test('the link request needs a solution unless the tenant turns it off', async ({ request }) => {
      const { user, portal } = await setup(request);
      expectError((await ask(request, portal, user.email, { botChallenge: null })).result, 400, 'BOT_CHALLENGE_FAILED');
      await setting(request, 'identity.bot-challenge.sign-in-links', false);
      await expect.poll(async () => (await ask(request, portal, user.email, { botChallenge: null })).result.status, { timeout: 20_000 }).toBe(202);
    });

    test('a failed challenge is an audit entry', async ({ request }) => {
      const { user, portal } = await setup(request);
      await ask(request, portal, user.email, { botChallenge: 'not-a-solution' });
      await auditWith(request, 'bot-challenge.failed', { reason: 'invalid', clientId: clientIdOf(portal) });
    });
  });

  // -------------------------------------------------------------------------------------------
  // Invites land on the frontend
  // -------------------------------------------------------------------------------------------

  test.describe('invite', () => {
    async function invited(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext) {
      await autoInvite(request, undo, false);
      await magicLinkMethod(request, undo);
      const user = await portalUser(request, undo, uniqueEmail('acc-p511-inv'));
      const before = await mailIds(user.email);
      const sent = await invite(request, user.id);
      expect(sent.status).toBe(202);
      const mail = await nextSignInMail(user.email, before);
      const b = await Browser.open(playwright);
      undo.add(() => b.dispose());
      return continueAndConfirm(b, mail.link);
    }

    test("an invite lands on the landing app's initiate-login URI", async ({ request, playwright }) => {
      const landing = await app(request, { initiateLoginUri: INITIATE });
      await setting(request, 'identity.portal.landing-app', String(landing.attributes.name));
      await new Promise((resolve) => setTimeout(resolve, Number(optional('SETTLE_MS') ?? '2000')));
      const page = await invited(playwright, request);
      expect(page.status).toBe(303);
      const target = new URL(String(page.location));
      expect(`${target.origin}${target.pathname}`).toBe(INITIATE);
      expect(target.searchParams.get('iss')).toBe(issuerEnv.issuer);
      expect(target.searchParams.get('login_hint')).toBeNull();
    });

    test('without a landing app the invite lands on the shell', async ({ request, playwright }) => {
      await setting(request, 'identity.portal.landing-app', null);
      const page = await invited(playwright, request);
      expect(page.status).toBe(303);
      expect(String(page.location)).toMatch(/\/login$/);
    });
  });

  // -------------------------------------------------------------------------------------------
  // CORS for portal apps
  // -------------------------------------------------------------------------------------------

  test.describe('cors', () => {
    test("a portal app's origin gets CORS on the token endpoint without credentials", async ({ request }) => {
      await app(request);
      const origin = new URL(REDIRECT).origin;
      for (const path of ['/oauth2/token', '/sign-in-links', '/bot-challenges']) {
        const headers = await preflight(request, path, origin);
        expect(headers['access-control-allow-origin'], path).toBe(origin);
        expect(headers['access-control-allow-credentials'], path).toBeUndefined();
      }
    });

    test('another origin gets none', async ({ request }) => {
      await app(request);
      const headers = await preflight(request, '/sign-in-links', 'https://not-registered.example.test');
      expect(headers['access-control-allow-origin']).toBeUndefined();
    });
  });

});
