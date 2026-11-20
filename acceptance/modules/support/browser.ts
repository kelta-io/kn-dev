/**
 * Browser helpers for the module UI cases (spec p4/08). Not a test file.
 *
 * Environment, read only by the browser cases:
 *   UI_BASE_URL          the edge's origin, as acceptance/ui-runtime reads it.
 *   UI_TENANT_SLUG       tenant A's slug: pages sit at `<origin>/<slug>/<route>`.
 *   UI_USERNAME          tenant A's admin (the API_TOKEN user), signing in through the shell's
 *   UI_PASSWORD          real OIDC form. The password is registered as a run secret.
 *   UI_MEMBER_USERNAME   optional: tenant A's member (the MEMBER_TOKEN user); the member case
 *   UI_MEMBER_PASSWORD   skips without both.
 *   UI_SECURE_ORIGINS    as in acceptance/ui-runtime (playwright.config.ts).
 *   UI_PLATFORM_TENANT_SLUG  optional (spec p4/09): the platform admin's tenant (the PLATFORM_TOKEN
 *   UI_PLATFORM_USERNAME     user's) and its sign-in; the registry pages' cases skip without all
 *   UI_PLATFORM_PASSWORD     three.
 *
 * The browser cases take `test` from here: the suite's `test` (support/test.ts, with the module
 * fixture), whose `context` also registers every authentication secret the browser sends or
 * receives with the run's secret inventory, as acceptance/automation's does
 * (../../identity/support/auth-secret-capture.ts).
 */
import { expect, type Page } from '@playwright/test';

import { captureAuthSecrets } from '../../identity/support/auth-secret-capture';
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

/** True when the member's sign-in is set. */
export function memberConfigured(): boolean {
  return optional('UI_MEMBER_USERNAME') !== null && optional('UI_MEMBER_PASSWORD') !== null;
}

/** True when the platform admin's sign-in is set (spec p4/09's registry pages). */
export function platformBrowserConfigured(): boolean {
  return (
    optional('UI_PLATFORM_TENANT_SLUG') !== null && optional('UI_PLATFORM_USERNAME') !== null && optional('UI_PLATFORM_PASSWORD') !== null
  );
}

/** An absolute URL of a page of tenant A: `uiPath('/app/views/x')`. */
export function uiPath(route: string): string {
  return `${required('UI_BASE_URL').replace(/\/+$/, '')}/${required('UI_TENANT_SLUG')}${route}`;
}

/** An absolute URL of a page of the platform admin's tenant (spec p4/09). */
export function platformUiPath(route: string): string {
  return `${required('UI_BASE_URL').replace(/\/+$/, '')}/${required('UI_PLATFORM_TENANT_SLUG')}${route}`;
}

/** A view's page (spec p2/29: `/app/views/:view`). */
export function viewPath(view: string): string {
  return uiPath(`/app/views/${encodeURIComponent(view)}`);
}

/** Signs tenant A's admin (or, with `member`, its member) in through the shell, as acceptance/ui-runtime's signIn does. */
export async function signIn(page: Page, member = false): Promise<void> {
  await signInAs(page, member ? 'UI_MEMBER_' : 'UI_', uiPath('/login'));
}

/** Signs the platform admin in to their own tenant's shell (spec p4/09; `UI_PLATFORM_*`). */
export async function signInPlatform(page: Page): Promise<void> {
  await signInAs(page, 'UI_PLATFORM_', platformUiPath('/login'));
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

/** Every request URL the page makes from now on, as absolute URLs. */
export function recordRequests(page: Page): string[] {
  const urls: string[] = [];
  page.on('request', (request) => urls.push(request.url()));
  return urls;
}

/**
 * Every request URL from now on that reached the network: one that got a response. Chromium emits
 * a `request` event for a load its CSP then blocks (it fails with no response), so a check that
 * nothing left the page counts responses, not requests.
 */
export function recordResponses(page: Page): string[] {
  const urls: string[] = [];
  page.on('response', (response) => urls.push(response.url()));
  return urls;
}

/** Every Content-Security-Policy violation the page reports from now on (`securitypolicyviolation`). */
export async function recordCspViolations(page: Page): Promise<() => Promise<string[]>> {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (globalThis as unknown as { __accCsp: string[] }).__accCsp = seen;
    document.addEventListener('securitypolicyviolation', (event) => {
      seen.push(`${event.violatedDirective} ${event.blockedURI}`);
    });
  });
  return () => page.evaluate(() => (globalThis as unknown as { __accCsp?: string[] }).__accCsp ?? []);
}
