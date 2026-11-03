/** P2/17 proposed real delivery/redemption contract. Not run against a built implementation. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  adminForMutation, Browser, call, createUser, eventually, getSetting, isRecord, issuerOf,
  newPassword, reach, redeemClaimLink, setUserStatus, signIn, type ApiClient,
} from '../support/identity';
import { invitationMailIds, nextInvitationLink } from '../support/invitation-mail';
import { forSlice } from '../support/slices';

const key = 'identity.auto-invite-on-create';
const values = '/api/admin/setting-values';
async function withAutoInvite(request: APIRequestContext, api: ApiClient, enabled: boolean, run: () => Promise<void>) {
  const before = await call(request, api, 'GET', `${values}?filter%5Bkey%5D=${key}&filter%5Bscope%5D=tenant`);
  expect(before.status, 'read original tenant setting override').toBe(200);
  expect(Array.isArray(before.body.data), 'setting override list').toBe(true);
  const rows = Array.isArray(before.body.data) ? before.body.data.filter(isRecord) : [];
  expect(rows.length, 'at most one tenant override').toBeLessThanOrEqual(1);
  const original = rows[0];
  const oldValue = original && isRecord(original.attributes) ? original.attributes.value : undefined;
  let id = original ? String(original.id) : undefined;
  const write = async (value: unknown) => {
    const result = await call(request, api, id ? 'PATCH' : 'POST', id ? `${values}/${id}` : values, {
      data: { type: 'setting-values', ...(id ? { id } : {}),
        attributes: id ? { value } : { key, scope: 'tenant', value } },
    });
    expect([200, 201], 'write explicit tenant auto-invite setting').toContain(result.status);
    expect(isRecord(result.body.data), 'stored setting has resource id').toBe(true);
    id = String(isRecord(result.body.data) ? result.body.data.id : '');
  };
  try {
    await write(enabled);
    await eventually('configured auto-invite is visible', async () => (await getSetting(request, api, key)) === enabled);
    await run();
  } finally {
    if (original) await write(oldValue);
    else if (id) expect((await call(request, api, 'DELETE', `${values}/${id}`)).status).toBe(204);
  }
}

test.describe('P2.17 actual invitation email', forSlice('p2/17'), () => {
  test('automatic creation mails a first-password link that redeems once and signs in', async ({ request, playwright }) => {
    const api = adminForMutation();
    await withAutoInvite(request, api, true, async () => {
      const user = await createUser(request, api);
      try {
        const issuer = issuerOf(api);
        const link = await nextInvitationLink(user.email, [], issuer);
        expect((await invitationMailIds(user.email)).length, 'one committed create produces one invite').toBe(1);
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
        const secondLink = await nextInvitationLink(user.email, oldIds, issuer);
        expect(firstLink === secondLink, 'resend must rotate the token').toBe(false);
        const browser = await Browser.open(playwright, issuer);
        try {
          expect((await redeemClaimLink(browser, firstLink, newPassword())).page.status, 'superseded token is unusable').toBe(400);
          expect((await redeemClaimLink(browser, secondLink, newPassword())).page.status, 'new emailed token redeems').toBe(200);
        } finally { await browser.dispose(); }
      } finally { expect((await setUserStatus(request, api, user.id, 'INACTIVE')).status).toBe(200); }
    });
  });
});
