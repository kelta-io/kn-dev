/** P2/17 approved Q1 administrator-assisted reset (Craig2026-11-03). Runtime case; not deployed evidence. */
import { expect, test } from '@playwright/test';
import {
  adminForMutation, Browser, issuerOf, newPassword, newUser, reach, redeemClaimLink,
  setUserStatus, signInWith, spa, refresh, expectInvalidGrant, refusedAtEdge, showsForm,
  authorizeUrl, defaultParams, newVerifier, runAuthorize, getDiscovery, formWith, isRecord,
} from '../support/sessions';
import { invitationMailIds, nextInvitationLink } from '../support/invitation-mail';
import { withAutoInvite } from '../support/invitation-fixtures';
import { forSlice } from '../support/slices';

test('P2.17 admin reset revokes both sessions and refresh grants, then emailed link sets a new password once', forSlice('p2/17'), async ({ request, playwright }) => {
  const api = adminForMutation();
  if (!spa) throw new Error('P2/17 reset acceptance requires the configured refresh-token client');
  const client = spa;
  await withAutoInvite(request, api, false, async () => {
    const user = await newUser(playwright, request, api);
    const issuer = issuerOf(api);
    const browsers: Browser[] = [];
    const open = async () => {
      const browser = await Browser.open(playwright, issuer);
      browsers.push(browser);
      return browser;
    };
    try {
      const here = await open();
      const there = await open();
      const recipient = await open();
      const credentials = { username: user.email, password: user.password };
      const mine = await signInWith(here, client, credentials);
      const theirs = await signInWith(there, client, credentials);
      expect(typeof mine.refreshToken, 'first session owns a refresh grant').toBe('string');
      expect(typeof theirs.refreshToken, 'second session owns a refresh grant').toBe('string');
      const priorMail = await invitationMailIds(user.email);
      const reset = await request.post(reach(`${issuer}/admin-password-resets`, issuer), {
        headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
        data: { data: { type: 'admin-password-resets', attributes: { userId: user.id } } },
        maxRedirects: 0, failOnStatusCode: false,
      });
      expect(reset.status(), 'administrator durably initiates reset').toBe(202);
      expect(reset.headers()['cache-control']).toContain('no-store');
      const document: unknown = await reset.json();
      const data = isRecord(document) && isRecord(document.data) ? document.data : {};
      const attributes = isRecord(data.attributes) ? data.attributes : {};
      expect(Object.keys(attributes).sort(), 'reset response exposes only nonsecret intent metadata').toEqual(['expiresAt', 'state']);
      expect(attributes.state).toBe('PENDING');
      expectInvalidGrant(await refresh(request, client.clientId, mine.refreshToken as string, {}, issuer));
      expectInvalidGrant(await refresh(request, client.clientId, theirs.refreshToken as string, {}, issuer));
      await refusedAtEdge(request, mine.accessToken);
      await refusedAtEdge(request, theirs.accessToken);
      expect(await showsForm(here, client), 'first browser session ended').toBe(true);
      expect(await showsForm(there, client), 'second browser session ended').toBe(true);
      const { document: discovery } = await getDiscovery(recipient.request, issuer);
      const params = defaultParams(newVerifier(), { clientId: client.clientId, redirectUri: client.redirectUri });
      const forced = await runAuthorize(recipient, authorizeUrl(discovery, params), client.redirectUri, credentials);
      expect(forced.callback === null, 'old password cannot issue an ordinary authorization code after admin reset').toBe(true);
      expect(forced.last.status, 'old password reaches forced change').toBe(200);
      const ticket = formWith(forced.last, 'newPassword');
      expect(ticket !== null, 'force-change form is required').toBe(true);
      expect(ticket?.inputs.includes('currentPassword'), 'forced change still verifies the previous password').toBe(true);
      const link = await nextInvitationLink(user.email, priorMail, issuer);
      const next = newPassword();
      expect((await redeemClaimLink(recipient, link, next)).page.status, 'reset link replaces existing credential').toBe(200);
      expect((await redeemClaimLink(recipient, link, newPassword())).page.status, 'reset link is single use').toBe(400);
      if (!ticket) throw new Error('forced-change form missing');
      const stale = newPassword();
      const obsolete = await recipient.postForm(ticket.action, {
        ...ticket.hidden, currentPassword: user.password, newPassword: stale, confirmPassword: stale,
      });
      // Existing invalid forced forms may rerender200 or report expired400. The required
      // security outcome is no new session/grant and no overwrite of the committed password.
      expect([200, 400], 'obsolete forced form is refused or rerendered without redirect').toContain(obsolete.status);
      expect(obsolete.headers.location === undefined, 'stale form cannot redirect an authorization code').toBe(true);
      expect(await showsForm(recipient, client), 'stale form cannot create an authenticated browser session').toBe(true);
      const fresh = await open();
      await signInWith(fresh, client, { username: user.email, password: next });
      // A completed reset cannot restore any pre-reset grant.
      expectInvalidGrant(await refresh(request, client.clientId, mine.refreshToken as string, {}, issuer));
    } finally {
      const cleanup = await Promise.allSettled([
        ...browsers.map(browser => browser.dispose()),
        setUserStatus(request, api, user.id, 'INACTIVE').then(result => {
          expect(result.status, 'deactivate owned reset test user').toBe(200);
        }),
      ]);
      expect(cleanup.every(result => result.status === 'fulfilled'), 'every browser and owned user cleanup succeeds').toBe(true);
    }
  });
});
