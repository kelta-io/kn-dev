/** P2/23 cases (specs/p2/23-themes-user-settings.md): themes and user settings. */
import { forSlice } from '../support/slices';
import { api, expect, signIn, test, type Json } from '../support/runtime';
import {
  attrs, createRow, jsonapi, dropRow, expectRefused, included, manifest, memberToken, pointers, removeOwnSetting, rows, routePath,
  tenantB, unique, writeOwnSetting, writeTenantSetting,
} from '../support/config';

/** A complete map that passes every contrast pair: near-black on near-white, in both modes. */
const light: Record<string, string> = {
  bg: '#ffffff', surface: '#ffffff', muted: '#f1f1f1', accent: '#ececec', fg: '#111111', 'muted-fg': '#444444', border: '#777777',
  'input-border': '#777777', primary: '#1a4d8f', 'primary-hover': '#163f75', 'primary-fg': '#ffffff', danger: '#a11212',
  'danger-fg': '#ffffff', success: '#1b6e2c', warning: '#7a4b00', ring: '#1a4d8f',
};
const dark: Record<string, string> = {
  ...light, bg: '#111111', surface: '#1b1b1b', muted: '#262626', accent: '#2c2c2c', fg: '#f5f5f5', 'muted-fg': '#c4c4c4', border: '#8a8a8a',
  'input-border': '#8a8a8a', primary: '#9cc3f5', 'primary-hover': '#b6d3f8', 'primary-fg': '#111111', danger: '#f5a3a3',
  'danger-fg': '#111111', success: '#9bdcaa', warning: '#f2c777', ring: '#9cc3f5',
};
const theme = (extra: Json = {}) => ({ name: unique('theme'), displayName: 'Acceptance theme', tokens: { light, dark }, ...extra });

// One worker, in order: the cases share the tenant's `ui.theme.active` and the member's own values.
test.describe.configure({ mode: 'default' });

test.describe('P2.23 themes', forSlice('p2/23'), () => {
  const owned = new Map<string, Array<() => Promise<void>>>();
  test.afterEach(async ({}, info) => {
    for (const step of (owned.get(info.testId) ?? []).reverse()) await step();
    owned.delete(info.testId);
  });
  const later = (testId: string, step: () => Promise<void>) => owned.set(testId, [...(owned.get(testId) ?? []), step]);
  async function make(request: Parameters<typeof api>[0], testId: string, attributes: Json = theme()) {
    const id = await createRow(request, '/api/ui-themes', 'ui-themes', attributes);
    later(testId, () => dropRow(request, `/api/ui-themes/${id}`));
    return id;
  }

  test('a theme round-trips and the manifest serves the active one', async ({ request }, info) => {
    const body = theme({ density: 'comfortable', defaultMode: 'dark', logo: { light: 'https://images.example.com/logo.png' } });
    const id = await make(request, info.testId, body);
    expect(attrs((await api(request, 'GET', `/api/ui-themes/${id}`)).body.data as Json)).toMatchObject(body);
    later(info.testId, await writeTenantSetting(request, 'ui.theme.active', body.name));
    const served = included(await manifest(request, memberToken()), 'ui-themes').map(attrs);
    expect(served).toEqual([expect.objectContaining({ name: body.name, tokens: body.tokens, density: 'comfortable', defaultMode: 'dark' })]);
  });

  test('malformed tokens are refused', async ({ request }) => {
    const { 'muted-fg': _dropped, ...incomplete } = light;
    const cases: Array<[Json, string]> = [
      [{ light: { ...light, fg: 'red' }, dark }, '/data/attributes/tokens/light/fg'],
      [{ light: { ...light, fg: '#FFF' }, dark }, '/data/attributes/tokens/light/fg'],
      [{ light: { ...light, fg: '#111111;background:url(x)' }, dark }, '/data/attributes/tokens/light/fg'],
      [{ light, dark: { ...dark, unknown: '#000000' } }, '/data/attributes/tokens/dark/unknown'],
      [{ light: incomplete, dark }, '/data/attributes/tokens/light'],
      [{ light }, '/data/attributes/tokens'],
    ];
    for (const [tokens, pointer] of cases) {
      const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens })));
      expectRefused(reply, 400);
      expect(pointers(reply)).toContain(pointer);
    }
    const logo = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ logo: { light: 'http://images.example.com/logo.png' } })));
    expectRefused(logo, 400);
    expect(pointers(logo)).toContain('/data/attributes/logo/light');
  });

  test('a pair below its contrast is refused with a pointer', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens: { light: { ...light, fg: '#eeeeee' }, dark } })));
    expectRefused(reply, 400);
    expect(pointers(reply)).toContain('/data/attributes/tokens/light/fg');
  });

  test('a member cannot read or write themes', async ({ request }, info) => {
    const id = await make(request, info.testId);
    const token = memberToken();
    expectRefused(await api(request, 'GET', `/api/ui-themes/${id}`, undefined, { token }), 403, 'FORBIDDEN');
    expectRefused(await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme()), { token }), 403, 'FORBIDDEN');
  });

  test('another tenant\'s theme is not found', async ({ request }, info) => {
    const id = await make(request, info.testId);
    expectRefused(await api(request, 'GET', `/api/ui-themes/${id}`, undefined, tenantB()), 404, 'NOT_FOUND');
  });

  test('the active theme cannot be deleted', async ({ request }, info) => {
    const body = theme();
    const id = await make(request, info.testId, body);
    later(info.testId, await writeTenantSetting(request, 'ui.theme.active', body.name));
    expectRefused(await api(request, 'DELETE', `/api/ui-themes/${id}`), 409, 'IN_USE');
  });

  test('a profile value picks that profile\'s theme', async ({ request }, info) => {
    const tenantTheme = theme();
    const profileTheme = theme();
    await make(request, info.testId, tenantTheme);
    await make(request, info.testId, profileTheme);
    later(info.testId, await writeTenantSetting(request, 'ui.theme.active', tenantTheme.name));
    const me = await api(request, 'GET', '/api/me', undefined, { token: memberToken() });
    const profile = ((me.body.data as Json).relationships as Json).profile as Json;
    const id = await createRow(request, '/api/admin/setting-values', 'setting-values', { key: 'ui.theme.active', scope: 'profile', value: profileTheme.name },
      { profileId: { data: { type: 'profiles', id: (profile.data as Json).id } } });
    later(info.testId, () => dropRow(request, `/api/admin/setting-values/${id}`));
    expect(included(await manifest(request, memberToken()), 'ui-themes').map(row => attrs(row).name)).toEqual([profileTheme.name]);
    expect(included(await manifest(request), 'ui-themes').map(row => attrs(row).name), 'another profile keeps the tenant theme').toEqual([tenantTheme.name]);
  });
});

