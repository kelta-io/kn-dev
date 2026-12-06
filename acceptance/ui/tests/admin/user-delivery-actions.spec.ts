import { newCapturedContext } from '../../support/ui';
/** Draft P2/17 R15. Proposed roles/text are reviewable UI contracts, not shipped behavior.
 * Actions use shared record-action menus/dialogs in setup MFE; no secret link is rendered.
 * Fixture first-password handoff uses existing real Identity APIs, never a mocked credential.
 */
import { api, apiToken, expect, isRecord, issuerOf, MEMBER, SIGNED_OUT, STORAGE, tenantPath, test, uniqueEmail, waitForContentReady } from '../../support/ui';
import { RecordDetailPage } from '../../support/pages';
import { forSlice } from '../../support/slices';
import { RequestLog } from '../../support/setup-mfe';
import { generatedPassword } from '../../../support/credential-results';
import { registerRunSecret } from '../../../identity/support/run-secrets';

// Fixture credential traffic is secret-bearing. Never retain browser/network artifacts here.
// The final gate must also scan bounded retained evidence using the shared secret collector.
test.use({ trace: 'off', screenshot: 'off', video: 'off' });

// The UI API helper can read a minted saved-state bearer, not just the runner's env token.
test.beforeEach(async ({ page }) => {
  registerRunSecret(apiToken());
  const tokens = await page.context().cookies();
  for (const cookie of tokens) {
    if (/^(?:__Secure-)?kn_rt$/.test(cookie.name) && cookie.value) registerRunSecret(cookie.value);
  }
});

