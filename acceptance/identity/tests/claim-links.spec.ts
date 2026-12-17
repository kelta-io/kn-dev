/**
 * P1.09a — claim links: first access for a user with no credential (spec:
 * kn-dev/specs/p1/09a-identity-core.md, "Claim links", C19; spec 06 P2 and the review's
 * decisions 1 and 2).
 *
 * Kelta Next suite: runs on Kelta Next only, once slices 06, 08 (the users API: every case
 * creates a user) and 09a land, on kn-dev's test stack (spec §6). Every case needs
 * API_BASE_URL, API_TOKEN and ALLOW_MUTATION=1. The grant-holder cases also need a platform
 * admin. Created users are deactivated at the end (Kelta Next has no user delete). Expiry is a
 * kn-identity integration test with a test clock (the setting's minimum is 300 s). The "a real
 * browser" case needs Playwright's Chromium. Environment: ../support/identity.ts.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  API_SLICES,
  Browser,
  WAITS,
  admin,
  adminForMutation,
  call,
  claimUrlOf,
  createUser,
  env,
  errorCodes,
  eventually,
  formWith,
  gateOnIdentitySlices,
  inChromium,
  isRecord,
  issuerOf,
  mintClaimLink,
  need,
  newPassword,
  optional,
  platform,
  randomToken,
  reach,
  redeemClaimLink,
  setUserStatus,
  signIn,
  uniqueEmail,
  type ApiClient,
  type Form,
} from '../support/identity';
import { wire } from '../../support/wire';

const SET_TEXT = 'Your password is set. Sign in with it.';
const EXPIRED_HEADING = '<h1>Link expired</h1>';

const created: string[] = [];

// review 2026-11-01, finding 11: 10 is not in the gate (the test edge stood in for it until it landed)
gateOnIdentitySlices(...API_SLICES.users);

test.beforeEach(() => {
  adminForMutation();
});

test.afterAll(async ({ request }) => {
  if (admin !== null) {
    for (const id of created) {
      await setUserStatus(request, admin, id, 'INACTIVE');
    }
  }
});

async function newUser(request: APIRequestContext): Promise<{ id: string; email: string }> {
  const user = await createUser(request, admin as ApiClient);
  created.push(user.id);
  return user;
}

async function redeem(playwright: Parameters<typeof Browser.open>[0], url: string, password = newPassword()) {
  const browser = await Browser.open(playwright);
  try {
    return { ...(await redeemClaimLink(browser, url, password)), password };
  } finally {
    await browser.dispose();
  }
}

function expectExpired(page: { status: number; text: string }, label: string): void {
  expect(page.status, label).toBe(400);
  expect(page.text, label).toContain(EXPIRED_HEADING);
}

async function ownTenantId(request: APIRequestContext, api: ApiClient): Promise<string> {
  const result = await call(request, api, 'GET', '/api/tenants');
  expect(result.status, JSON.stringify(result.body)).toBe(200);
  const rows = result.body.data;
  expect(Array.isArray(rows) && rows.length === 1, 'a tenant admin sees its own tenant only').toBe(true);
  return String((rows as Record<string, unknown>[])[0].id);
}

test('a tenant admin mints a link and the user sets a password', async ({ playwright, request }) => {
  const user = await newUser(request);
  const minted = await mintClaimLink(request, admin as ApiClient, user.id);
  // C19: 201, no-store, the URL under the tenant issuer with the token in the fragment
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  expect(minted.headers['cache-control'] ?? '').toContain('no-store');
  const url = new URL(claimUrlOf(minted));
  expect(`${url.origin}${url.pathname}`).toBe(`${env.issuer}/claim`);
  expect(url.search).toBe('');
  expect(url.hash.length).toBeGreaterThanOrEqual(1 + 43); // 32 bytes, base64url
  const data = minted.body.data as Record<string, unknown>;
  const attributes = data.attributes as Record<string, unknown>;
  expect(attributes.userId).toBe(user.id);
  const expiresIn = Date.parse(String(attributes.expiresAt)) - Date.now();
  expect(expiresIn).toBeGreaterThan(5 * 60 * 1000);
  expect(expiresIn).toBeLessThanOrEqual(7 * 24 * 3600 * 1000);

  const { page, form, password } = await redeem(playwright, url.toString());
  // the page itself never carries the token
  expect(form.text).not.toContain(url.hash.slice(1));
  expect(form.headers['cache-control'] ?? '').toContain('no-store');
  expect(form.headers['referrer-policy']).toBe('no-referrer');
  expect(page.status, page.text.slice(0, 300)).toBe(200);
  expect(page.text).toContain(SET_TEXT);

  const browser = await Browser.open(playwright);
  try {
    await signIn(browser, {}, { username: user.email, password });
  } finally {
    await browser.dispose();
  }
});

test('a link works once', async ({ playwright, request }) => {
  const user = await newUser(request);
  const url = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  expect((await redeem(playwright, url)).page.status).toBe(200);
  // replay
  expectExpired((await redeem(playwright, url)).page, 'replay');
  // a user with a credential gets no new link
  const again = await mintClaimLink(request, admin as ApiClient, user.id);
  expect(again.status).toBe(409);
  expect(errorCodes(again)).toContain('CREDENTIAL_EXISTS');
});

test('a newer link revokes the older', async ({ playwright, request }) => {
  const user = await newUser(request);
  const older = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  const newer = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  expectExpired((await redeem(playwright, older)).page, 'older link');
  expect((await redeem(playwright, newer)).page.status).toBe(200);
});

test('a link stops working when the user changes', async ({ playwright, request }) => {
  // after deactivation
  const inactive = await newUser(request);
  const first = claimUrlOf(await mintClaimLink(request, admin as ApiClient, inactive.id));
  expect((await setUserStatus(request, admin as ApiClient, inactive.id, 'INACTIVE')).status).toBe(200);
  expectExpired((await redeem(playwright, first)).page, 'after deactivation');
  // reactivating does not bring the link back
  expect((await setUserStatus(request, admin as ApiClient, inactive.id, 'ACTIVE')).status).toBe(200);
  expectExpired((await redeem(playwright, first)).page, 'after reactivation');

  // after an email change (kn.inval.principal.<userId> revokes it; the redeem check refuses it
  // even before the event arrives)
  const renamed = await newUser(request);
  const second = claimUrlOf(await mintClaimLink(request, admin as ApiClient, renamed.id));
  const patched = await call(request, admin as ApiClient, 'PATCH', `/api/users/${renamed.id}`, {
    data: { type: 'users', id: renamed.id, attributes: { email: uniqueEmail() } },
  });
  expect(patched.status, JSON.stringify(patched.body)).toBe(200);
  expectExpired((await redeem(playwright, second)).page, 'after an email change');
});

test('a mint for a user who is not ACTIVE is refused', async ({ request }) => {
  const user = await newUser(request);
  await setUserStatus(request, admin as ApiClient, user.id, 'INACTIVE');
  const minted = await mintClaimLink(request, admin as ApiClient, user.id);
  expect(minted.status).toBe(400);
  expect(JSON.stringify(minted.body)).not.toContain('/claim#');
});

test('a link of another tenant is refused', async ({ playwright, request }) => {
  const issuerB = need(optional('TENANT_B_ISSUER'), WAITS.tenantB);
  const user = await newUser(request);
  const url = new URL(claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id)));
  // the same token posted through tenant B's issuer
  const elsewhere = new URL(`${issuerB.replace(/\/+$/, '')}/claim`);
  elsewhere.hash = url.hash;
  const browser = await Browser.open(playwright, issuerB.replace(/\/+$/, ''));
  try {
    expectExpired((await redeemClaimLink(browser, elsewhere.toString(), newPassword())).page, 'tenant B issuer');
  } finally {
    await browser.dispose();
  }
  // the link still works where it belongs
  expect((await redeem(playwright, url.toString())).page.status).toBe(200);
});

test('the mint answers CORS without credentials', async ({ request }) => {
  // (spec 11 review 2026-11-01, its X20) The shell's users page mints from the app origin, which
  // differs from the issuer's in production: a preflight, then the POST with a bearer token.
  const origin = need(optional('CORS_ALLOWED_ORIGIN'), WAITS.cors);
  const api = admin as ApiClient;
  const issuer = issuerOf(api);
  const preflight = await request.fetch(reach(`${issuer}/claim-links`, issuer), {
    method: 'OPTIONS',
    headers: {
      Origin: origin,
      'Access-Control-Request-Method': 'POST',
      'Access-Control-Request-Headers': 'authorization, content-type',
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  expect(preflight.status()).toBeLessThan(300);
  expect(preflight.headers()['access-control-allow-origin']).toBe(origin);
  expect((preflight.headers()['access-control-allow-headers'] ?? '').toLowerCase()).toContain('authorization');
  expect(preflight.headers()['access-control-allow-credentials']).toBeUndefined();

  const user = await newUser(request);
  const minted = await mintClaimLink(request, api, user.id, undefined, { Origin: origin });
  expect(minted.status, JSON.stringify(minted.body)).toBe(201);
  expect(minted.headers['access-control-allow-origin']).toBe(origin);
  expect(minted.headers['access-control-allow-credentials']).toBeUndefined();
});

test('a tenant admin cannot mint for another tenant', async ({ request }) => {
  const user = await newUser(request);
  // any tenant id other than the caller's needs the platform-admin grant
  const minted = await mintClaimLink(request, admin as ApiClient, user.id, wire('tnt', '00000000-0000-7000-8000-000000000000'));
  expect(minted.status).toBe(403);
  expect(errorCodes(minted)).toContain('FORBIDDEN');
});

test('the claim page refuses a weak or mismatched password and keeps the link', async ({ playwright, request }) => {
  const user = await newUser(request);
  const url = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  const token = new URL(url).hash.slice(1);
  const browser = await Browser.open(playwright);
  try {
    const mismatch = await redeemClaimLink(browser, url, newPassword(), newPassword());
    expect(mismatch.page.status).toBe(400);
    const again = formWith(mismatch.page, 'newPassword');
    expect(again, 'the form again').not.toBeNull();
    // review 2026-11-01, finding 15: the re-render puts the token back, so the user can retry
    expect((again as Form).hidden.token).toBe(token);
    expect(mismatch.page.headers['cache-control'] ?? '').toContain('no-store');
    const common = await redeemClaimLink(browser, url, 'password');
    expect(common.page.status).toBe(400);
    const short = await redeemClaimLink(browser, url, 'Ab1');
    expect(short.page.status).toBe(400);
    // C32 (review 2026-11-01, finding 10): the seeded minimum is 15 characters
    const fourteen = await redeemClaimLink(browser, url, newPassword().slice(0, 14));
    expect(fourteen.page.status).toBe(400);
  } finally {
    await browser.dispose();
  }
  // C32 (review 2026-11-01, finding 22): the list refuses a whole value only, so a passphrase
  // that holds a listed word is accepted (the list itself is a kn-identity unit test)
  expect((await redeem(playwright, url, 'password horse battery staple')).page.status).toBe(200);
});

test('a token in the query never redeems', async ({ playwright, request }) => {
  const user = await newUser(request);
  const url = new URL(claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id)));
  const token = url.hash.slice(1);
  // review 2026-11-01, finding 15: GET I/claim?token=… is the plain form; the query is ignored
  const page = await request.get(reach(`${url.origin}${url.pathname}?token=${token}`), { failOnStatusCode: false, maxRedirects: 0 });
  expect(page.status()).toBe(200);
  const text = await page.text();
  expect(text).not.toContain(token);
  expect(text).not.toContain(SET_TEXT);
  // the link is still open
  expect((await redeem(playwright, url.toString())).page.status).toBe(200);
});

test('a real browser opens a claim link and sets a password', async ({ playwright, request }) => {
  // review 2026-11-01, finding 5: the claim page's script and form work under its CSP in Chromium
  const user = await newUser(request);
  const url = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  const password = newPassword();
  const run = await inChromium(playwright, async (page) => {
    await page.goto(url);
    // the script copied the token into the form and cleared the fragment
    await expect.poll(() => new URL(page.url()).hash).toBe('');
    await page.locator('input[name="newPassword"]').fill(password);
    await page.locator('input[name="confirmPassword"]').fill(password);
    await page.locator('form [type="submit"]').first().click();
    await page.getByText(SET_TEXT).waitFor({ timeout: 15_000 });
    return page.url();
  });
  expect(run.cspReports).toEqual([]);
  expect(run.result).not.toContain(new URL(url).hash.slice(1));
  const browser = await Browser.open(playwright);
  try {
    await signIn(browser, {}, { username: user.email, password });
  } finally {
    await browser.dispose();
  }
});

test('claim responses are not cached and send no referrer', async ({ playwright, request }) => {
  const user = await newUser(request);
  const minted = await mintClaimLink(request, admin as ApiClient, user.id);
  // review 2026-11-01, finding 25: the mint's 201, and GET and POST I/claim
  expect(minted.headers['cache-control'] ?? '').toContain('no-store');
  expect(minted.headers['referrer-policy']).toBe('no-referrer');
  const browser = await Browser.open(playwright);
  try {
    const failed = await redeemClaimLink(browser, claimUrlOf(minted), newPassword(), newPassword());
    const done = await redeemClaimLink(browser, claimUrlOf(minted), newPassword());
    const expired = await redeemClaimLink(browser, `${env.issuer}/claim#${randomToken(32)}`, newPassword());
    for (const [label, page] of [
      ['GET I/claim', failed.form],
      ['POST I/claim, rule failure', failed.page],
      ['POST I/claim, success', done.page],
      ['POST I/claim, link expired', expired.page],
    ] as const) {
      expect(page.headers['cache-control'] ?? '', label).toContain('no-store');
      expect(page.headers['referrer-policy'], label).toBe('no-referrer');
    }
  } finally {
    await browser.dispose();
  }
});

test('only a platform admin mints for a platform admin', async ({ request }) => {
  const api = need(platform, WAITS.platform);
  const user = await newUser(request);
  const tenantId = await ownTenantId(request, admin as ApiClient);
  const granted = await call(request, api, 'POST', '/api/admin/platform-admins', {
    data: { type: 'platform-admins', attributes: { granteeTenantId: tenantId, granteeUserId: user.id } },
  });
  expect(granted.status, JSON.stringify(granted.body)).toBe(201);
  const grantId = String(isRecord(granted.body.data) ? granted.body.data.id : '');
  try {
    // the review, decision 2: a tenant admin may not start a credential flow for a grant holder
    await eventually('the grant is seen', async () => (await mintClaimLink(request, admin as ApiClient, user.id)).status === 403);
    const byPlatform = await mintClaimLink(request, api, user.id, tenantId);
    expect(byPlatform.status, JSON.stringify(byPlatform.body)).toBe(201);
    expect(new URL(claimUrlOf(byPlatform)).pathname).toBe(`${new URL(env.issuer).pathname}/claim`);
  } finally {
    await call(request, api, 'DELETE', `/api/admin/platform-admins/${grantId}`);
  }
});

test('a link minted by a tenant admin stops working when the user becomes a platform admin', async ({ playwright, request }) => {
  // spec Claim links → Grant holders, claim page step 3 (spec 10 review 2026-11-01): a grant
  // emits no kn.inval.principal event, so the redeem check refuses the link (reason grant-holder)
  const api = need(platform, WAITS.platform);
  const user = await newUser(request);
  const tenantId = await ownTenantId(request, admin as ApiClient);
  const url = claimUrlOf(await mintClaimLink(request, admin as ApiClient, user.id));
  const granted = await call(request, api, 'POST', '/api/admin/platform-admins', {
    data: { type: 'platform-admins', attributes: { granteeTenantId: tenantId, granteeUserId: user.id } },
  });
  expect(granted.status, JSON.stringify(granted.body)).toBe(201);
  const grantId = String(isRecord(granted.body.data) ? granted.body.data.id : '');
  try {
    expectExpired((await redeem(playwright, url)).page, 'tenant admin link after the grant');
    // a platform admin's link still works
    const byPlatform = await mintClaimLink(request, api, user.id, tenantId);
    expect(byPlatform.status, JSON.stringify(byPlatform.body)).toBe(201);
    expect((await redeem(playwright, claimUrlOf(byPlatform))).page.status).toBe(200);
  } finally {
    await call(request, api, 'DELETE', `/api/admin/platform-admins/${grantId}`);
  }
});
