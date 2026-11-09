/**
 * Browser helpers for the flow designer cases (spec p3/13). Not a test file.
 *
 * Environment, read only by the browser cases:
 *   UI_BASE_URL     the edge's origin, as acceptance/ui-runtime reads it.
 *   UI_TENANT_SLUG  tenant A's slug: the setup screens sit at `<origin>/<slug>/<route>`.
 *   UI_USERNAME     tenant A's admin (the API_TOKEN user), signing in through the shell's real
 *   UI_PASSWORD     OIDC form. The password is registered as a run secret.
 *   UI_SECURE_ORIGINS  as in acceptance/ui-runtime (playwright.config.ts).
 */
import { expect, type Page } from '@playwright/test';

import { registerRunSecret } from '../../support/run-secrets.mjs';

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
  const password = required('UI_PASSWORD');
  registerRunSecret(password);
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
