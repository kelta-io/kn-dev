/**
 * P5/02 tenant sign-in pages: kn-identity draws every tenant page from the tenant's sign-in methods,
 * theme and copy (specs/p5/02-sign-in-methods.md → Tenant pages, §2 R1–R4, R8, §3 C6–C11, C15,
 * C16). HTTP through the edge, plus Chromium for the browser case. Kelta Next only.
 */
import { chromium, expect, test } from '@playwright/test';
import {
  activateTheme, api, attrs, authorizeUrl, changeRow, customizer, cspHash, DARK, directive, env, errorPage, everyRender, heading, isRecord, jsonapi,
  LIGHT, passwordMethod, platform, rowBy, rows, sections, show, signInPage, tenantB, themeStyle, Undo, unique, writeTenantSetting, type Json,
} from '../support/sign-in';
import { forSlice } from '../support/slices';
import { decodeEntities } from '../support/entities';

const HEADING_KEY = 'module.kn-identity.sign-in.heading';

test.describe.configure({ mode: 'default' });

test.describe('P5.02 tenant sign-in pages', forSlice('p5/02'), () => {
  const undo = new Undo();
  test.beforeEach(() => { test.skip(process.env.ALLOW_MUTATION !== '1', 'the cases change tenant A\'s sign-in methods, theme and copy: set ALLOW_MUTATION=1'); });
  test.afterEach(async () => { await undo.run(); });

  test("the page lists the tenant's methods with today's form", async ({ request }) => {
    const page = await signInPage(request);
    expect(sections(page)).toEqual([expect.objectContaining({ name: 'password', kind: 'password' })]);
    for (const id of ['username', 'password', 'submit']) expect(page.text).toContain(`id="${id}"`);
    expect(page.text).toMatch(/<input type="hidden" name="auth_request" value="[^"]+">/);
    expect(page.text).toMatch(/<input type="hidden" name="authorize_url" value="[^"]+">/);
    expect(heading(page)).toBe('Sign In');
    expect(page.text).not.toContain('id="no-method"');
  });

  test('a label change shows at the next render', async ({ request, playwright }) => {
    const label = `Work password ${unique('l')}`;
    undo.add(await changeRow(request, 'auth-methods', await passwordMethod(request), { label }));
    await everyRender(playwright, 6, (page) => {
      expect(sections(page).map((s) => s.label)).toEqual([label]);
    });
  });

  test("another tenant's page shows only its own methods and theme", async ({ request }) => {
    const other = tenantB();
    const label = `Only tenant A ${unique('l')}`;
    undo.add(await changeRow(request, 'auth-methods', await passwordMethod(request), { label }));
    await activateTheme(request, undo);
    const page = await signInPage(request, other.issuer);
    expect(page.text).not.toContain(label);
    expect(sections(page).map((s) => s.name)).toEqual(['password']);
    const themed = themeStyle(await signInPage(request));
    expect(themed, "tenant A's page carries its theme").not.toBeNull();
    expect(themeStyle(page), "tenant B's page does not carry tenant A's theme").not.toBe(themed);
  });

  test('copy is tenant data', async ({ request }) => {
    const row = await rowBy(request, 'ui-messages', 'key', HEADING_KEY);
    expect(row, `the packaged ${HEADING_KEY}`).toBeDefined();
    const enRow = rows(await api(request, 'GET', `/api/ui-messages?filter[key][eq]=${HEADING_KEY}&page[size]=50`))
      .find((r) => String(attrs(r).locale).toLowerCase() === 'en') as Json;
    expect(attrs(enRow).area).toBe('identity');
    const text = `Welcome to the acceptance tenant ${unique('h')}`;
    undo.add(await changeRow(request, 'ui-messages', enRow, { text }));
    expect(heading(await signInPage(request))).toBe(text);
  });

  test('ui_locales picks a locale variant and falls back to en', async ({ request }) => {
    const made = await api(request, 'POST', '/api/ui-messages', jsonapi('ui-messages', { key: HEADING_KEY, locale: 'fr', area: 'identity', text: 'Connexion' }));
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    undo.add(async () => { await api(request, 'DELETE', `/api/ui-messages/${id}`); });
    expect(heading(await signInPage(request, env.issuer, { ui_locales: 'fr-CA de' }))).toBe('Connexion');
    expect(heading(await signInPage(request, env.issuer, {}, { 'Accept-Language': 'fr;q=0.9, en;q=0.1' }))).toBe('Connexion');
    expect(heading(await signInPage(request, env.issuer, { ui_locales: 'de' }))).toBe('Sign In');
    // The username label has no fr row: it falls back to en per key.
    expect((await signInPage(request, env.issuer, { ui_locales: 'fr' })).text).toContain('Email or username');
  });

  test('an unreadable locale list still renders the page', async ({ request }) => {
    for (const page of [
      await signInPage(request, env.issuer, { ui_locales: '!! ?? '.repeat(20) }),
      await signInPage(request, env.issuer, {}, { 'Accept-Language': '*, ;q=x, 123456789' }),
    ]) {
      expect(page.status, page.url).toBe(200);
      expect(heading(page)).toBe('Sign In');
      expect(page.text).toMatch(/<html lang="en">/);
    }
  });

  test("a label row translates the method's label", async ({ request }) => {
    const key = 'label.auth-methods.password.label';
    const made = await api(request, 'POST', '/api/ui-messages', jsonapi('ui-messages', { key, locale: 'fr', text: 'Mot de passe' }));
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    undo.add(async () => { await api(request, 'DELETE', `/api/ui-messages/${id}`); });
    expect(sections(await signInPage(request, env.issuer, { ui_locales: 'fr' })).map((s) => s.label)).toEqual(['Mot de passe']);
    expect(sections(await signInPage(request)).map((s) => s.label)).not.toEqual(['Mot de passe']);
  });

  test('identity copy needs MANAGE_USERS', async ({ request }) => {
    const client = customizer();
    const row = rows(await api(request, 'GET', `/api/ui-messages?filter[key][eq]=${HEADING_KEY}&page[size]=50`))
      .find((r) => String(attrs(r).locale).toLowerCase() === 'en') as Json;
    const id = String(row.id);
    const patched = await api(request, 'PATCH', `/api/ui-messages/${id}`, jsonapi('ui-messages', { text: `Not mine ${unique('c')}` }, id), client);
    expect(patched.status, show(patched)).toBe(403);
    const made = await api(request, 'POST', '/api/ui-messages', jsonapi('ui-messages', { key: HEADING_KEY, locale: 'de', area: 'identity', text: 'Anmelden' }), client);
    expect(made.status, show(made)).toBe(403);
    expect(heading(await signInPage(request))).toBe('Sign In');
  });

  test('the tenant theme colors every tenant page', async ({ request }) => {
    undo.add(await writeTenantSetting(request, 'ui.theme.active', null));
    const before = await signInPage(request);
    expect(themeStyle(before), 'no theme style without an active theme').toBeNull();
    await activateTheme(request, undo, { defaultMode: 'system' });
    for (const page of [await signInPage(request), await errorPage(request)]) {
      const style = themeStyle(page);
      expect(style, `the theme style on ${page.url}`).not.toBeNull();
      expect(style).toContain(`--kn-primary:${LIGHT.primary}`);
      expect(style).toContain('prefers-color-scheme: dark');
      expect(page.text).toMatch(/<meta name="color-scheme" content="light dark">/);
    }
  });

  test("the theme's style is hashed in the CSP and nothing is unsafe-inline", async ({ request }) => {
    await activateTheme(request, undo);
    for (const page of [await signInPage(request), await errorPage(request)]) {
      const style = themeStyle(page) ?? '';
      expect(directive(page, 'style-src')).toContain(cspHash(style));
      expect(page.headers['content-security-policy'] ?? '').not.toContain('unsafe-inline');
      expect(directive(page, 'img-src')).toEqual(["'none'"]);
      expect(directive(page, 'frame-ancestors')).toEqual(["'none'"]);
    }
  });

  test('a logo shows only from an allowed image origin', async ({ request }) => {
    const logo = `https://logo-${unique('o')}.example.com/brand.png`;
    await activateTheme(request, undo, { logo: { light: logo } });
    const blocked = await signInPage(request);
    expect(decodeEntities(blocked.text), 'no logo from an origin edge.image-origins does not list').not.toContain(logo);
    expect(blocked.text).toContain('id="brand-name"');
    expect(directive(blocked, 'img-src')).toEqual(["'none'"]);

    const operator = platform();
    const origin = new URL(logo).origin;
    const listed = rows(await api(request, 'GET', '/api/admin/setting-values?filter[key]=edge.image-origins', undefined, operator))
      .find((row) => attrs(row).scope === 'platform');
    const current = Array.isArray(listed && attrs(listed).value) ? (attrs(listed as Json).value as string[]) : [];
    if (listed === undefined) {
      const made = await api(request, 'POST', '/api/admin/setting-values',
        jsonapi('setting-values', { key: 'edge.image-origins', scope: 'platform', value: [origin] }), operator);
      expect(made.status, show(made)).toBe(201);
      const id = String(isRecord(made.body.data) ? made.body.data.id : '');
      undo.add(async () => { await api(request, 'DELETE', `/api/admin/setting-values/${id}`, undefined, operator); });
    } else {
      const id = String(listed.id);
      const patch = (value: string[]) => api(request, 'PATCH', `/api/admin/setting-values/${id}`, jsonapi('setting-values', { value }, id), operator);
      expect((await patch([...current, origin])).status).toBe(200);
      undo.add(async () => { await patch(current); });
    }
    // The page is autoescaped (`/` is `&#x2f;`): compare the decoded text.
    await expect.poll(async () => decodeEntities((await signInPage(request)).text).includes(logo), { timeout: 30_000 }).toBe(true);
    const allowed = await signInPage(request);
    expect(allowed.text).toMatch(/<img id="brand-logo"[^>]*referrerpolicy="no-referrer"/);
    expect(directive(allowed, 'img-src')).toContain(origin);
  });

  test('a real browser renders the themed page with no CSP violation', async ({ request }) => {
    await activateTheme(request, undo);
    const browser = await chromium.launch();
    try {
      const context = await browser.newContext({ ignoreHTTPSErrors: process.env.AUTH_INSECURE_TLS === '1', colorScheme: 'light' });
      const page = await context.newPage();
      const violations: string[] = [];
      page.on('console', (message) => { if (/Content Security Policy/i.test(message.text())) violations.push(message.text()); });
      await page.goto(authorizeUrl());
      await expect(page.locator('#submit')).toBeVisible();
      const background = await page.locator('#submit').evaluate((el) => getComputedStyle(el).backgroundColor);
      expect(background).toBe('rgb(26, 77, 143)'); // LIGHT.primary, #1a4d8f
      expect(violations).toEqual([]);
    } finally {
      await browser.close();
    }
  });

  test('a sign-in records its method in the audit entry', async ({ request }) => {
    const users = rows(await api(request, 'GET', `/api/users?filter[email][eq]=${encodeURIComponent(env.username)}&page[size]=1`));
    const byName = users.length > 0 ? users : rows(await api(request, 'GET', `/api/users?filter[username][eq]=${encodeURIComponent(env.username)}&page[size]=1`));
    expect(byName.length, `the user ${env.username}`).toBe(1);
    const userId = String((byName[0] as Json).id);
    const agent = `kn-acceptance-p5-02 ${unique('ua')}`;
    const page = await signInPage(request);
    const auth = decodeEntities(page.text.match(/name="auth_request" value="([^"]+)"/)?.[1] ?? '');
    const restart = decodeEntities(page.text.match(/name="authorize_url" value="([^"]+)"/)?.[1] ?? '');
    const action = new URL(decodeEntities(page.text.match(/<form method="post" action="([^"]+)"/)?.[1] ?? '/login'), page.url).toString();
    const posted = await request.post(action, {
      form: { auth_request: auth, authorize_url: restart, username: env.username, password: env.password },
      headers: { 'User-Agent': agent },
      maxRedirects: 0,
      failOnStatusCode: false,
    });
    expect([302, 303], 'a successful post redirects').toContain(posted.status());
    await expect.poll(async () => {
      const events = rows(await api(request, 'GET',
        `/api/audit-events?filter[eventType][eq]=sign-in.succeeded&filter[user][eq]=${userId}&sort=-occurredAt&page[size]=100`));
      return events.map(attrs).some((event) => event.userAgent === agent
        && isRecord(event.details) && event.details.authMethod === 'password' && event.details.method === 'password');
    }, { timeout: 30_000 }).toBe(true);
  });

  test('a tenant-scope theme is used even when a profile has its own', async ({ request }) => {
    // C16: nobody is signed in, so a profile value never picks the sign-in page's theme.
    const tenantTheme = await activateTheme(request, undo);
    // The admin's own profile: the one an admin's later sign-in would carry.
    const me = await api(request, 'GET', '/api/me');
    const relationships = isRecord(me.body.data) && isRecord(me.body.data.relationships) ? me.body.data.relationships : {};
    const profile = isRecord(relationships.profile) && isRecord(relationships.profile.data) ? String(relationships.profile.data.id) : '';
    expect(profile, `the admin's profile: ${show(me)}`).not.toBe('');
    const other = await themeRow(request, undo);
    const made = await api(request, 'POST', '/api/admin/setting-values', {
      data: {
        type: 'setting-values',
        attributes: { key: 'ui.theme.active', scope: 'profile', value: other },
        relationships: { profileId: { data: { type: 'profiles', id: profile } } },
      },
    });
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    undo.add(async () => { await api(request, 'DELETE', `/api/admin/setting-values/${id}`); });
    expect(String(tenantTheme.name)).not.toBe(other);
    expect(themeStyle(await signInPage(request))).toContain(`--kn-primary:${LIGHT.primary}`);
  });
});

/** A second theme row, not activated; returns its name. */
async function themeRow(request: Parameters<typeof api>[0], undo: Undo): Promise<string> {
  const name = unique('acc-p502-profile');
  const tokens = { light: { ...LIGHT, primary: '#0f3d0f', 'primary-hover': '#0b2e0b', ring: '#0f3d0f' }, dark: DARK };
  const made = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', { name, displayName: 'Profile theme', tokens }));
  expect(made.status, show(made)).toBe(201);
  const id = String(isRecord(made.body.data) ? made.body.data.id : '');
  undo.add(async () => { await api(request, 'DELETE', `/api/ui-themes/${id}`); });
  return name;
}
