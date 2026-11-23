/**
 * P5/10 portal sign-in (specs/p5/10-portal-sign-in.md §6): portal users through the users API, the
 * portal invite, the `magic-link` method and its section on the one sign-in page, the request, the
 * landing and the redemption of a mailed link, and the portal home in the shell. HTTP through the
 * edge; mail through the disposable MAILPIT_URL sink. Kelta Next only. Internal rules (the failure
 * floor, the grant holder, supersession, retention, the session swap, the templates) are kn-identity,
 * kn-core, kn-shell and kn-notify tests.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { Browser, uniqueEmail } from '../support/auth';
import { auditWith, claims, openSignIn, redeem, userByEmail } from '../support/federation';
import {
  autoInvite, comparable, confirmNotice, continueAndConfirm, continueLink, expiredNotice, homeOf, invite, land, magicLinkMethod, mailArrivedWithin, mailIds,
  manifest, METHOD, needsMailpit, nextSignInMail, portalUser, postUser, quotaLimit, requestLink, sentNotice, setStatus, toClient,
  type PortalUser,
} from '../support/portal';
import {
  admin, api, attrs, codes, createRow, dropRow, env, expectRefused, isRecord, member, passwordMethod, patchRow, pointers, rowBy, rows,
  tenantB,
  show, unique, Undo, writeTenantSetting, type Client, type Json,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'default' });

test.describe('P5.10 portal sign-in', forSlice('p5/10'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsMailpit(); });
  test.afterEach(async () => { await undo.run(); });

  async function browser(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    const b = await Browser.open(playwright);
    undo.add(() => b.dispose());
    return b;
  }

  /**
   * A magic-link method and an ACTIVE portal user, with the automatic invite off: it defaults to
   * true, and its mail would supersede the link a case asks for (p2/17 R7).
   */
  async function setup(request: APIRequestContext): Promise<PortalUser> {
    await autoInvite(request, undo, false);
    await magicLinkMethod(request, undo);
    return portalUser(request, undo);
  }

  const VIEW = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [{ kind: 'component', id: 'heading', type: 'kn.page-header', componentVersion: '1.0.0', props: { title: 'Acceptance' }, slots: {}, events: {} }] };

  /** Requests a link for `user` in `b` and answers the mailed link. */
  async function mailedLink(b: Browser, user: PortalUser) {
    const before = await mailIds(user.email);
    const asked = await requestLink(b, user.email);
    expect(sentNotice(asked.answer), 'the "Check your email" page').toBe(true);
    const mail = await nextSignInMail(user.email, before);
    return { asked, mail };
  }

  /** A whole portal sign-in in a fresh browser; answers the portal user's access token. */
  async function portalSession(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, user: PortalUser): Promise<Client> {
    const b = await browser(playwright);
    const { asked, mail } = await mailedLink(b, user);
    const redeemed = await continueLink(b, mail.link);
    const { code } = await toClient(b, redeemed);
    expect(code, 'the pending sign-in ends at the client with a code').not.toBeNull();
    const tokens = await redeem(request, code as URL, asked.auth.verifier);
    return { base: env.apiBase, token: String(tokens.access_token) };
  }

  // -------------------------------------------------------------------------------------------
  // Portal users and invites
  // -------------------------------------------------------------------------------------------

  test.describe('users', () => {
    test('an admin creates a portal user through the users API', async ({ request }) => {
      await autoInvite(request, undo, false);
      const user = await portalUser(request, undo);
      const row = await userByEmail(request, user.email);
      expect(row, 'the portal user is listed').toBeDefined();
      expect(attrs(row as Json)).toMatchObject({ userType: 'PORTAL', status: 'ACTIVE' });
      const portalOnly = rows(await api(request, 'GET', '/api/users?filter[userType][eq]=PORTAL&page[size]=100'));
      expect(portalOnly.map((r) => r.id)).toContain(user.id);
    });

    test("a user's type cannot change", async ({ request }) => {
      await autoInvite(request, undo, false);
      const user = await portalUser(request, undo);
      const changed = await patchRow(request, 'users', user.id, { userType: 'INTERNAL' });
      expect(changed.status, show(changed)).toBe(400);
      expect(pointers(changed)).toContain('/data/attributes/userType');
      expect(attrs((await userByEmail(request, user.email)) as Json).userType).toBe('PORTAL');
    });

    test('creating an active portal user mails a portal invite', async ({ request }) => {
      await magicLinkMethod(request, undo);
      await autoInvite(request, undo, true);
      const email = uniqueEmail('acc-p510');
      const user = await portalUser(request, undo, email);
      const mail = await nextSignInMail(email, []);
      expect(mail.subject).toMatch(/invited/i);
      await auditWith(request, 'claim-link.created', { purpose: 'PORTAL_INVITE' }, user.id);
    });

    test('a resend mails a new link and the old one no longer works', async ({ playwright, request }) => {
      const user = await setup(request);
      const first = await invite(request, user.id);
      expect(first.status, show(first)).toBe(202);
      const old = await nextSignInMail(user.email, []);
      const second = await invite(request, user.id);
      expect(second.status, show(second)).toBe(202);
      const fresh = await nextSignInMail(user.email, [old.id]);
      expect(fresh.link).not.toBe(old.link);
      expect(expiredNotice(await continueLink(await browser(playwright), old.link)), 'the superseded link').toBe(true);
      const used = await continueAndConfirm(await browser(playwright), fresh.link);
      expect(used.status, used.text.slice(0, 200)).toBe(303);
      await auditWith(request, 'sign-in.succeeded', { method: 'magic-link', authMethod: METHOD, purpose: 'PORTAL_INVITE' }, user.id);
    });

    test('an inactive portal user cannot be invited', async ({ request }) => {
      const user = await setup(request);
      expect((await setStatus(request, user.id, 'INACTIVE')).status).toBe(200);
      const before = await mailIds(user.email);
      expectRefused(await invite(request, user.id), 400, 'INVALID_PAYLOAD');
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
    });

    test("an internal user's email cannot be reused for a portal user", async ({ request }) => {
      await autoInvite(request, undo, false);
      const email = uniqueEmail('acc-p510');
      const internal = await postUser(request, email, 'INTERNAL', 'Standard User');
      expect(internal.status, show(internal)).toBe(201);
      const id = String(isRecord(internal.body.data) ? internal.body.data.id : '');
      undo.add(() => setStatus(request, id, 'INACTIVE').then(() => undefined));
      const reused = await postUser(request, email);
      // R4: a taken email is a taken unique value (p1/03 R15)
      expectRefused(reused, 400, 'unique', '/data/attributes/email');
      expect(attrs((await userByEmail(request, email)) as Json).userType).toBe('INTERNAL');
    });

    test('a portal user create at the portal seat limit is refused', async ({ request }) => {
      await autoInvite(request, undo, false);
      const restore = await quotaLimit(request, 'quota.max-portal-users', 0);
      test.skip(restore === null, 'PLATFORM_TOKEN is not set: the portal seat limit is a platform-set quota');
      if (restore !== null) undo.add(restore);
      const refused = await postUser(request, uniqueEmail('acc-p510'));
      expectRefused(refused, 409, 'QUOTA_EXCEEDED');
      const meta = (Array.isArray(refused.body.errors) ? refused.body.errors.filter(isRecord) : []).map((e) => e.meta);
      expect(meta).toContainEqual(expect.objectContaining({ quota: 'quota.max-portal-users' }));
      const staff = await postUser(request, uniqueEmail('acc-p510'), 'INTERNAL', 'Standard User');
      expect(staff.status, `staff seats are not portal seats: ${show(staff)}`).toBe(201);
      const id = String(isRecord(staff.body.data) ? staff.body.data.id : '');
      undo.add(() => setStatus(request, id, 'INACTIVE').then(() => undefined));
    });

    test('the invite of a portal user answers the pending receipt and needs a magic-link method', async ({ request }) => {
      await autoInvite(request, undo, false);
      const user = await portalUser(request, undo);
      const method = await rowBy(request, 'auth-methods', 'name', METHOD);
      if (method !== undefined) {
        const enabled = attrs(method).enabled;
        expect((await patchRow(request, 'auth-methods', String(method.id), { enabled: false })).status).toBe(200);
        undo.add(async () => { await patchRow(request, 'auth-methods', String(method.id), { enabled }); });
      }
      expectRefused(await invite(request, user.id), 409, 'MAGIC_LINK_NOT_OFFERED');
      await magicLinkMethod(request, undo);
      const sent = await invite(request, user.id);
      expect(sent.status, show(sent)).toBe(202);
      expect(sent.headers['cache-control']).toContain('no-store');
      const data = isRecord(sent.body.data) ? sent.body.data : {};
      expect(Object.keys(isRecord(data.attributes) ? data.attributes : {}).sort()).toEqual(['expiresAt', 'state']);
      expect(JSON.stringify(sent.body)).not.toContain('magic-link/continue');
    });
  });

  // -------------------------------------------------------------------------------------------
  // The method and the sign-in page
  // -------------------------------------------------------------------------------------------

  test.describe('method', () => {
    test('the config type serves magic-link with no provider and one row', async ({ request }) => {
      await magicLinkMethod(request, undo);
      const second = await api(request, 'POST', '/api/auth-methods', {
        data: { type: 'auth-methods', attributes: { name: unique('acc-ml'), kind: 'magic-link', enabled: true, userTypes: ['PORTAL'] } },
      });
      expectRefused(second, 409, 'AUTH_METHOD_DUPLICATE');
      const withProvider = await api(request, 'POST', '/api/auth-methods', {
        data: { type: 'auth-methods', attributes: { name: unique('acc-ml'), kind: 'magic-link', enabled: true, userTypes: ['PORTAL'], provider: 'acc-none' } },
      });
      expectRefused(withProvider, 400, 'AUTH_METHOD_PROVIDER_UNEXPECTED', '/data/attributes/provider');
    });

    test('a magic-link method does not serve internal users', async ({ request }) => {
      const method = await magicLinkMethod(request, undo);
      const internal = await patchRow(request, 'auth-methods', String(method.id), { userTypes: ['PORTAL', 'INTERNAL'] });
      expectRefused(internal, 400, 'AUTH_METHOD_NOT_SERVED', '/data/attributes/userTypes/1');
    });

    test('the sign-in page shows the magic-link section only while it is enabled', async ({ playwright, request }) => {
      const method = await magicLinkMethod(request, undo);
      const b = await browser(playwright);
      const on = await openSignIn(b, env.issuer);
      expect(on.page.text).toMatch(new RegExp(`id="method-${METHOD}"[^>]*data-method-kind="magic-link"`));
      expect(on.page.text).toContain(`id="method-${METHOD}-submit"`);
      expect((await patchRow(request, 'auth-methods', String(method.id), { enabled: false })).status).toBe(200);
      await expect.poll(async () => (await openSignIn(b, env.issuer)).page.text.includes(`id="method-${METHOD}"`), { timeout: 15_000 }).toBe(false);
    });

    test('one page shows internal and portal methods in order', async ({ playwright, request }) => {
      const password = await passwordMethod(request);
      await magicLinkMethod(request, undo, { position: Number(attrs(password).position ?? 0) - 1 });
      const { page } = await openSignIn(await browser(playwright), env.issuer);
      const order = [...page.text.matchAll(/<section\b[^>]*\bid="method-([^"]+)"/g)].map((m) => m[1]);
      expect(order.indexOf(METHOD), order.join(',')).toBeGreaterThanOrEqual(0);
      expect(order.indexOf(METHOD)).toBeLessThan(order.indexOf(String(attrs(password).name)));
    });
  });

  // -------------------------------------------------------------------------------------------
  // The request
  // -------------------------------------------------------------------------------------------

  test.describe('request', () => {
    test('the request answers the same page for every address', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const known = await requestLink(b, user.email);
      const stranger = uniqueEmail('acc-p510-none');
      const unknown = await requestLink(b, stranger);
      for (const asked of [known, unknown]) {
        expect(asked.answer.status).toBe(200);
        expect(sentNotice(asked.answer)).toBe(true);
      }
      expect(comparable(known.answer, user.email)).toBe(comparable(unknown.answer, stranger));
    });

    test('a malformed email answers the invalid notice', async ({ playwright, request }) => {
      await magicLinkMethod(request, undo);
      const b = await browser(playwright);
      for (const email of ['no-at-sign', `${'a'.repeat(320)}@x.test`]) {
        const asked = await requestLink(b, email);
        expect(asked.answer.status).toBe(200);
        expect(asked.answer.text).toMatch(/<[^>]*\bid="magic-link-invalid"/);
        expect(sentNotice(asked.answer)).toBe(false);
      }
    });

    test('only an eligible portal user gets a link', async ({ playwright, request }) => {
      await autoInvite(request, undo, false);
      await magicLinkMethod(request, undo);
      const b = await browser(playwright);
      const inactive = await portalUser(request, undo);
      expect((await setStatus(request, inactive.id, 'INACTIVE')).status).toBe(200);
      const internalEmail = uniqueEmail('acc-p510');
      const internal = await postUser(request, internalEmail, 'INTERNAL', 'Standard User');
      expect(internal.status, show(internal)).toBe(201);
      const internalId = String(isRecord(internal.body.data) ? internal.body.data.id : '');
      undo.add(() => setStatus(request, internalId, 'INACTIVE').then(() => undefined));
      for (const [email, reason] of [[inactive.email, 'inactive-user'], [internalEmail, 'method-not-offered']] as const) {
        const before = await mailIds(email);
        expect(sentNotice((await requestLink(b, email)).answer)).toBe(true);
        expect(await mailArrivedWithin(email, before), `no link for ${reason}`).toBe(false);
        await auditWith(request, 'sign-in.failed', { reason, authMethod: METHOD });
      }
      const eligible = await portalUser(request, undo);
      await mailedLink(b, eligible);
    });

    test('the fourth request in the window sends nothing', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const seen: string[] = await mailIds(user.email);
      for (let i = 0; i < 3; i += 1) {
        await requestLink(b, user.email);
        seen.push((await nextSignInMail(user.email, seen)).id);
      }
      const fourth = await requestLink(b, user.email);
      expect(sentNotice(fourth.answer), 'the same page').toBe(true);
      expect(await mailArrivedWithin(user.email, seen)).toBe(false);
      await auditWith(request, 'sign-in.failed', { reason: 'throttled', authMethod: METHOD }, user.id);
    });
  });

  // -------------------------------------------------------------------------------------------
  // The landing and the redemption
  // -------------------------------------------------------------------------------------------

  test.describe('redeem', () => {
    test('opening the link redeems nothing until Continue', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      for (let i = 0; i < 2; i += 1) {
        const { page, form } = await land(await browser(playwright), mail.link);
        expect(page.status).toBe(200);
        expect(page.text).toContain('id="magic-link-continue"');
        expect(form, 'the Continue form').not.toBeNull();
      }
      const redeemed = await continueLink(b, mail.link);
      expect(redeemed.status, redeemed.text.slice(0, 200)).toBe(303);
    });

    test('a redeem without the landing cookie is refused', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      const { form } = await land(b, mail.link);
      expect(form).not.toBeNull();
      const stranger = await browser(playwright);
      const forged = await stranger.postForm(String(form?.action), { ...(form?.hidden ?? {}), token: new URL(mail.link).hash.slice(1) });
      expect(forged.status).toBe(400);
      const redeemed = await continueLink(b, mail.link);
      expect(redeemed.status, 'the link was not spent by the refused post').toBe(303);
    });

    test('a link works once', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      expect((await continueLink(b, mail.link)).status).toBe(303);
      const again = await continueLink(await browser(playwright), mail.link);
      expect(again.status).toBe(400);
      expect(expiredNotice(again)).toBe(true);
      await auditWith(request, 'claim-link.redeem-failed', { purpose: 'MAGIC_LINK' }, user.id);
    });

    test('an expired link is refused', async ({ playwright, request }) => {
      // The TTL's floor is 300 s (§1 Settings) and no test clock reaches kn-identity, so the case waits it out.
      test.setTimeout(480_000);
      const user = await setup(request);
      undo.add(await writeTenantSetting(request, 'identity.magic-link.ttl-seconds', 300));
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      await new Promise((resolve) => setTimeout(resolve, 305_000));
      const late = await continueLink(b, mail.link);
      expect(late.status).toBe(400);
      expect(expiredNotice(late)).toBe(true);
      await auditWith(request, 'claim-link.redeem-failed', { purpose: 'MAGIC_LINK', reason: 'expired' }, user.id);
    });

    test('a used, expired or unknown link answers one page', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      expect((await continueLink(b, mail.link)).status).toBe(303);
      const used = await continueLink(await browser(playwright), mail.link);
      const unknownLink = `${mail.link.split('#')[0]}#${'A'.repeat(43)}`;
      const unknown = await continueLink(await browser(playwright), unknownLink);
      for (const page of [used, unknown]) {
        expect(page.status).toBe(400);
        expect(expiredNotice(page)).toBe(true);
      }
      expect(used.text).toBe(unknown.text);
    });

    test('a link opened in the same browser continues the pending sign-in', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { asked, mail } = await mailedLink(b, user);
      const redeemed = await continueLink(b, mail.link);
      expect(redeemed.status).toBe(303);
      expect(redeemed.location?.startsWith(`${env.issuer}/oauth2/authorize`), String(redeemed.location)).toBe(true);
      const { code } = await toClient(b, redeemed);
      expect(code).not.toBeNull();
      const tokens = await redeem(request, code as URL, asked.auth.verifier);
      expect(claims(String(tokens.id_token)).email).toBe(user.email);
      await auditWith(request, 'sign-in.succeeded', { method: 'magic-link', authMethod: METHOD, purpose: 'MAGIC_LINK' }, user.id);
    });

    test('a link opened in another browser lands on the shell sign-in', async ({ playwright, request }) => {
      const user = await setup(request);
      const { mail } = await mailedLink(await browser(playwright), user);
      const elsewhere = await continueAndConfirm(await browser(playwright), mail.link);
      expect(elsewhere.status).toBe(303);
      expect(new URL(String(elsewhere.location)).pathname.endsWith(`/${new URL(env.issuer).pathname.split('/').pop()}/login`), String(elsewhere.location)).toBe(true);
    });

    test('another browser confirms the account before signing in', async ({ playwright, request }) => {
      const user = await setup(request);
      const { mail } = await mailedLink(await browser(playwright), user);
      const other = await browser(playwright);
      const first = await continueLink(other, mail.link);
      expect(first.status).toBe(200);
      expect(confirmNotice(first), 'the "Continue as" page').toBe(true);
      expect(first.text).not.toContain(user.email);
      expect(first.text).toContain(user.email.slice(user.email.indexOf('@')));
      const confirmed = await continueAndConfirm(other, mail.link);
      expect(confirmed.status, 'the unconfirmed post spent nothing').toBe(303);
      await auditWith(request, 'sign-in.succeeded', { method: 'magic-link', authMethod: METHOD, purpose: 'MAGIC_LINK' }, user.id);
    });

    test("another tenant's link is unknown here", async ({ playwright, request }) => {
      const b2 = tenantB();
      await autoInvite(request, undo, false, b2);
      await magicLinkMethod(request, undo, {}, b2);
      const user = await portalUser(request, undo, uniqueEmail('acc-p510'), b2);
      const asker = await browser(playwright);
      const before = await mailIds(user.email);
      expect(sentNotice((await requestLink(asker, user.email, METHOD, b2.issuer)).answer)).toBe(true);
      const mail = await nextSignInMail(user.email, before, b2.issuer);
      const here = `${env.issuer}/magic-link/continue#${new URL(mail.link).hash.slice(1)}`;
      const refused = await continueLink(await browser(playwright), here);
      expect(refused.status).toBe(400);
      expect(expiredNotice(refused)).toBe(true);
      expect((await continueLink(asker, mail.link)).status, 'the link still works at its own tenant').toBe(303);
    });

    test('a link is refused once the method is disabled', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      const method = (await rowBy(request, 'auth-methods', 'name', METHOD)) as Json;
      expect((await patchRow(request, 'auth-methods', String(method.id), { enabled: false })).status).toBe(200);
      // Wait until kn-identity serves the change (the section leaves the page), then redeem once:
      // polling the redeem itself could spend the link before the change lands.
      await expect.poll(async () => (await openSignIn(await browser(playwright), env.issuer)).page.text.includes(`id="method-${METHOD}"`), { timeout: 15_000 }).toBe(false);
      const refused = await continueLink(b, mail.link);
      expect(refused.status).toBe(400);
      expect(expiredNotice(refused)).toBe(true);
      // A redeem names no method (spec p5/10 C17: `authMethod` only when the attempt named one): the
      // link row does not keep which method minted it, and that method is now off.
      await auditWith(request, 'sign-in.failed', { reason: 'method-not-offered' }, user.id);
    });

    test('a link is refused once the user is deactivated', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const { mail } = await mailedLink(b, user);
      expect((await setStatus(request, user.id, 'INACTIVE')).status).toBe(200);
      const refused = await continueLink(b, mail.link);
      expect(refused.status).toBe(400);
      expect(expiredNotice(refused)).toBe(true);
    });

    test('every outcome is an audit entry', async ({ playwright, request }) => {
      const user = await setup(request);
      const b = await browser(playwright);
      const stranger = uniqueEmail('acc-p510-none');
      await requestLink(b, stranger);
      const failed = await auditWith(request, 'sign-in.failed', { reason: 'unknown-login', authMethod: METHOD });
      expect(JSON.stringify(failed)).toContain(stranger);
      const { mail } = await mailedLink(b, user);
      await auditWith(request, 'claim-link.created', { purpose: 'MAGIC_LINK' }, user.id);
      await continueLink(b, mail.link);
      await auditWith(request, 'claim-link.redeemed', { purpose: 'MAGIC_LINK' }, user.id);
      await auditWith(request, 'sign-in.succeeded', { method: 'magic-link', authMethod: METHOD, purpose: 'MAGIC_LINK' }, user.id);
    });
  });

  // -------------------------------------------------------------------------------------------
  // The portal in the shell
  // -------------------------------------------------------------------------------------------

  test.describe('shell', () => {
    test('a portal session is refused admin routes', async ({ playwright, request }) => {
      const user = await setup(request);
      const portal = await portalSession(playwright, request, user);
      for (const path of ['/api/admin/setting-values', '/api/admin/tenants']) {
        const refused = await api(request, 'GET', path, undefined, portal);
        expect([403, 404], `${path}: ${show(refused)}`).toContain(refused.status);
      }
    });

    test("the manifest's home follows the caller type", async ({ playwright, request }) => {
      expect(homeOf(await manifest(request, admin()))).toBe('core.app');
      const user = await setup(request);
      expect(homeOf(await manifest(request, await portalSession(playwright, request, user)))).toBe('core.portal');
    });

    test('a portal user lands on the portal home', async ({ playwright, request }) => {
      const user = await setup(request);
      const doc = await manifest(request, await portalSession(playwright, request, user));
      const included = Array.isArray(doc.included) ? doc.included.filter(isRecord) : [];
      const routes = included.filter((row) => row.type === 'ui-routes').map(attrs);
      expect(routes.find((r) => r.name === 'core.portal')).toMatchObject({ path: '/portal', area: 'portal', target: { kind: 'redirect', ref: 'core.portal.home' } });
      expect(routes.find((r) => r.name === 'core.portal.home')).toMatchObject({ path: '/portal/home', area: 'portal', target: { kind: 'view', ref: 'core.portal.home' } });
      expect(routes.filter((r) => r.area !== 'portal').map((r) => r.name), 'a portal caller gets portal rows only').toEqual([]);
    });

    test('a portal caller renders only portal views', async ({ playwright, request }) => {
      const appView = unique('tenant.acc-p510');
      const id = await createRow(request, 'ui-views', { name: appView, displayName: 'Acceptance view', area: 'app', active: true, published: true, requiredPermission: null, definition: VIEW });
      undo.add(() => dropRow(request, 'ui-views', id));
      const user = await setup(request);
      const portal = await portalSession(playwright, request, user);
      expect((await api(request, 'GET', '/api/ui-views/core.portal.home/render', undefined, portal)).status).toBe(200);
      expect((await api(request, 'GET', `/api/ui-views/${encodeURIComponent(appView)}/render`, undefined, portal)).status).toBe(404);
    });

    test('an internal caller previews a portal view only with VIEW_SETUP', async ({ request }) => {
      expect((await api(request, 'GET', '/api/ui-views/core.portal.home/render', undefined, admin())).status, 'the admin holds VIEW_SETUP').toBe(200);
      expect((await api(request, 'GET', '/api/ui-views/core.portal.home/render', undefined, member())).status, 'a Standard User does not').toBe(404);
    });

    test('a portal route must target a portal view', async ({ request }) => {
      const appView = unique('tenant.acc-p510');
      const id = await createRow(request, 'ui-views', { name: appView, displayName: 'Acceptance view', area: 'app', active: true, published: true, requiredPermission: null, definition: VIEW });
      undo.add(() => dropRow(request, 'ui-views', id));
      const route = await api(request, 'POST', '/api/ui-routes', {
        data: { type: 'ui-routes', attributes: { name: unique('tenant.acc-p510'), path: `/portal/${unique('acc')}`, area: 'portal', chrome: 'app', title: 'Acceptance', enabled: true, sortOrder: 0, target: { kind: 'view', ref: appView } } },
      });
      expect(route.status, show(route)).toBe(400);
      expect(codes(route)).toContain('routeTargetUnavailable');
      expect(pointers(route)).toContain('/data/attributes/target');
    });
  });
});
