/**
 * Browser helpers for the relay page cases (spec p5/12). Not a test file.
 *
 * Environment, read only by the browser cases:
 *   UI_BASE_URL     the edge's origin, as acceptance/ui-runtime reads it.
 *   UI_TENANT_SLUG  tenant A's slug: the setup screens sit at `<origin>/<slug>/<route>`.
 *   UI_USERNAME     tenant A's admin (the API_TOKEN user), signing in through the shell's real
 *   UI_PASSWORD     OIDC form. The password is registered as a run secret.
 *   UI_SECURE_ORIGINS  as in acceptance/ui-runtime (playwright.config.ts).
 *
 * The browser cases take `test` from here: its `context` registers every authentication secret
 * the browser sends or receives (the authorization code, the access, ID and refresh tokens, the
 * session cookies) with the run's secret inventory, as acceptance/ui-runtime's does
 * (../../identity/support/auth-secret-capture.ts). A case that uses only `request` opens no
 * browser.
 */
import { test as base, expect, type Page } from '@playwright/test';

import { captureAuthSecrets } from '../../identity/support/auth-secret-capture';
import { registerSecret } from './run-secrets';

/** `test` whose browser context captures its authentication secrets until the case ends. */
export const test = base.extend({
  context: async ({ context }, use) => {
    const capture = await captureAuthSecrets(context);
    try {
      await use(context);
    } finally {
      await capture.finish();
    }
  },
});

function required(name: string): string {
  const value = process.env[name];
  if (value === undefined || value.trim() === '') {
    throw new Error(`${name} is required for the browser cases (see support/browser.ts)`);
  }
  return value.trim();
}

/** The tenant admin's sign-in name, which is also their email (the test send's default recipient). */
export function adminLogin(): string {
  return required('UI_USERNAME');
}

/** An absolute URL of a route of tenant A: `uiPath("/m/kn-notify/email-relay")`. */
export function uiPath(route: string): string {
  return `${required('UI_BASE_URL').replace(/\/+$/, '')}/${required('UI_TENANT_SLUG')}${route}`;
}

/** Signs tenant A's admin in through the shell, as acceptance/ui-runtime's signIn does. */
export async function signIn(page: Page, as: 'admin' | 'member' = 'admin'): Promise<void> {
  const username = as === 'admin' ? adminLogin() : required('UI_MEMBER_USERNAME');
  const password = registerSecret(required(as === 'admin' ? 'UI_PASSWORD' : 'UI_MEMBER_PASSWORD'));
  // kn-identity answers the form 503 while it is busy; the refused attempt changed nothing, so
  // sign-in starts again, as a person would, backing off 1, 2, then 4 s for five more tries (about
  // 15 s): kn-identity stayed busy for 8 s in gate 43122099218 (all-in-one). Any other answer goes on.
  for (let attempt = 1; ; attempt++) {
    // The login page's own start can meet the same busy 503 at the authorize endpoint (gate
    // 42879191033, all-in-one); the browser then stays on that answer, so sign-in starts again too.
    const busy = page.waitForResponse(reply => reply.request().isNavigationRequest() && reply.status() === 503 &&
      new URL(reply.url()).pathname.endsWith('/oauth2/authorize'), { timeout: 45_000 })
      .then(() => 'busy' as const, () => new Promise<never>(() => undefined));
    await page.goto(uiPath('/login'));
    const input = page.locator('#username');
    const start = page.getByTestId('login-page').locator('button[type="button"]').first();
    const shown = input.or(start).first().waitFor({ state: 'visible', timeout: 45_000 }).then(() => 'shown' as const);
    if ((await Promise.race([shown, busy])) === 'busy' && attempt < 6) {
      shown.catch(() => undefined);
      await new Promise(resolve => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
      continue;
    }
    await shown;
    if (!(await input.isVisible())) await start.click();
    await input.fill(username);
    await page.locator('#password').fill(password);
    const answered = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/login'), { timeout: 60_000 });
    await page.locator('#submit').click();
    if ((await answered).status() !== 503 || attempt === 6) break;
    await new Promise(resolve => setTimeout(resolve, Math.min(1000 * 2 ** (attempt - 1), 4000)));
  }
  await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 60_000 });
}
