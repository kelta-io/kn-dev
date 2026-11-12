/**
 * The packages page's browser helpers (kn-dev spec p2/36 R23, R24): a real sign-in through the
 * shell and the issuer's form, never an injected session.
 *
 * Environment (only the packages-page cases read it):
 *   UI_USERNAME, UI_PASSWORD  the System Administrator of API_BASE_URL's tenant.
 * The page's origin and slug come from API_BASE_URL.
 */
import { expect, type Page } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { admin } from './api';

function required(name: string): string {
  const value = process.env[name];
  if (value === undefined || value.trim() === '') throw new Error(`${name} is required (see ../README.md)`);
  return value.trim();
}

/** `<origin>/<slug>` of API_BASE_URL, split. */
export function tenantUrl(): { readonly origin: string; readonly slug: string } {
  const url = new URL(admin.base);
  return { origin: url.origin, slug: url.pathname.replace(/^\/+|\/+$/g, '') };
}

export async function signIn(page: Page): Promise<void> {
  const username = required('UI_USERNAME');
  const password = required('UI_PASSWORD');
  registerRunSecret(password);
  const { origin, slug } = tenantUrl();
  // kn-identity answers the form 503 while it is busy; the refused attempt changed nothing, so
  // sign-in starts again, as a person would, backing off 1, 2, then 4 s for five more tries (about
  // 15 s): kn-identity stayed busy for 8 s in gate 43122099218 (all-in-one). Any other answer goes on.
  for (let attempt = 1; ; attempt++) {
    // The login page's own start can meet the same busy 503 at the authorize endpoint (gate
    // 42879191033, all-in-one); the browser then stays on that answer, so sign-in starts again too.
    const busy = page.waitForResponse(reply => reply.request().isNavigationRequest() && reply.status() === 503 &&
      new URL(reply.url()).pathname.endsWith('/oauth2/authorize'), { timeout: 45_000 })
      .then(() => 'busy' as const, () => new Promise<never>(() => undefined));
    await page.goto(`${origin}/${slug}/login`);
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

/** Opens `/setup/packages`, signed in. */
export async function openPackages(page: Page): Promise<void> {
  await signIn(page);
  const { origin, slug } = tenantUrl();
  await page.goto(`${origin}/${slug}/setup/packages`);
  await expect(page.getByTestId('packages-page')).toBeVisible({ timeout: 30_000 });
}
