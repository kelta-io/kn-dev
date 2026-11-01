/**
 * Kelta Next suite for kn-acceptance `kn/ui/shell/` (spec 11 Serving, Runtime config, Security
 * headers and CSP; C2, C3, C16).
 * Status: not yet run. Environment: see ../../../support.ts.
 */
import { SLUG, UI_BASE_URL, expect, isRecord, requireSlices, tenantPath, test } from '../../../support';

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
    for (const path of ['/', `/${SLUG}/app/home`, `/${SLUG}/login`]) {
      const reply = await request.get(`${UI_BASE_URL}${path}`);
      expect(reply.status(), path).toBe(200);
      const headers = reply.headers();
      const csp = headers['content-security-policy'] ?? '';
      expect(csp, path).toContain("script-src 'self'");
      expect(csp, path).toContain("frame-ancestors 'none'");
      expect(csp, path).toContain("object-src 'none'");
      expect(csp, path).toContain("base-uri 'none'");
      expect(csp, path).not.toContain('unsafe-eval');
      expect(/script-src[^;]*unsafe-inline/.test(csp), `${path}: script-src allows inline`).toBe(false);
      expect(headers['x-content-type-options'], path).toBe('nosniff');
      expect(headers['x-frame-options'], path).toBe('DENY');
      expect(headers['referrer-policy'], path).toBe('strict-origin-when-cross-origin');
      expect(headers['permissions-policy'], path).toBeTruthy();
      expect(headers['content-type'], path).toContain('text/html');
    }
  });

  test('pages run with no CSP violation', async ({ page }) => {
    await page.addInitScript(() => {
      const seen: string[] = [];
      (window as unknown as { accP111Violations: string[] }).accP111Violations = seen;
      document.addEventListener('securitypolicyviolation', (event) => {
        seen.push(`${event.violatedDirective} ${event.blockedURI}`);
      });
    });
    const consoleViolations: string[] = [];
    page.on('console', (message) => {
      if (/Content Security Policy/i.test(message.text())) {
        consoleViolations.push(message.text());
      }
    });

    for (const path of ['/app/home', '/setup', '/collections', '/collections/new', '/resources', '/unauthorized']) {
      await page.goto(tenantPath(path));
      await expect(page.getByRole('heading', { level: 1 })).toBeVisible();
      const violations = await page.evaluate(() => (window as unknown as { accP111Violations: string[] }).accP111Violations);
      expect(violations, path).toEqual([]);
    }
    expect(consoleViolations).toEqual([]);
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
