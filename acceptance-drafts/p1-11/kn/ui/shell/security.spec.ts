/**
 * Kelta Next suite for kn-acceptance `kn/ui/shell/` (spec 11 Serving, Runtime config, Security
 * headers and CSP; C2, C3, C16, C25).
 * Status: not yet run. Environment: see ../../../support.ts.
 */
import type { Page } from '@playwright/test';
import {
  ADMIN,
  SIGNED_OUT,
  SLUG,
  UI_BASE_URL,
  WAITS,
  confirmDialog,
  dialog,
  expect,
  isRecord,
  issuerOf,
  refreshCookieName,
  requireSlices,
  runsWhen,
  signInThroughForm,
  slicesBuilt,
  tenantPath,
  test,
} from '../../../support';
import { CollectionWizardPage, CollectionsListPage, RecordDetailPage, RecordFormPage } from '../pages';

/** Collects CSP violations (the event and the console) from the next navigation on. */
async function watchCsp(page: Page): Promise<() => Promise<string[]>> {
  await page.addInitScript(() => {
    const seen: string[] = [];
    (window as unknown as { accP111Violations: string[] }).accP111Violations = seen;
    document.addEventListener('securitypolicyviolation', (event) => {
      seen.push(`${event.violatedDirective} ${event.blockedURI}`);
    });
  });
  const fromConsole: string[] = [];
  page.on('console', (message) => {
    if (/Content Security Policy|Trusted Type/i.test(message.text())) {
      fromConsole.push(message.text());
    }
  });
  return async () => {
    const fromPage = await page
      .evaluate(() => (window as unknown as { accP111Violations?: string[] }).accP111Violations ?? [])
      .catch(() => [] as string[]);
    return [...fromPage, ...fromConsole];
  };
}

/** The directive `name` of a CSP header, split into its sources. */
function directive(csp: string, name: string): string[] {
  const found = csp
    .split(';')
    .map((part) => part.trim().split(/\s+/))
    .find((parts) => parts[0] === name);
  return found === undefined ? [] : found.slice(1);
}

