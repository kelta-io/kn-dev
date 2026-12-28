/**
 * Browser helpers for the portal and setup page cases (spec p6/01 C10). Not a test file. A copy of
 * acceptance/modules/support/browser.ts's sign-in, since a suite must not import another suite's
 * Playwright files.
 *
 * Environment, read only by the browser cases:
 *   UI_BASE_URL          the edge's origin, as acceptance/ui-runtime reads it.
 *   UI_TENANT_SLUG       tenant A's slug: pages sit at `<origin>/<slug>/<route>`.
 *   UI_USERNAME          tenant A's admin (the API_TOKEN user), signing in through the shell's
 *   UI_PASSWORD          real OIDC form. The password is registered as a run secret.
 *   UI_PORTAL_USER_ID    optional: the id of a tenant A `PORTAL` user with an email. A portal user
 *                        holds no password (spec p5/10): the case signs it in by magic link,
 *                        reading the mail from MAILPIT_URL, and gives its profile the C10 member
 *                        grants for the case. The portal member cases skip without both.
 *   MAILPIT_URL          the stack's Mailpit API, where the magic link arrives.
 *   UI_SECURE_ORIGINS    as in acceptance/ui-runtime (playwright.config.ts).
 */
import { expect, type APIRequestContext, type Page } from '@playwright/test';

import { captureAuthSecrets } from '../../identity/support/auth-secret-capture';
import { admin, call, isRecord, resourceOf, resourcesOf, show, type Resource } from './api';
import { registerSecret } from './run-secrets';
import { test as moduleTest } from './test';

/** `test` with the module fixture, whose browser context captures its authentication secrets. */
export const test = moduleTest.extend({
  context: async ({ context }, use) => {
    const capture = await captureAuthSecrets(context);
    try {
      await use(context);
    } finally {
      await capture.finish();
    }
  },
});

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function required(name: string): string {
  const value = optional(name);
  if (value === null) throw new Error(`${name} is required for the browser cases (see support/browser.ts)`);
  return value;
}

/** True when the browser cases' variables are set. */
export function browserConfigured(): boolean {
  return optional('UI_BASE_URL') !== null && optional('UI_TENANT_SLUG') !== null && optional('UI_USERNAME') !== null && optional('UI_PASSWORD') !== null;
}

/** True when the portal member's magic-link sign-in is set. */
export function portalConfigured(): boolean {
  return optional('UI_PORTAL_USER_ID') !== null && optional('MAILPIT_URL') !== null;
}

/** Tenant A's PORTAL user (`UI_PORTAL_USER_ID`), read as the admin; asserts it has an email. */
export async function portalUser(request: APIRequestContext): Promise<Resource> {
  const found = await call(request, admin, 'GET', `/api/users/${encodeURIComponent(required('UI_PORTAL_USER_ID'))}`);
  expect(found.status, show(found)).toBe(200);
  const user = resourceOf(found);
  expect(user.attributes.userType, 'UI_PORTAL_USER_ID names a PORTAL user').toBe('PORTAL');
  expect(typeof user.attributes.email, 'the portal user has an email').toBe('string');
  return user;
}

/** An absolute URL of a page of tenant A: `uiPath('/app/views/x')`. */
export function uiPath(route: string): string {
  return `${required('UI_BASE_URL').replace(/\/+$/, '')}/${required('UI_TENANT_SLUG')}${route}`;
}

/** A view's page (spec p2/29: `/app/views/:view`). */
export function viewPath(view: string): string {
  return uiPath(`/app/views/${encodeURIComponent(view)}`);
}

/** Signs tenant A's admin in through the shell, as acceptance/ui-runtime's signIn does. */
export async function signIn(page: Page): Promise<void> {
  await signInAs(page, 'UI_', uiPath('/login'));
}

const MAGIC_LINK = 'magic-link';

/**
 * Makes tenant A's `magic-link` method enabled and offered to every PORTAL user (spec p5/10), as
 * the admin; returns what puts it back.
 */
export async function offerMagicLink(request: APIRequestContext): Promise<() => Promise<void>> {
  const wanted = { enabled: true, userTypes: ['PORTAL'], profiles: null };
  const found = await call(request, admin, 'GET', `/api/auth-methods?filter[name][eq]=${MAGIC_LINK}`);
  expect(found.status, show(found)).toBe(200);
  const existing = resourcesOf(found)[0];
  if (existing === undefined) {
    const created = await call(request, admin, 'POST', '/api/auth-methods', {
      data: { type: 'auth-methods', attributes: { name: MAGIC_LINK, kind: MAGIC_LINK, position: 200, ...wanted } },
    });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    return async () => {
      await call(request, admin, 'DELETE', `/api/auth-methods/${id}`);
    };
  }
  const before = existing.attributes;
  const patch = (attributes: Record<string, unknown>) =>
    call(request, admin, 'PATCH', `/api/auth-methods/${existing.id}`, { data: { type: 'auth-methods', id: existing.id, attributes } });
  const changed = await patch(wanted);
  expect(changed.status, show(changed)).toBe(200);
  return async () => {
    await patch({ enabled: before.enabled, userTypes: before.userTypes, profiles: before.profiles ?? null });
  };
}