test.describe('P2.23 user settings', forSlice('p2/23'), () => {
  test.describe.configure({ mode: 'serial' });
  test.afterEach(async ({ request }) => {
    await removeOwnSetting(request, 'ui.theme.mode', memberToken());
    await removeOwnSetting(request, 'ui.density', memberToken());
  });

  test('a user value is private to its owner', async ({ request }) => {
    const token = memberToken();
    const made = await writeOwnSetting(request, 'ui.theme.mode', 'dark', token);
    expect(made.status, JSON.stringify(made.body)).toBe(201);
    const id = String((made.body.data as Json).id);
    expect(attrs(made.body.data as Json)).not.toHaveProperty('userId');
    expectRefused(await api(request, 'GET', `/api/me/setting-values/${id}`), 404, 'NOT_FOUND');
    expectRefused(await api(request, 'GET', `/api/admin/setting-values/${id}`), 404, 'NOT_FOUND');
    expect(rows((await api(request, 'GET', '/api/admin/setting-values?filter[key]=ui.theme.mode')).body).map(row => row.id)).not.toContain(id);
    const items = await api(request, 'GET', '/api/admin/config/types/setting-values/items?page[size]=200');
    expect(JSON.stringify(items.body)).not.toContain(id);
  });

  test('a key that is not user-editable is not found', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/me/setting-values', jsonapi('setting-values', { key: 'ui.theme.active', value: null }), { token: memberToken() });
    expectRefused(reply, 404, 'NOT_FOUND');
    const unknown = await api(request, 'POST', '/api/me/setting-values', jsonapi('setting-values', { key: 'ui.no-such-key', value: 1 }), { token: memberToken() });
    expectRefused(unknown, 404, 'NOT_FOUND');
  });

  test('the admin API has no user scope', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/admin/setting-values', jsonapi('setting-values', { key: 'ui.theme.mode', scope: 'user', value: 'dark' }));
    expectRefused(reply, 400);
    expect(pointers(reply)).toContain('/data/attributes/scope');
    expectRefused(await api(request, 'GET', '/api/admin/settings/ui.theme.mode?userId=00000000-0000-7000-8000-000000000000'), 400);
  });
});