test.describe('Shell serving and headers', () => {
  requireSlices();

  test('config.json is served and matches its schema', async ({ request }) => {
    const reply = await request.get(`${UI_BASE_URL}/ui/shell/config.json`);
    expect(reply.status()).toBe(200);
    expect(reply.headers()['cache-control']).toContain('no-cache');
    const body = (await reply.json()) as unknown;
    expect(isRecord(body)).toBe(true);
    const config = body as Record<string, unknown>;
    // shell-config.v1: exactly these three strings (spec §7).
    expect(Object.keys(config).sort()).toEqual(['clientId', 'issuerBase', 'version']);
    expect(String(config.issuerBase)).toMatch(/^https?:\/\/[^/?#@]+(\/[^?#]*[^/?#])?$/);
    expect(typeof config.clientId).toBe('string');
    expect(typeof config.version).toBe('string');
  });

  test('the shell calls the API on its own origin', async ({ page }) => {
    const apiOrigins = new Set<string>();
    page.on('request', (req) => {
      const url = new URL(req.url());
      if (url.pathname.includes('/api/')) {
        apiOrigins.add(url.origin);
      }
    });
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByTestId('user-menu-button')).toBeVisible();

    expect([...apiOrigins]).toEqual([new URL(UI_BASE_URL).origin]);
  });

  test('the shell carries the shell profile', async ({ request }) => {
    const { origin: issuerOrigin } = await issuerOf(request);
    for (const path of ['/', `/${SLUG}/app/home`, `/${SLUG}/login`]) {
      const reply = await request.get(`${UI_BASE_URL}${path}`);
      expect(reply.status(), path).toBe(200);
      const headers = reply.headers();
      const csp = headers['content-security-policy'] ?? '';
      expect(directive(csp, 'script-src'), path).toEqual(["'self'"]);
      expect(csp, path).toContain("frame-ancestors 'none'");
      expect(csp, path).toContain("object-src 'none'");
      expect(csp, path).toContain("base-uri 'none'");
      expect(csp, path).not.toContain('unsafe-eval');
      // (review 2026-11-01, finding 1) connect-src names the issuer origin, filled in by the
      // edge from its KELTA_AUTH_ISSUER_URI (spec 10 X15); no placeholder is left.
      expect(directive(csp, 'connect-src'), path).toEqual(expect.arrayContaining(["'self'", issuerOrigin]));
      // (spec 09b finding 17) sign-out is a POST form to the issuer's end-session endpoint.
      expect(directive(csp, 'form-action'), path).toEqual(expect.arrayContaining(["'self'", issuerOrigin]));
      expect(csp, path).not.toContain('{issuerOrigin}');
      // (finding 7) Trusted Types, enforced in Phase 1.
      expect(directive(csp, 'require-trusted-types-for'), path).toEqual(["'script'"]);
      expect(directive(csp, 'trusted-types'), path).toEqual(['default']);
      expect(headers['x-content-type-options'], path).toBe('nosniff');
      expect(headers['x-frame-options'], path).toBe('DENY');
      expect(headers['referrer-policy'], path).toBe('no-referrer');
      expect(headers['cross-origin-opener-policy'], path).toBe('same-origin');
      expect(headers['permissions-policy'], path).toBeTruthy();
      expect(headers['content-type'], path).toContain('text/html');
    }
  });

  test('pages run with no CSP violation', async ({ page, data }) => {
    // (review 2026-11-01, finding 7) Beyond each page, it opens the components that insert
    // styles or write an HTML sink on the core pages: the field dialog, a delete confirmation,
    // the reference combobox and a toast. Select is checked by kn-sdk-web's Ladle run under the
    // same CSP (no Phase 1 page uses it).
    test.skip(!slicesBuilt('07'), runsWhen('07'));
    test.setTimeout(180_000);
    const violations = await watchCsp(page);
    const target = await data.titledCollection();
    const referring = await data.defineCollection({
      displayField: 'title',
      fields: [
        { name: 'title', displayName: 'Title', type: 'STRING', required: true },
        { name: 'link', displayName: 'Link', type: 'LOOKUP', referenceTarget: target.name },
      ],
    });
    await data.createRecord(target, { title: 'Reference target' });
    const doomed = await data.createRecord(target, { title: 'To delete' });

    for (const path of ['/app/home', '/setup', '/collections', '/resources', '/unauthorized']) {
      await page.goto(tenantPath(path));
      await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
      expect(await violations(), path).toEqual([]);
    }

    // The field dialog.
    const wizard = new CollectionWizardPage(page);
    await wizard.goto();
    await wizard.fillBasics({ displayName: 'Csp Check', name: 'acc_p111_csp_check' });
    await wizard.nextButton.click();
    await wizard.addFieldButton.click();
    await expect(dialog(page)).toBeVisible();
    await page.keyboard.press('Escape');
    expect(await violations(), 'field dialog').toEqual([]);

    // A delete confirmation, dismissed.
    const list = new CollectionsListPage(page);
    await list.goto();
    await list.nameFilter.fill(target.name);
    await expect(list.rows).toHaveCount(1);
    await page.getByTestId('delete-button-0').click();
    await expect(page.getByRole('alertdialog')).toBeVisible();
    await page.keyboard.press('Escape');
    expect(await violations(), 'delete confirmation').toEqual([]);

    // The reference combobox, open with its options.
    const form = new RecordFormPage(page);
    await form.gotoNew(referring.name);
    await page.getByTestId('field-link').click();
    await page.getByTestId('field-link').fill('Reference');
    await expect(page.getByRole('option', { name: /Reference target/ })).toBeVisible();
    await page.keyboard.press('Escape');
    expect(await violations(), 'reference combobox').toEqual([]);

    // A toast: deleting a record shows "Record deleted".
    const detail = new RecordDetailPage(page);
    await detail.goto(target.name, doomed);
    await detail.delete();
    await confirmDialog(page);
    await expect(page.getByRole('status').filter({ hasText: 'Record deleted' })).toBeVisible();
    expect(await violations(), 'toast').toEqual([]);
  });

  test('sign-in works with the issuer on its own origin', async ({ browser, request }) => {
    // (review 2026-11-01, finding 1) The gate's split topology: the app on one loopback host
    // name, the issuer on a sibling (same-site), so the CSP, CORS and the refresh cookie are
    // exercised as in production.
    const { origin: issuerOrigin, issuer } = await issuerOf(request);
    test.skip(issuerOrigin === new URL(UI_BASE_URL).origin, WAITS.splitTopology);
    test.setTimeout(120_000);
    const context = await browser.newContext({ storageState: SIGNED_OUT });
    const page = await context.newPage();
    const violations = await watchCsp(page);
    const visited = new Set<string>();
    page.on('framenavigated', (frame) => {
      if (frame === page.mainFrame()) {
        visited.add(new URL(frame.url()).origin);
      }
    });

    await signInThroughForm(page, ADMIN);

    expect([...visited]).toEqual(expect.arrayContaining([issuerOrigin, new URL(UI_BASE_URL).origin]));
    expect(new URL(page.url()).origin).toBe(new URL(UI_BASE_URL).origin);
    await expect(page.getByTestId('user-menu-button')).toBeVisible();
    expect(await violations()).toEqual([]);
    if (slicesBuilt('09b')) {
      const cookies = await context.cookies(`${issuer}/oauth2/token`);
      expect(cookies.map((cookie) => cookie.name)).toContain(refreshCookieName(issuer));
    }
    await context.close();
  });

  test('a failed entry script shows the static notice', async ({ page }) => {
    // (review 2026-11-01, finding 12) The notice is in index.html, revealed by CSS after 15 s.
    test.setTimeout(90_000);
    await page.route('**/ui/shell/assets/**/*.js', (route) => route.fulfill({ status: 503, body: '' }));
    await page.goto(tenantPath('/app/home'));
    await expect(page.getByText('Kelta could not start. Reload the page.')).toBeVisible({ timeout: 30_000 });
  });

  test('assets are immutable, index.html is not cached', async ({ request }) => {
    const index = await request.get(`${UI_BASE_URL}/${SLUG}/app/home`);
    expect(index.headers()['cache-control']).toContain('no-cache');
    const html = await index.text();
    // No inline script (spec Serving): every script has a src under /ui/shell/assets/.
    expect(html).not.toMatch(/<script(?![^>]*\bsrc=)[^>]*>/i);
    const scripts = [...html.matchAll(/<script[^>]*\bsrc="([^"]+)"/gi)].map((match) => match[1]);
    expect(scripts.length).toBeGreaterThan(0);
    for (const src of scripts) {
      expect(src).toMatch(/^\/ui\/shell\/assets\//);
      const asset = await request.get(`${UI_BASE_URL}${src}`);
      expect(asset.status(), src).toBe(200);
      expect(asset.headers()['cache-control'], src).toContain('immutable');
      expect(asset.headers()['content-type'], src).toContain('javascript');
    }
  });

  test('a missing asset is 404', async ({ request }) => {
    const reply = await request.get(`${UI_BASE_URL}/ui/shell/assets/acc-p111-missing-00000000.js`);
    expect(reply.status()).toBe(404);
    // Never the shell's index.html (spec C16): a module import of HTML fails obscurely.
    expect(await reply.text()).not.toMatch(/<script[^>]*src="\/ui\/shell\/assets\//i);
  });
});