async function noSecretHandoff(page: import('@playwright/test').Page): Promise<void> {
  const hasLink = await page.evaluate(() => {
    const values = [document.documentElement.outerHTML, ...[localStorage, sessionStorage].flatMap(store =>
      Array.from({ length: store.length }, (_, i) => store.getItem(store.key(i) ?? '') ?? ''))];
    return values.flatMap(value => [...value.matchAll(/\/claim#([A-Za-z0-9_-]+)/g)].map(match => match[1]));
  });
  for (const secret of hasLink) registerRunSecret(secret);
  expect(hasLink.length, 'delivery UI must not render or persist a credential URL').toBe(0);
  await expect(page.getByTestId('sign-in-link-url')).toHaveCount(0);
}

async function createTarget(request: import('@playwright/test').APIRequestContext, email: string): Promise<string> {
  const made = await api(request, 'POST', '/api/users', { data: { type: 'users', attributes: { email, firstName: 'Delivery', lastName: 'Acceptance' } } });
  expect(made.status, 'create disposable eligible user').toBe(201);
  expect(isRecord(made.body.data)).toBe(true);
  return String(isRecord(made.body.data) ? made.body.data.id : '');
}

/** Real claim-link API handoff (the setup page no longer offers one) and public claim form;
 * imports no other suite's Playwright runtime. */
async function establishCredential(request: import('@playwright/test').APIRequestContext,
  browser: import('@playwright/test').Browser, id: string, issuer: string): Promise<void> {
  const minted = await request.post(`${issuer}/claim-links`, {
    headers: { Authorization: `Bearer ${apiToken()}`, Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
    data: { data: { type: 'claim-links', attributes: { userId: id } } },
    failOnStatusCode: false,
  });
  expect(minted.status(), 'manual handoff mints a first-password link').toBe(201);
  const document: unknown = await minted.json();
  const data = isRecord(document) && isRecord(document.data) ? document.data : {};
  const raw = isRecord(data.attributes) ? String(data.attributes.url ?? '') : '';
  let token = '';
  let valid = false;
  try {
    const url = new URL(raw);
    token = url.hash.slice(1);
    if (token) registerRunSecret(token);
    valid = `${url.origin}${url.pathname}` === `${issuer}/claim` && url.search === '' && /^[A-Za-z0-9_-]{43}$/.test(token);
  } catch { /* Do not print a malformed credential response in assertion diagnostics. */ }
  expect(valid, 'manual fixture handoff is bound to this UI tenant issuer').toBe(true);
  const password = generatedPassword();
  const recipient = await newCapturedContext(browser, { storageState: SIGNED_OUT });
  try {
    const claim = await recipient.newPage();
    // The real claim.js populates this hidden field from the fragment. Keep that
    // secret out of goto diagnostics, then submit the identical public claim form.
    await claim.goto(`${issuer}/claim`);
    await claim.locator('input[name="token"]').evaluate((input, value) => {
      (input as HTMLInputElement).value = value;
    }, token);
    await claim.locator('input[name="newPassword"]').fill(password);
    await claim.locator('input[name="confirmPassword"]').fill(password);
    const submitted = claim.waitForResponse(response => response.request().method() === 'POST' && response.url() === `${issuer}/claim`);
    await claim.getByRole('button', { name: /^set password$/i }).click();
    expect((await submitted).status(), 'real claim redemption creates the disposable credential').toBe(200);
    await expect(claim.getByText('Your password is set. Sign in with it.', { exact: true })).toBeVisible();
    await expect(claim.locator('input[name="newPassword"]')).toHaveCount(0);
  } finally { await recipient.close(); }
}

test.describe('P2.17 setup delivery actions', forSlice('p2/17'), () => {
  test('explicit invite queues once and displays no credential handoff', async ({ page, request, data }) => {
    const email = uniqueEmail('p217-ui');
    data.trackUser(email);
    const id = await createTarget(request, email);
    const { issuer } = await issuerOf(request);
    const traffic = new RequestLog(page);
    await page.goto(tenantPath(`/users/${id}`));
    const detail = new RecordDetailPage(page);
    await waitForContentReady(page, detail.fieldValues);
    const posts: string[] = [];
    page.on('request', req => { if (req.method() === 'POST' && req.url() === `${issuer}/user-invitations`) posts.push(req.url()); });
    await detail.action(/^invite(?: user)?$|^resend invitation$/i);
    const modal = page.getByRole('dialog', { name: /invit/i });
    await expect(modal).toBeVisible();
    // Opening a dialog is not authorization to mint. Explicit confirmation submits once.
    expect(posts.length).toBe(0);
    const response = page.waitForResponse(res => res.url() === `${issuer}/user-invitations` && res.request().method() === 'POST');
    await modal.getByRole('button', { name: /send invitation|resend invitation/i }).click();
    const result = await response;
    expect(result.status()).toBe(202);
    expect(result.headers()['cache-control']).toContain('no-store');
    const body: unknown = await result.json();
    expect(isRecord(body) && isRecord(body.data) && isRecord(body.data.attributes)).toBe(true);
    const attrs = isRecord(body) && isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};
    expect(Object.keys(attrs).sort()).toEqual(['expiresAt', 'state']);
    expect(attrs.state).toBe('PENDING');
    await expect(modal).toContainText(/queued/i);
    await expect(modal).not.toContainText(/delivered successfully/i);
    expect(posts.length, 'one user submission, no effect or automatic retry mint').toBe(1);
    await noSecretHandoff(page);
    expect(traffic.setup().length, 'administrator action code loads in setup bundle').toBeGreaterThan(0);
  });

  test('transport refusal remains visibly unavailable and preserves the target', async ({ page, request, data }) => {
    const email = uniqueEmail('p217-unavailable');
    data.trackUser(email);
    const id = await createTarget(request, email);
    const { issuer } = await issuerOf(request);
    await page.goto(tenantPath(`/users/${id}`));
    const detail = new RecordDetailPage(page);
    await waitForContentReady(page, detail.fieldValues);
    // Real browser transport fault, before server dispatch; not a fake SMTP acceptance.
    await page.route(`${issuer}/user-invitations`, route => route.abort('connectionfailed'));
    await detail.action(/^invite(?: user)?$|^resend invitation$/i);
    const modal = page.getByRole('dialog', { name: /invit/i });
    await modal.getByRole('button', { name: /send invitation|resend invitation/i }).click();
    await expect(modal.getByRole('alert')).toContainText(/unavailable|could not|failed/i);
    await expect(modal).not.toContainText(/queued|delivered successfully/i);
    await expect(detail.fieldValues).toContainText(email);
    await noSecretHandoff(page);
  });

  test('reset confirmation explains session termination and cancel has no write', async ({ page, request, browser, data }) => {
    const { issuer } = await issuerOf(request);
    const email = uniqueEmail('p217-reset-ui');
    data.trackUser(email);
    const id = await createTarget(request, email);
    await establishCredential(request, browser, id, issuer);
    await page.goto(tenantPath(`/users/${id}`));
    const detail = new RecordDetailPage(page);
    await waitForContentReady(page, detail.fieldValues);
    let resets = 0;
    page.on('request', req => { if (req.method() === 'POST' && req.url() === `${issuer}/admin-password-resets`) resets++; });
    await detail.action(/^reset password$/i);
    const modal = page.getByRole('dialog', { name: /reset password/i });
    await expect(modal).toContainText(/end.*sessions|sign.*out/i);
    expect(resets).toBe(0);
    await modal.getByRole('button', { name: /cancel/i }).click();
    await expect(modal).toHaveCount(0);
    expect(resets).toBe(0);
    await detail.action(/^reset password$/i);
    const response = page.waitForResponse(res => res.url() === `${issuer}/admin-password-resets` && res.request().method() === 'POST');
    await page.getByRole('dialog', { name: /reset password/i }).getByRole('button', { name: /^reset password$|confirm reset/i }).click();
    expect((await response).status()).toBe(202);
    await expect(page.getByRole('dialog', { name: /reset password/i })).toContainText(/queued/i);
    expect(resets).toBe(1);
    await noSecretHandoff(page);
  });
  test('ordinary member cannot expose setup delivery actions or load their bundle', async ({ browser, request, data }) => {
    if (!MEMBER) throw new Error('selected P2/17 UI case requires the ordinary member fixture');
    const email = uniqueEmail('p217-member');
    data.trackUser(email);
    const id = await createTarget(request, email);
    const context = await newCapturedContext(browser, { storageState: STORAGE.member });
    try {
      for (const cookie of await context.cookies()) {
        if (/^(?:__Secure-)?kn_rt$/.test(cookie.name) && cookie.value) registerRunSecret(cookie.value);
      }
      const page = await context.newPage();
      const requests = new RequestLog(page);
      await page.goto(tenantPath(`/users/${id}`));
      await expect(page.getByText('The address is wrong, or you do not have access to this page.', { exact: true })).toBeVisible();
      await expect(page.getByRole('menuitem', { name: /invite|reset password|verification/i })).toHaveCount(0);
      expect(requests.setup(), 'denied setup action must not pull setup MFE').toEqual([]);
      await noSecretHandoff(page);
    } finally { await context.close(); }
  });

});

// Kn-dev spec p5/03 → The account page: the admin's "Send verification email" on the user page.
test.describe('P5.03 setup verification action', forSlice('p5/03'), () => {
  test('an admin sends one verification email for an unverified user, only after the confirm', async ({ page, request, data }) => {
    const email = uniqueEmail('p503-verify-ui');
    data.trackUser(email);
    const id = await createTarget(request, email);
    const { issuer } = await issuerOf(request);
    await page.goto(tenantPath(`/users/${id}`));
    const detail = new RecordDetailPage(page);
    await waitForContentReady(page, detail.fieldValues);
    let posts = 0;
    page.on('request', req => { if (req.method() === 'POST' && req.url() === `${issuer}/email-verifications`) posts++; });
    await detail.action(/^send verification email$/i);
    const modal = page.getByRole('dialog', { name: /verification email/i });
    await expect(modal).toBeVisible();
    await modal.getByRole('button', { name: /cancel/i }).click();
    await expect(modal).toHaveCount(0);
    expect(posts, 'opening and cancelling sends nothing').toBe(0);
    await detail.action(/^send verification email$/i);
    const response = page.waitForResponse(res => res.url() === `${issuer}/email-verifications` && res.request().method() === 'POST');
    await page.getByRole('dialog', { name: /verification email/i }).getByRole('button', { name: /^send verification email$/i }).click();
    const result = await response;
    expect(result.status()).toBe(202);
    const body: unknown = await result.json();
    const attrs = isRecord(body) && isRecord(body.data) && isRecord(body.data.attributes) ? body.data.attributes : {};
    expect(isRecord(body) && isRecord(body.data) ? body.data.type : undefined).toBe('email-verifications');
    expect(Object.keys(attrs).sort()).toEqual(['expiresAt', 'state']);
    await expect(page.getByRole('dialog', { name: /verification email/i })).toContainText(/queued/i);
    expect(posts, 'one user submission, no automatic retry').toBe(1);
    await noSecretHandoff(page);
  });
});