test.describe('P2.23 theme in the shell', forSlice('p2/23'), () => {
  test.describe.configure({ mode: 'serial' });

  async function active(request: Parameters<typeof api>[0], attributes: Json) {
    const id = await createRow(request, '/api/ui-themes', 'ui-themes', attributes);
    const restore = await writeTenantSetting(request, 'ui.theme.active', attributes.name);
    return async () => { await restore(); await dropRow(request, `/api/ui-themes/${id}`); };
  }

  test('the shell applies tokens through CSSOM with no style element', async ({ page, request }) => {
    const cleanup = await active(request, theme({ defaultMode: 'light', tokens: { light: { ...light, primary: '#123456' }, dark } }));
    try {
      await signIn(page, true);
      await expect.poll(() => page.evaluate(() => document.documentElement.style.getPropertyValue('--kn-color-primary').trim())).toBe('#123456');
      expect(await page.evaluate(() => Array.from(document.querySelectorAll('style')).filter(node => node.textContent?.includes('#123456')).length)).toBe(0);
    } finally { await cleanup(); }
  });

  test('a tenant theme colors the sidebar', forSlice('p8/36'), async ({ page, request }) => {
    const cleanup = await active(request, theme({ defaultMode: 'light', tokens: { light: { ...light, bg: '#f4f0ff', surface: '#ffffff' }, dark } }));
    try {
      await signIn(page, true);
      await expect(page.getByTestId('nav-sidebar')).toHaveCSS('background-color', 'rgb(244, 240, 255)');
      await expect(page.getByTestId('app-frame')).toHaveCSS('background-color', 'rgb(255, 255, 255)');
    } finally { await cleanup(); }
  });

  test('the mode applies at once and follows the user to another browser', async ({ browser, request }) => {
    const first = await browser.newContext();
    const second = await browser.newContext();
    try {
      const page = await first.newPage();
      await signIn(page, true);
      await page.getByTestId('user-menu-button').click();
      await page.getByTestId('theme-mode-dark').click();
      await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark');
      const other = await second.newPage();
      await signIn(other, true);
      await expect(other.locator('html')).toHaveAttribute('data-theme', 'dark');
    } finally {
      await first.close();
      await second.close();
      await removeOwnSetting(request, 'ui.theme.mode', memberToken());
    }
  });

  test('density follows the user', async ({ browser, request }) => {
    expect((await writeOwnSetting(request, 'ui.density', 'comfortable', memberToken())).status).toBe(201);
    const context = await browser.newContext();
    try {
      const page = await context.newPage();
      await signIn(page, true);
      await expect(page.locator('html')).toHaveAttribute('data-density', 'comfortable');
    } finally {
      await context.close();
      await removeOwnSetting(request, 'ui.density', memberToken());
    }
  });

  test('the logo shows with the tenant name and falls back to the mark', async ({ page, request }) => {
    const cleanup = await active(request, theme({ logo: { light: 'https://images.invalid/logo.png' } }));
    try {
      await signIn(page, true);
      await expect(page.getByTestId('brand-mark')).toBeVisible();
      await expect(page.getByTestId('brand-logo')).toHaveCount(0);
    } finally { await cleanup(); }
  });

  // p2/41 seeds the admin view and route that host the kn.theme-tokens block (spec p2/23 → Editor).
  test('the editor saves a theme and activates it', forSlice('p2/41'), async ({ page, request }) => {
    const body = theme();
    const id = await createRow(request, '/api/ui-themes', 'ui-themes', body);
    const restore = await writeTenantSetting(request, 'ui.theme.active', null);
    try {
      await signIn(page);
      await page.goto(await routePath(request, 'core.themes.edit', { id }));
      const tokens = page.getByTestId('theme-tokens');
      await tokens.getByLabel('primary, light').fill('#0f3d7a');
      await expect(tokens.getByTestId('contrast-primary-fg-primary-light')).toContainText(/\d+\.\d+/);
      await page.getByRole('button', { name: 'Save' }).click();
      await page.getByRole('button', { name: 'Activate' }).click();
      await expect.poll(async () => included(await manifest(request), 'ui-themes').map(row => attrs(row).name)).toEqual([body.name]);
    } finally {
      await restore();
      await dropRow(request, `/api/ui-themes/${id}`);
    }
  });
});

/**
 * Kn-dev spec ops/ui-portability R35: a theme's optional type, spacing and radius scale. Kept
 * out of P2.23's describe, so the slice's gate counts stay as they are: kn-ui-runtime's gate
 * passes leave every `UI portability` describe out (`grepInvert`).
 */
