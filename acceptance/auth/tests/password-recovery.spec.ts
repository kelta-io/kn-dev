/**
 * P5/03 password recovery and email verification (specs/p5/03-password-recovery.md §6): the
 * "Forgot password?" link and request, the mailed reset link on the claim page, what a reset ends,
 * the verification command, its mailed link and landing, and the user's `emailVerifiedAt`. HTTP
 * through the edge; mail through the disposable MAILPIT_URL sink. Kelta Next only. Internal rules
 * (the failure floor, parallel requests, expiry, the grant holder, retention, the markers, the
 * templates) are kn-identity, kn-core and kn-notify tests.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { expectNoCode } from '../../support/no-code';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import {
  attemptSignIn, Browser, createUser, issuerCommand, newPassword, signIn, uniqueEmail, userWithPassword, type ApiClient, type TestUser,
} from '../support/auth';
import { auditWith, openSignIn } from '../support/federation';
import { invite, portalUser } from '../support/portal';
import {
  askVerification, comparable, ENABLED, expectLinkExpired, expectVerified, hasId, hrefOf, landVerification, mailArrivedWithin,
  mailedReset, mailIds, needsMailpit, nextLinkMail, refusal, requestReset, RESET_MAX, RESET_WINDOW, setPassword, userinfo,
  verifiedAt, verify,
} from '../support/recovery';
import {
  admin, api, attrs, codes, env, expectRefused, isRecord, member, patchRow, pointers, show, tenantB, Undo, writeTenantSetting, type Client,
} from '../support/sign-in';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'default' });

const THRESHOLD = 'identity.password.lockout-threshold';

test.describe('P5.03 password recovery', forSlice('p5/03'), () => {
  const undo = new Undo();
  test.beforeEach(() => { needsMailpit(); });
  test.afterEach(async () => { await undo.run(); });

  const apiClient = (): ApiClient => ({ label: 'tenant admin', base: env.apiBase, token: env.apiToken });

  async function browser(playwright: PlaywrightWorkerArgs['playwright']): Promise<Browser> {
    const b = await Browser.open(playwright);
    undo.add(() => b.dispose());
    return b;
  }

  async function setting(request: APIRequestContext, key: string, value: unknown): Promise<void> {
    undo.add(await writeTenantSetting(request, key, value));
  }

  async function retire(request: APIRequestContext, id: string): Promise<void> {
    await patchRow(request, 'users', id, { status: 'INACTIVE' });
  }

  /**
   * An ACTIVE internal user with a password, with the automatic invite off: it defaults to true,
   * and its mail would hold a claim link a case could mistake for the reset (p2/17 R7). The
   * password comes from a handed-over claim link, which verifies no email (spec → Which links verify).
   */
  async function recoverable(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext): Promise<TestUser & { password: string }> {
    await setting(request, 'identity.auto-invite-on-create', false);
    const user = await userWithPassword(playwright, request, apiClient());
    undo.add(() => retire(request, user.id));
    // Setting the password queues the user.password_changed notice (p2/17 R9). It is the first mail
    // (auto-invite is off; a handed-over link mails nothing). Wait for it, so a case's later
    // `mailIds` snapshot holds it and never counts it as a reset mail.
    await expect.poll(async () => (await mailIds(user.email)).length, { timeout: 60_000 }).toBeGreaterThan(0);
    return user;
  }

  // -------------------------------------------------------------------------------------------
  // Forgot password
  // -------------------------------------------------------------------------------------------

  test.describe('reset', () => {
    test('the sign-in page links to the forgot-password page', async ({ playwright }) => {
      const b = await browser(playwright);
      const { page } = await openSignIn(b);
      const href = hrefOf(page, 'forgot-password');
      expect(href, 'the password section has "Forgot password?"').not.toBeNull();
      const url = new URL(String(href));
      expect(`${url.origin}${url.pathname}`).toBe(`${env.issuer}/forgot-password`);
      expect(url.searchParams.get('auth_request'), 'the link carries the pending request').not.toBeNull();
      const forgot = await b.get(String(href));
      expect(forgot.status).toBe(200);
      expect(forgot.text).toMatch(/<input\b[^>]*\bid="forgot-email"[^>]*\btype="email"/);
    });

    test('the switch hides the link and the page', async ({ playwright, request }) => {
      await setting(request, ENABLED, false);
      const b = await browser(playwright);
      await expect.poll(async () => hrefOf((await openSignIn(b)).page, 'forgot-password'), { timeout: 15_000 }).toBeNull();
      expect((await b.get(`${env.issuer}/forgot-password`)).status).toBe(404);
    });

    test('the request answers the same page for every address', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const gone = await recoverable(playwright, request);
      expect((await patchRow(request, 'users', gone.id, { status: 'INACTIVE' })).status).toBe(200);
      const unknown = uniqueEmail('acc-p503-nobody');
      const known = await requestReset(await browser(playwright), user.email);
      const nobody = await requestReset(await browser(playwright), unknown);
      const inactive = await requestReset(await browser(playwright), gone.email);
      for (const answer of [known.answer, nobody.answer, inactive.answer]) {
        expect(answer.status).toBe(200);
        expect(hasId(answer, 'password-reset-sent')).toBe(true);
      }
      expect(comparable(nobody.answer, unknown)).toBe(comparable(known.answer, user.email));
      expect(comparable(inactive.answer, gone.email)).toBe(comparable(known.answer, user.email));
      await nextLinkMail(user.email, [], 'claim');
      await refusal(request, 'unknown-login', unknown);
      expect(await mailIds(unknown)).toEqual([]);
    });

    test('a malformed email answers the invalid notice', async ({ playwright }) => {
      const asked = await requestReset(await browser(playwright), 'not-an-address');
      expect(asked.answer.status).toBe(200);
      expect(hasId(asked.answer, 'forgot-invalid')).toBe(true);
      expect(hasId(asked.answer, 'password-reset-sent')).toBe(false);
    });

    test('only a recoverable user gets a link', async ({ playwright, request }) => {
      // not ACTIVE
      const inactive = await recoverable(playwright, request);
      expect((await patchRow(request, 'users', inactive.id, { status: 'INACTIVE' })).status).toBe(200);
      const before = await mailIds(inactive.email);
      expect(hasId((await requestReset(await browser(playwright), inactive.email)).answer, 'password-reset-sent')).toBe(true);
      // the refusal is written in the request's transaction: once it is there, no intent exists
      await refusal(request, 'inactive-user', inactive.id);
      expect(await mailArrivedWithin(inactive.email, before)).toBe(false);
      // a PORTAL user: the password method does not serve them
      const portal = await portalUser(request, undo);
      const portalBefore = await mailIds(portal.email);
      expect(hasId((await requestReset(await browser(playwright), portal.email)).answer, 'password-reset-sent')).toBe(true);
      await refusal(request, 'not-recoverable', portal.id);
      expect(await mailArrivedWithin(portal.email, portalBefore)).toBe(false);
    });

    test("the mailed link is the claim page of this tenant's issuer", async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      expect(mail.subject).toMatch(/reset/i);
      const url = new URL(mail.link);
      expect(`${url.origin}${url.pathname}`).toBe(`${env.issuer}/claim`);
      expect(url.search).toBe('');
    });

    test('a link works once', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const b = await browser(playwright);
      const { mail } = await mailedReset(b, user.email);
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(b, mail.link, fresh)).status).toBe(200);
      const again = newPassword();
      registerRunSecret(again);
      expectLinkExpired(await setPassword(await browser(playwright), mail.link, again));
      // the new password signs in; the old one no longer does
      expect(await signIn(await browser(playwright), user.email, fresh)).not.toBe('');
      expectNoCode((await attemptSignIn(await browser(playwright), user.email, user.password)).callback);
    });

    test('a new request supersedes the earlier link', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const first = await mailedReset(await browser(playwright), user.email);
      const second = await mailedReset(await browser(playwright), user.email);
      expect(second.mail.link).not.toBe(first.mail.link);
      const password = newPassword();
      registerRunSecret(password);
      expectLinkExpired(await setPassword(await browser(playwright), first.mail.link, password));
      expect((await setPassword(await browser(playwright), second.mail.link, password)).status).toBe(200);
    });

    test('the fourth request in the window sends nothing', async ({ playwright, request }) => {
      await setting(request, RESET_MAX, 3);
      await setting(request, RESET_WINDOW, 900);
      const user = await recoverable(playwright, request);
      const seen: string[] = [];
      for (let n = 0; n < 3; n += 1) seen.push((await mailedReset(await browser(playwright), user.email)).mail.id);
      const before = await mailIds(user.email);
      const fourth = await requestReset(await browser(playwright), user.email);
      expect(hasId(fourth.answer, 'password-reset-sent'), 'the same page, throttled or not').toBe(true);
      await refusal(request, 'throttled', user.id);
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
    });

    test('a password the policy refuses leaves the link usable', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const b = await browser(playwright);
      const { mail } = await mailedReset(b, user.email);
      // the current password: refused as recently used (p5/04 C6)
      const reused = await setPassword(b, mail.link, user.password);
      expect(reused.status).toBe(400);
      expect(reused.text).toContain('Password was recently used');
      // a common password (p1/09a's dictionary rule)
      const common = await setPassword(b, mail.link, 'password1234567');
      expect(common.status).toBe(400);
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(b, mail.link, fresh)).status).toBe(200);
    });

    test('a user without a password sets a first one', async ({ playwright, request }) => {
      await setting(request, 'identity.auto-invite-on-create', false);
      const user = await createUser(request, apiClient());
      undo.add(() => retire(request, user.id));
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const first = newPassword();
      registerRunSecret(first);
      expect((await setPassword(await browser(playwright), mail.link, first)).status).toBe(200);
      expect(await signIn(await browser(playwright), user.email, first)).not.toBe('');
    });

    test('a reset unlocks a locked-out user', async ({ playwright, request }) => {
      await setting(request, THRESHOLD, 3);
      const user = await recoverable(playwright, request);
      const b = await browser(playwright);
      for (let attempt = 0; attempt < 3; attempt += 1) {
        expectNoCode((await attemptSignIn(b, user.email, `${user.password}-wrong-${attempt}`)).callback);
      }
      expect((await attemptSignIn(b, user.email, user.password)).callback, 'locked').toBeNull();
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(await browser(playwright), mail.link, fresh)).status).toBe(200);
      expect(await signIn(await browser(playwright), user.email, fresh)).not.toBe('');
      await auditWith(request, 'account.unlocked', { via: 'PASSWORD_RESET' }, user.id);
    });

    test('a reset ends every session and refresh token', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const signedIn = await browser(playwright);
      const token = await signIn(signedIn, user.email, user.password);
      registerRunSecret(token);
      const asUser: Client = { base: env.apiBase, token };
      expect((await api(request, 'GET', '/api/me', undefined, asUser)).status).toBe(200);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const fresh = newPassword();
      registerRunSecret(fresh);
      const afterReset = await mailIds(user.email);
      const done = await setPassword(await browser(playwright), mail.link, fresh);
      expect(done.status).toBe(200);
      expect(hasId(done, 'tokens-notice'), 'the done page says API tokens were not revoked').toBe(true);
      // the user.password_changed notice (p2/17 R9)
      await expect.poll(async () => (await mailIds(user.email)).some((id) => !afterReset.includes(id)), { timeout: 60_000 }).toBe(true);
      // the access token's marker reaches the edge (09b's revoke procedure)
      await expect.poll(async () => (await api(request, 'GET', '/api/me', undefined, asUser)).status, { timeout: 30_000 }).toBe(401);
      // the browser's session ended: a new authorization request shows the sign-in form again
      const again = await openSignIn(signedIn);
      expect(again.page.status).toBe(200);
      expect(again.page.text).toMatch(/<input\b[^>]*\bname="password"/);
      await auditWith(request, 'password.changed', { via: 'PASSWORD_RESET' }, user.id);
    });

    test('the same browser returns to its pending sign-in', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const b = await browser(playwright);
      const { mail } = await mailedReset(b, user.email);
      const fresh = newPassword();
      registerRunSecret(fresh);
      const done = await setPassword(b, mail.link, fresh);
      expect(done.status).toBe(200);
      const href = hrefOf(done, 'continue');
      expect(href, 'the done page continues the pending request').not.toBeNull();
      const url = new URL(String(href));
      expect(url.origin).toBe(new URL(env.issuer).origin);
      expect(url.pathname).toBe(new URL(`${env.issuer}/oauth2/authorize`).pathname);
      let page = await b.get(String(href));
      for (let hop = 0; hop < 8 && page.location !== null && new URL(page.location).origin === url.origin; hop += 1) page = await b.get(page.location);
      expect(hasId(page, 'password-reset-notice'), 'the sign-in page says the password was reset').toBe(true);
    });

    test('a used or unknown link answers one page with a new-link link', async ({ playwright }) => {
      const b = await browser(playwright);
      const claim = await b.get(`${env.issuer}/claim`);
      expect(claim.status).toBe(200);
      const unknown = await setPassword(b, `${env.issuer}/claim#${'A'.repeat(43)}`, newPassword());
      expectLinkExpired(unknown);
    });

    test('a request supersedes an open invite', async ({ playwright, request }) => {
      // C6 (spec p6/03 C2; Craig, 2026-12-12): a lost invite mail is recovered by "Forgot password?".
      await setting(request, 'identity.auto-invite-on-create', false);
      const user = await createUser(request, apiClient());
      undo.add(() => retire(request, user.id));
      const invited = await invite(request, user.id);
      expect(invited.status, show(invited)).toBe(202);
      const invitation = await nextLinkMail(user.email, [], 'claim');
      const before = await mailIds(user.email);
      expect(hasId((await requestReset(await browser(playwright), user.email)).answer, 'password-reset-sent')).toBe(true);
      const reset = await nextLinkMail(user.email, before, 'claim');
      const first = newPassword();
      registerRunSecret(first);
      expectLinkExpired(await setPassword(await browser(playwright), invitation.link, first));
      expect((await setPassword(await browser(playwright), reset.link, first)).status, 'the reset link sets the first password').toBe(200);
      expect(await signIn(await browser(playwright), user.email, first)).not.toBe('');
    });

    test('an open admin reset is not superseded by a request', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const reset = await issuerCommand(request, apiClient(), 'admin-password-resets', { userId: user.id });
      expect(reset.status, show(reset)).toBe(202);
      const adminLink = await nextLinkMail(user.email, [], 'claim');
      const before = await mailIds(user.email);
      expect(hasId((await requestReset(await browser(playwright), user.email)).answer, 'password-reset-sent')).toBe(true);
      await refusal(request, 'link-open', user.id);
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
      const next = newPassword();
      registerRunSecret(next);
      expect((await setPassword(await browser(playwright), adminLink.link, next)).status, 'the admin reset still works').toBe(200);
    });

    test('a verification link never sets a password', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const before = await mailIds(user.email);
      expect((await askVerification(request, user.id, admin())).status).toBe(202);
      const verification = await nextLinkMail(user.email, before, 'verify-email');
      const token = new URL(verification.link).hash.slice(1);
      const attempt = newPassword();
      registerRunSecret(attempt);
      expectLinkExpired(await setPassword(await browser(playwright), `${env.issuer}/claim#${token}`, attempt));
      // unspent: it still verifies, and the old password still signs in
      expect((await verify(await browser(playwright), verification.link)).status).toBe(200);
      expect(await signIn(await browser(playwright), user.email, user.password)).not.toBe('');
    });

    test('a reset link is refused after an email change', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      expect((await patchRow(request, 'users', user.id, { email: uniqueEmail('acc-p503-moved') })).status).toBe(200);
      const attempt = newPassword();
      registerRunSecret(attempt);
      expectLinkExpired(await setPassword(await browser(playwright), mail.link, attempt));
    });

    test("another tenant's issuer refuses the link", async ({ playwright, request }) => {
      const other = tenantB();
      const user = await recoverable(playwright, request);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const token = new URL(mail.link).hash.slice(1);
      const attempt = newPassword();
      registerRunSecret(attempt);
      const elsewhere = await setPassword(await browser(playwright), `${other.issuer}/claim#${token}`, attempt);
      expect(elsewhere.status).toBe(400);
      // unspent here: it still works under its own issuer
      expect((await setPassword(await browser(playwright), mail.link, attempt)).status).toBe(200);
    });

    test('every outcome is an audit entry', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      await auditWith(request, 'claim-link.created', { purpose: 'PASSWORD_RESET' }, user.id);
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(await browser(playwright), mail.link, fresh)).status).toBe(200);
      await auditWith(request, 'claim-link.redeemed', { purpose: 'PASSWORD_RESET' }, user.id);
      await auditWith(request, 'password.changed', { via: 'PASSWORD_RESET' }, user.id);
    });
  });

  // -------------------------------------------------------------------------------------------
  // Email verification
  // -------------------------------------------------------------------------------------------

  test.describe('verify', () => {
    /** A recoverable user, signed in: its own access token. */
    async function signedIn(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext) {
      const user = await recoverable(playwright, request);
      const token = await signIn(await browser(playwright), user.email, user.password);
      registerRunSecret(token);
      return { user, self: { base: env.apiBase, token } as Client };
    }

    /** Asks for a verification of `userId` as `client` and answers the mailed link. */
    async function mailedVerification(request: APIRequestContext, user: TestUser, client: Client) {
      const before = await mailIds(user.email);
      const asked = await askVerification(request, user.id, client);
      expect(asked.status, show(asked)).toBe(202);
      return { asked, mail: await nextLinkMail(user.email, before, 'verify-email') };
    }

    test('a user verifies their own email', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      expect(await verifiedAt(request, user.id), 'a handed-over claim link verifies nothing').toBeNull();
      const { asked, mail } = await mailedVerification(request, user, self);
      const data = isRecord(asked.body.data) ? asked.body.data : {};
      expect(data.type).toBe('email-verifications');
      expect(attrs(data).state).toBe('PENDING');
      expect(asked.headers['cache-control'] ?? '').toContain('no-store');
      expect(JSON.stringify(asked.body)).not.toContain(new URL(mail.link).hash.slice(1));
      expect(mail.subject).toMatch(/verify/i);
      const done = await verify(await browser(playwright), mail.link);
      expect(done.status).toBe(200);
      expect(hasId(done, 'email-verified')).toBe(true);
      await expectVerified(request, user.id, true);
      await auditWith(request, 'email.verified', { via: 'EMAIL_VERIFICATION' }, user.id);
    });

    test('opening the link verifies nothing until the post', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const { mail } = await mailedVerification(request, user, self);
      const b = await browser(playwright);
      const { page, form } = await landVerification(b, mail.link);
      expect(page.status).toBe(200);
      expect(form, 'the landing page has the verify form').not.toBeNull();
      expect(page.text).not.toContain(new URL(mail.link).hash.slice(1));
      await new Promise((resolve) => setTimeout(resolve, 2_000));
      expect(await verifiedAt(request, user.id)).toBeNull();
      expect((await verify(b, mail.link)).status).toBe(200);
      await expectVerified(request, user.id, true);
    });

    test('a verification link works once', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const { mail } = await mailedVerification(request, user, self);
      expect((await verify(await browser(playwright), mail.link)).status).toBe(200);
      const again = await verify(await browser(playwright), mail.link);
      expect(again.status).toBe(400);
      expect(hasId(again, 'verify-email-expired')).toBe(true);
    });

    test('a reset verifies the email', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      expect(await verifiedAt(request, user.id)).toBeNull();
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(await browser(playwright), mail.link, fresh)).status).toBe(200);
      await expectVerified(request, user.id, true);
      await auditWith(request, 'email.verified', { via: 'PASSWORD_RESET' }, user.id);
    });

    test('a reset link never verifies', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const { mail } = await mailedReset(await browser(playwright), user.email);
      const token = new URL(mail.link).hash.slice(1);
      const refused = await verify(await browser(playwright), `${env.issuer}/verify-email#${token}`);
      expect(refused.status).toBe(400);
      expect(hasId(refused, 'verify-email-expired')).toBe(true);
      expect(await verifiedAt(request, user.id)).toBeNull();
      // unspent: it still resets
      const fresh = newPassword();
      registerRunSecret(fresh);
      expect((await setPassword(await browser(playwright), mail.link, fresh)).status).toBe(200);
    });

    test('a verification link is refused after an email change', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const { mail } = await mailedVerification(request, user, self);
      expect((await patchRow(request, 'users', user.id, { email: uniqueEmail('acc-p503-moved') })).status).toBe(200);
      const refused = await verify(await browser(playwright), mail.link);
      expect(refused.status).toBe(400);
      expect(hasId(refused, 'verify-email-expired')).toBe(true);
      expect(await verifiedAt(request, user.id)).toBeNull();
    });

    test("another tenant's user cannot be asked for", async ({ request }) => {
      const other = tenantB();
      const me = await api(request, 'GET', '/api/me', undefined, other);
      expect(me.status, show(me)).toBe(200);
      const otherId = String(isRecord(me.body.data) ? me.body.data.id : '');
      const refused = await askVerification(request, otherId, admin());
      expect([403, 404], show(refused)).toContain(refused.status);
    });

    test('an email change clears the verification', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const { mail } = await mailedVerification(request, user, self);
      expect((await verify(await browser(playwright), mail.link)).status).toBe(200);
      await expectVerified(request, user.id, true);
      const changed = await patchRow(request, 'users', user.id, { email: uniqueEmail('acc-p503-moved') });
      expect(changed.status, show(changed)).toBe(200);
      expect(await verifiedAt(request, user.id)).toBeNull();
    });

    test('emailVerifiedAt cannot be written through the API', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      const written = await patchRow(request, 'users', user.id, { emailVerifiedAt: new Date().toISOString() });
      expect(written.status, show(written)).toBe(400);
      expect(codes(written)).toContain('systemMaintained');
      expect(pointers(written)).toContain('/data/attributes/emailVerifiedAt');
      expect(await verifiedAt(request, user.id)).toBeNull();
    });

    test('userinfo reports the verification', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      expect((await userinfo(request, String(self.token))).email_verified).toBe(false);
      const { mail } = await mailedVerification(request, user, self);
      expect((await verify(await browser(playwright), mail.link)).status).toBe(200);
      await expect.poll(async () => (await userinfo(request, String(self.token))).email_verified, { timeout: 30_000 }).toBe(true);
    });

    test('only the user or a manager may ask', async ({ playwright, request }) => {
      const user = await recoverable(playwright, request);
      // a manager (MANAGE_USERS) may ask for another user
      const managed = await askVerification(request, user.id, admin());
      expect(managed.status, show(managed)).toBe(202);
      // a member may not
      const refused = await askVerification(request, user.id, member());
      expect(refused.status, show(refused)).toBe(403);
    });

    test('an already verified email is refused', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const { mail } = await mailedVerification(request, user, self);
      expect((await verify(await browser(playwright), mail.link)).status).toBe(200);
      await expectVerified(request, user.id, true);
      expectRefused(await askVerification(request, user.id, self), 409, 'EMAIL_ALREADY_VERIFIED');
    });

    test('a PAT cannot ask', async ({ playwright, request }) => {
      const { user, self } = await signedIn(playwright, request);
      const minted = await api(request, 'POST', '/api/me/tokens', {
        data: { type: 'personal-access-tokens', attributes: { name: `p5-03-${Date.now()}`, expiresAt: new Date(Date.now() + 3600_000).toISOString() } },
      }, self);
      expect(minted.status, show(minted)).toBe(201);
      const data = isRecord(minted.body.data) ? minted.body.data : {};
      const secret = String(attrs(data).token);
      registerRunSecret(secret);
      undo.add(async () => { await api(request, 'DELETE', `/api/me/tokens/${String(data.id)}`, undefined, self); });
      const before = await mailIds(user.email);
      const refused = await askVerification(request, user.id, { base: env.apiBase, token: secret });
      expect(refused.status, show(refused)).toBe(403);
      expect(await mailArrivedWithin(user.email, before)).toBe(false);
    });
  });
});
