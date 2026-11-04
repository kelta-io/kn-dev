/** P2/17 proposed real delivery/redemption contract. Not run against a built implementation. */
import { expect, test } from '@playwright/test';
import {
  adminForMutation, Browser, createUser, identityOf, isRecord, issuerOf,
  newPassword, reach, redeemClaimLink, setUserStatus, signIn, optional,
} from '../support/identity';
import { invitationMailIds, nextInvitationLink } from '../support/invitation-mail';
import { withAutoInvite } from '../support/invitation-fixtures';
import { awaitCommittedCreation, awaitSuppressedCreation } from '../support/invitation-work';
import { forSlice } from '../support/slices';

test.describe('P2.17 actual invitation email', forSlice('p2/17'), () => {
  test('OIDC automatic creation commits canonical work and mails a single-use first-password link', async ({ request, playwright }) => {
    const api = adminForMutation();
    if (!api.token) throw new Error('OIDC creation control requires its administrator token');
    const own = await identityOf(request, api.token);
    if (!own.tenantId) throw new Error('OIDC creation control requires its target tenant');
    const tenantId = own.tenantId;
    await withAutoInvite(request, api, true, async () => {
      const user = await createUser(request, api);
      try {
        await awaitCommittedCreation(request, api, user, tenantId);
        const issuer = issuerOf(api);
        const link = await nextInvitationLink(user.email, [], issuer);
        const password = newPassword();
        const browser = await Browser.open(playwright, issuer);
        try {
          const first = await redeemClaimLink(browser, link, password);
          expect(first.page.status, 'emailed invitation sets first password').toBe(200);
          const again = await redeemClaimLink(browser, link, newPassword());
          expect(again.page.status, 'emailed invitation is single use').toBe(400);
          await signIn(browser, {}, { username: user.email, password });
        } finally { await browser.dispose(); }
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });

  test('explicit resend supersedes the actual previous emailed link without returning a secret', async ({ request, playwright }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, true, async () => {
      const user = await createUser(request, api);
      try {
        const issuer = issuerOf(api);
        const firstLink = await nextInvitationLink(user.email, [], issuer);
        const oldIds = await invitationMailIds(user.email);
        const response = await request.post(reach(`${issuer}/user-invitations`, issuer), {
          headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
          data: { data: { type: 'user-invitations', attributes: { userId: user.id } } },
          maxRedirects: 0, failOnStatusCode: false,
        });
        expect(response.status(), 'resend durably accepts an intent').toBe(202);
        expect(response.headers()['cache-control']).toContain('no-store');
        const value: unknown = await response.json();
        expect(isRecord(value), 'JSON:API command result').toBe(true);
        const data = isRecord(value) && isRecord(value.data) ? value.data : {};
        const attrs = isRecord(data.attributes) ? data.attributes : {};
        expect(Object.keys(attrs).sort(), 'command result only has nonsecret intent attributes').toEqual(['expiresAt', 'state']);
        expect(attrs.state).toBe('PENDING');
        const secondLink = await nextInvitationLink(user.email, oldIds, issuer, [firstLink]);
        expect(firstLink === secondLink, 'resend must rotate the token').toBe(false);
        const browser = await Browser.open(playwright, issuer);
        try {
          expect((await redeemClaimLink(browser, firstLink, newPassword())).page.status, 'superseded token is unusable').toBe(400);
          expect((await redeemClaimLink(browser, secondLink, newPassword())).page.status, 'new emailed token redeems').toBe(200);
        } finally { await browser.dispose(); }
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });
  test('automatic invite off suppresses creation mail while an authorized explicit invite still works', async ({ request }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, false, async (setting) => {
      const user = await createUser(request, api);
      try {
        await awaitSuppressedCreation(request, api, user, setting);
        expect((await invitationMailIds(user.email)).length, 'no credential mail after the committed no-send decision').toBe(0);
        const issuer = issuerOf(api);
        const response = await request.post(reach(`${issuer}/user-invitations`, issuer), {
          headers: { Authorization: `Bearer ${api.token}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
          data: { data: { type: 'user-invitations', attributes: { userId: user.id } } },
          maxRedirects: 0, failOnStatusCode: false,
        });
        expect(response.status(), 'auto-invite off does not disable explicit invitation').toBe(202);
        await nextInvitationLink(user.email, [], issuer);
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });

  test('an emailed token is bound to its tenant issuer and remains usable only there', async ({ request, playwright }) => {
    const api = adminForMutation();
    const issuerB = optional('TENANT_B_ISSUER');
    if (!issuerB) throw new Error('P2/17 requires the second tenant issuer fixture');
    const foreignIssuer = issuerB.replace(/\/+$/, '');
    expect(foreignIssuer === issuerOf(api), 'tenant fixture must be distinct').toBe(false);
    await withAutoInvite(request, api, true, async () => {
      const user = await createUser(request, api);
      try {
        const issuer = issuerOf(api);
        const link = await nextInvitationLink(user.email, [], issuer);
        const foreignLink = new URL(`${foreignIssuer}/claim`);
        foreignLink.hash = new URL(link).hash;
        const foreign = await Browser.open(playwright, foreignIssuer);
        try {
          expect((await redeemClaimLink(foreign, foreignLink.toString(), newPassword())).page.status,
            'a second tenant cannot consume the credential token').toBe(400);
        } finally { await foreign.dispose(); }
        const owner = await Browser.open(playwright, issuer);
        try {
          expect((await redeemClaimLink(owner, link, newPassword())).page.status,
            'foreign redemption must not consume the owner token').toBe(200);
        } finally { await owner.dispose(); }
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });

  test('concurrent redemption of one emailed link commits only one password', async ({ request, playwright }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, true, async () => {
      const user = await createUser(request, api);
      try {
        const issuer = issuerOf(api);
        const link = await nextInvitationLink(user.email, [], issuer);
        const left = await Browser.open(playwright, issuer);
        let right: Browser | undefined;
        try {
          right = await Browser.open(playwright, issuer);
          const passwords = [newPassword(), newPassword()];
          const attempts = await Promise.all([
            redeemClaimLink(left, link, passwords[0]),
            redeemClaimLink(right, link, passwords[1]),
          ]);
          expect(attempts.map(attempt => attempt.page.status).sort(), 'one transition wins and the other is consumed').toEqual([200, 400]);
          const winner = attempts[0].page.status === 200 ? 0 : 1;
          // Use a fresh jar: an old session must not conceal which password was stored.
          const fresh = await Browser.open(playwright, issuer);
          try { await signIn(fresh, {}, { username: user.email, password: passwords[winner] }); }
          finally { await fresh.dispose(); }
          expect((await redeemClaimLink(left, link, newPassword())).page.status, 'the losing attempt cannot reopen the consumed link').toBe(400);
        } finally { await Promise.all([left.dispose(), right?.dispose()]); }
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });

});
