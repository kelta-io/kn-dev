/**
 * Browser helpers for the flow designer cases (spec p3/13). Not a test file.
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

/** The tenant admin's sign-in name, which is also their email (a scheduled job's `runAs`). */
export function adminLogin(): string {
  return required('UI_USERNAME');
}

/** An absolute URL of a setup route of tenant A: `uiPath('/flows')`. */
export function uiPath(route: string): string {
  return `${required('UI_BASE_URL').replace(/\/+$/, '')}/${required('UI_TENANT_SLUG')}${route}`;
}

/** Signs tenant A's admin in through the shell, as acceptance/ui-runtime's signIn does. */
export async function signIn(page: Page): Promise<void> {
  const username = adminLogin();
  const password = registerSecret(required('UI_PASSWORD'));
  await page.goto(uiPath('/login'));
  const input = page.locator('#username');
  const start = page.getByTestId('login-page').locator('button[type="button"]').first();
  await input.or(start).first().waitFor({ state: 'visible', timeout: 45_000 });
  if (!(await input.isVisible())) await start.click();
  await input.fill(username);
  await page.locator('#password').fill(password);
  await page.locator('#submit').click();
  await expect(page.getByTestId('user-menu-button')).toBeVisible({ timeout: 60_000 });
}