/** The ids of the mails Mailpit holds for `to`, read with Node's fetch so no mail enters a trace. */
export async function mailIds(to: string): Promise<string[]> {
  const base = required('MAILPIT_URL').replace(/\/+$/, '');
  const response = await fetch(`${base}/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`, { signal: AbortSignal.timeout(10_000) });
  expect(response.status, 'the Mailpit search').toBe(200);
  const body: unknown = await response.json();
  const messages = isRecord(body) && Array.isArray(body.messages) ? body.messages.filter(isRecord) : [];
  return messages.map((message) => String(message.ID));
}

/** Waits for a new mail to `to` (not in `before`) holding a sign-in link; registers its token; returns the link. */
async function nextSignInLink(to: string, before: readonly string[]): Promise<string> {
  const base = required('MAILPIT_URL').replace(/\/+$/, '');
  const seen = new Set(before);
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    for (const id of await mailIds(to)) {
      if (seen.has(id)) continue;
      seen.add(id);
      const response = await fetch(`${base}/api/v1/message/${encodeURIComponent(id)}`, { signal: AbortSignal.timeout(10_000) });
      expect(response.status, 'the Mailpit read').toBe(200);
      const message: unknown = await response.json();
      const text = isRecord(message) ? String(message.Text ?? '') : '';
      const link = text.match(/https?:\/\/[^\s<>"']+\/magic-link\/continue#[A-Za-z0-9_-]{43}/)?.[0];
      if (link === undefined) continue;
      registerSecret(link.slice(link.indexOf('#') + 1));
      return link;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error('no sign-in mail arrived within 60 s');
}

/**
 * Signs tenant A's PORTAL user (`UI_PORTAL_USER_ID`) in through the shell by magic link (spec
 * p5/10: a portal user holds no password): offers tenant A's `magic-link` method to PORTAL users,
 * asks for a link on the sign-in page, reads it from Mailpit and opens it in the same browser.
 * Returns what puts the method back.
 */
export async function signInPortal(page: Page, request: APIRequestContext): Promise<() => Promise<void>> {
  const email = String((await portalUser(request)).attributes.email);
  const restore = await offerMagicLink(request);
  try {
    const field = page.locator(`#method-${MAGIC_LINK}-email`);
    // The method reaches each kn-identity replica through its ConfigChanged handler (rule 3): a
    // sign-in page from a replica that has not run it yet offers no magic link, so start again.
    const deadline = Date.now() + 30_000;
    for (;;) {
      await page.goto(uiPath('/login'));
      const shown = await field.waitFor({ state: 'visible', timeout: 10_000 }).then(() => true, () => false);
      if (shown) break;
      if (Date.now() > deadline) throw new Error('the sign-in page never offered the magic-link method');
    }
    const before = await mailIds(email);
    await field.fill(email);
    await page.locator(`#method-${MAGIC_LINK}-submit`).click();
    await expect(page.locator('#magic-link-sent')).toBeVisible({ timeout: 30_000 });
    await page.goto(await nextSignInLink(email, before));
    await page.locator('#magic-link-continue').click();
    // Spec p5/10 redeem step 4: without the pending request in this browser, the "Continue as" page.
    const confirm = page.locator('#magic-link-confirm');
    const signedIn = page.getByTestId('user-menu-button');
    await expect(confirm.or(signedIn).first()).toBeVisible({ timeout: 60_000 });
    if (await confirm.isVisible()) await page.locator('#magic-link-continue').click();
    await expect(signedIn).toBeVisible({ timeout: 60_000 });
  } catch (error) {
    await restore();
    throw error;
  }
  return restore;
}

async function signInAs(page: Page, prefix: string, loginUrl: string): Promise<void> {
  const username = required(`${prefix}USERNAME`);
  const password = registerSecret(required(`${prefix}PASSWORD`));
  // kn-identity answers the form 503 while it is busy; the refused attempt changed nothing, so
  // sign-in starts again, as a person would, backing off 1, 2, then 4 s for five more tries (about
  // 15 s): kn-identity stayed busy for 8 s in gate 43122099218 (all-in-one). Any other answer goes on.
  for (let attempt = 1; ; attempt++) {
    // The login page's own start can meet the same busy 503 at the authorize endpoint (gate
    // 42879191033, all-in-one); the browser then stays on that answer, so sign-in starts again too.
    const busy = page
      .waitForResponse(
        (reply) =>
          reply.request().isNavigationRequest() && reply.status() === 503 && new URL(reply.url()).pathname.endsWith('/oauth2/authorize'),
        { timeout: 45_000 },
      )
      .then(
        () => 'busy' as const,
        () => new Promise<never>(() => undefined),
      );
    await page.goto(loginUrl);
    const input = page.locator('#username');
    const start = page.getByTestId('login-page').locator('button[type="button"]').first();
    const shown = input
      .or(start)
      .first()
      .waitFor({ state: 'visible', timeout: 45_000 })
      .then(() => 'shown' as const);
    if ((await Promise.race([shown, busy])) === 'busy' && attempt < 6) {
      shown.catch(() => undefined);
      await new Promise((resolve) => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
      continue;
    }
    await shown;
    if (!(await input.isVisible())) await start.click();
    await input.fill(username);
    await page.locator('#password').fill(password);
    const answered = page.waitForResponse(
      (reply) => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/login'),
      { timeout: 60_000 },
    );
    await page.locator('#submit').click();
    if ((await answered).status() !== 503 || attempt === 6) break;
    await new Promise((resolve) => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
  }
  await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 60_000 });
}