test.describe('Theme scale (ops/ui-portability R35, R36)', () => {
  test.describe.configure({ mode: 'serial' });
  const scale = (): Json => ({
    typography: {
      family: { body: 'serif', heading: 'system', mono: 'mono' },
      size: { xs: 12, sm: 15, base: 16, lg: 18, xl: 20, '2xl': 24 },
      weight: { regular: 400, medium: 500, semibold: 600, bold: 700 },
      lineHeight: 1.6,
    },
    spacing: { unit: 4 },
    radius: { none: 0, sm: 3, md: 9, lg: 12 },
  });

  test('a theme\'s scale applies to body text and radius', async ({ page, request }) => {
    const attributes = theme({ defaultMode: 'light', tokens: { light, dark, scale: scale() } });
    const id = await createRow(request, '/api/ui-themes', 'ui-themes', attributes);
    const restore = await writeTenantSetting(request, 'ui.theme.active', attributes.name);
    try {
      expect(attrs((await api(request, 'GET', `/api/ui-themes/${id}`)).body.data as Json)).toMatchObject({ tokens: { scale: scale() } });
      await signIn(page, true);
      await expect.poll(() => page.evaluate(() => getComputedStyle(document.body).fontSize)).toBe('15px');
      await expect.poll(() => page.evaluate(() => document.documentElement.style.getPropertyValue('--kn-radius-md').trim())).toBe('9px');
      expect(await page.evaluate(() => getComputedStyle(document.body).fontFamily)).toContain('serif');
    } finally {
      await restore();
      await dropRow(request, `/api/ui-themes/${id}`);
    }
  });

  test('an incomplete scale answers 400 at its pointer', async ({ request }) => {
    const { md: _md, ...radius } = scale().radius as Record<string, number>;
    const cases: Array<[Json, string]> = [
      [{ ...scale(), radius }, '/data/attributes/tokens/scale/radius'],
      [{ ...scale(), spacing: { unit: 40 } }, '/data/attributes/tokens/scale/spacing/unit'],
    ];
    for (const [value, pointer] of cases) {
      const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens: { light, dark, scale: value } })));
      expectRefused(reply, 400);
      expect(pointers(reply)).toContain(pointer);
    }
  });

  test('a font family outside the enum is refused', async ({ request }) => {
    const value = scale();
    (value.typography as { family: Json }).family = { body: 'Comic Sans MS', heading: 'system', mono: 'mono' };
    const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens: { light, dark, scale: value } })));
    expectRefused(reply, 400);
    expect(pointers(reply)).toContain('/data/attributes/tokens/scale/typography/family/body');
  });
});

/**
 * Kn-dev spec ops/ui-ledger R3, R4, C2: the built-in theme gained an optional `info` token and the
 * tone-on-tint contrast pairs. Its own describe, outside P2.23's; the gate entry `kn-ui-runtime`
 * counts it. `light` and `dark` above have no `info`: every theme of this file is a theme stored
 * before the token.
 */
test.describe('Ledger theme (ops/ui-ledger R3, R4)', () => {
  test.describe.configure({ mode: 'serial' });

  test('a theme without info is valid and draws the built-in info', async ({ page, request }) => {
    const attributes = theme({ defaultMode: 'light' });
    expect((attributes.tokens as { light: Json }).light).not.toHaveProperty('info');
    const id = await createRow(request, '/api/ui-themes', 'ui-themes', attributes);
    const restore = await writeTenantSetting(request, 'ui.theme.active', attributes.name);
    try {
      await signIn(page, true);
      await expect.poll(() => page.evaluate(() => document.documentElement.style.getPropertyValue('--kn-color-primary').trim())).toBe(light.primary);
      await expect.poll(() => page.evaluate(() => getComputedStyle(document.documentElement).getPropertyValue('--kn-color-info').trim())).toBe('#0b5a93');
    } finally {
      await restore();
      await dropRow(request, `/api/ui-themes/${id}`);
    }
  });

  test('info is checked when present', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens: { light: { ...light, info: '#9ec5e8' }, dark } })));
    expectRefused(reply, 400);
    expect(pointers(reply)).toContain('/data/attributes/tokens/light/info');
  });

  test('a tone failing on its tint is refused at its pointer', async ({ request }) => {
    // 4.93:1 on white passes `success` on `bg`, but 4.21:1 on its own 12% tint does not.
    const reply = await api(request, 'POST', '/api/ui-themes', jsonapi('ui-themes', theme({ tokens: { light: { ...light, success: '#3a7d5a' }, dark } })));
    expectRefused(reply, 400);
    expect(pointers(reply)).toEqual(['/data/attributes/tokens/light/success']);
  });
});
