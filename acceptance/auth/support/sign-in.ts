/**
 * Helpers of the acceptance/auth/ suite (Phase 5 identity, specs `specs/p5/01`–`11`). Not a test
 * file. Draft: the routes and pages these helpers read are built by their slices; no case is
 * evidence of anything until its slice lands (`forSlice`).
 *
 * Environment (README.md → Environment):
 *   OIDC_ISSUER        the tenant issuer under test, `<KELTA_AUTH_ISSUER_URI>/<slug>`.
 *   OIDC_CLIENT_ID     a public PKCE client of that tenant (the SPA client), and
 *   OIDC_REDIRECT_URI  a callback it accepts; nothing listens there.
 *   OIDC_USERNAME      an ACTIVE internal user of the tenant with a password, and
 *   OIDC_PASSWORD      its password.
 *   API_BASE_URL       `<edge>/<slug>` of the same tenant, and
 *   API_TOKEN          an admin's access token there (MANAGE_USERS and CUSTOMIZE_APPLICATION).
 *   MEMBER_TOKEN       optional: a Standard User's token of that tenant.
 *   TENANT_B_ISSUER, TENANT_B_API_BASE_URL, TENANT_B_TOKEN  optional: a second tenant.
 *   PLATFORM_TOKEN     optional: a platform admin's token (platform settings).
 *   KN_PHASE, KN_SLICES  what the stack has built (./slices.ts).
 *
 * Cases restore every row and setting they change. Use a stack nothing else depends on: they
 * change the tenant's sign-in methods, theme and copy for a moment.
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { decodeEntities } from './entities';

export type Json = Record<string, unknown>;

export function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export function required(name: string): string {
  const value = optional(name);
  if (value === null) throw new Error(`${name} is required (see README.md)`);
  return value;
}

const trim = (value: string) => value.replace(/\/+$/, '');

/** Read lazily, so a case that skips never fails on a missing variable. */
export const env = {
  get issuer(): string { return trim(required('OIDC_ISSUER')); },
  get clientId(): string { return required('OIDC_CLIENT_ID'); },
  get redirectUri(): string { return required('OIDC_REDIRECT_URI'); },
  get username(): string { return required('OIDC_USERNAME'); },
  get password(): string { return required('OIDC_PASSWORD'); },
  get apiBase(): string { return trim(required('API_BASE_URL')); },
  get apiToken(): string { return required('API_TOKEN'); },
};

export function isRecord(value: unknown): value is Json {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export const unique = (prefix: string) => `${prefix}-${Date.now().toString(36)}-${randomBytes(3).toString('hex')}`;

// ---------------------------------------------------------------------------------------------
// The JSON:API
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly base: string;
  readonly token: string | null;
}

export const admin = (): Client => ({ base: env.apiBase, token: env.apiToken });

/** The Standard User of the tenant; skips the case without MEMBER_TOKEN. */
export function member(): Client {
  const token = optional('MEMBER_TOKEN');
  test.skip(token === null, 'MEMBER_TOKEN is not set');
  return { base: env.apiBase, token };
}

/** The second tenant's admin; skips the case without TENANT_B_*. */
export function tenantB(): Client & { readonly issuer: string } {
  const base = optional('TENANT_B_API_BASE_URL');
  const token = optional('TENANT_B_TOKEN');
  const issuer = optional('TENANT_B_ISSUER');
  test.skip(base === null || token === null || issuer === null, 'TENANT_B_ISSUER, TENANT_B_API_BASE_URL and TENANT_B_TOKEN are not set');
  return { base: trim(base ?? ''), token, issuer: trim(issuer ?? '') };
}

/** A user with CUSTOMIZE_APPLICATION and without MANAGE_USERS; skips the case without CUSTOMIZER_TOKEN. */
export function customizer(): Client {
  const token = optional('CUSTOMIZER_TOKEN');
  test.skip(token === null, 'CUSTOMIZER_TOKEN is not set');
  return { base: env.apiBase, token };
}

/** The platform admin, on its own base; skips the case without PLATFORM_TOKEN. */
export function platform(): Client {
  const token = optional('PLATFORM_TOKEN');
  test.skip(token === null, 'PLATFORM_TOKEN is not set');
  return { base: platformBase(), token };
}

/**
 * The platform admin's API base: PLATFORM_BASE_URL, else tenant A's (a stack whose platform admin
 * is tenant A's). In the gate the platform admin is a user of the platform tenant, whose token
 * tenant A's base refuses (`iss`, gate run 44630620541).
 */
export function platformBase(): string {
  return (optional('PLATFORM_BASE_URL') ?? env.apiBase).replace(/\/+$/, '');
}

export interface Reply {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Json;
}

/** One call; a 503 (a replica converging after a config write) is retried for 15 s. */
export async function api(
  request: APIRequestContext,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
  client: Client = admin(),
): Promise<Reply> {
  const deadline = Date.now() + 15_000;
  for (;;) {
    const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
    if (client.token !== null) headers.Authorization = `Bearer ${client.token}`;
    if (body !== undefined) headers['Content-Type'] = 'application/vnd.api+json';
    const response = await request.fetch(`${client.base}${path}`, {
      method,
      headers,
      data: body === undefined ? undefined : JSON.stringify(body),
      failOnStatusCode: false,
    });
    const text = await response.text();
    let parsed: unknown = {};
    try { parsed = text === '' ? {} : JSON.parse(text); } catch { parsed = {}; }
    const reply = { status: response.status(), headers: response.headers(), body: isRecord(parsed) ? parsed : {} };
    if (reply.status !== 503 || Date.now() > deadline) return reply;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
}

/** A reply's errors, without values: the status, codes and pointers. */
export function show(reply: Reply): string {
  const errors = Array.isArray(reply.body.errors) ? reply.body.errors.filter(isRecord) : [];
  return `${reply.status} ${JSON.stringify(errors.map((e) => ({ code: e.code, pointer: isRecord(e.source) ? e.source.pointer : undefined })))}`;
}

export function jsonapi(type: string, attributes: Json, id?: string): Json {
  return { data: { type, ...(id === undefined ? {} : { id }), attributes } };
}

export function rows(reply: Reply): Json[] {
  expect(reply.status, show(reply)).toBe(200);
  return Array.isArray(reply.body.data) ? reply.body.data.filter(isRecord) : [];
}

export function attrs(row: Json): Json {
  return isRecord(row.attributes) ? row.attributes : {};
}

export function codes(reply: Reply): string[] {
  return (Array.isArray(reply.body.errors) ? reply.body.errors.filter(isRecord) : []).map((e) => String(e.code));
}

export function pointers(reply: Reply): string[] {
  return (Array.isArray(reply.body.errors) ? reply.body.errors.filter(isRecord) : []).map((e) =>
    isRecord(e.source) ? String(e.source.pointer ?? '') : '');
}

export function expectRefused(reply: Reply, status: number, code?: string, pointer?: string): void {
  expect(reply.status, show(reply)).toBe(status);
  expect(reply.body.data).toBeUndefined();
  if (code !== undefined) expect(codes(reply)).toContain(code);
  if (pointer !== undefined) expect(pointers(reply)).toContain(pointer);
}

export async function createRow(request: APIRequestContext, type: string, attributes: Json, client: Client = admin()): Promise<string> {
  const made = await api(request, 'POST', `/api/${type}`, jsonapi(type, attributes), client);
  expect(made.status, show(made)).toBe(201);
  return String(isRecord(made.body.data) ? made.body.data.id : '');
}

export async function dropRow(request: APIRequestContext, type: string, id: string, client: Client = admin()): Promise<void> {
  const gone = await api(request, 'DELETE', `/api/${type}/${id}`, undefined, client);
  expect([204, 404], `delete ${type}/${id}: ${show(gone)}`).toContain(gone.status);
}

export async function patchRow(request: APIRequestContext, type: string, id: string, attributes: Json, client: Client = admin()): Promise<Reply> {
  return api(request, 'PATCH', `/api/${type}/${id}`, jsonapi(type, attributes, id), client);
}

/** The one row of `type` whose `field` equals `value`, or undefined. */
export async function rowBy(request: APIRequestContext, type: string, field: string, value: string, client: Client = admin()): Promise<Json | undefined> {
  const listed = rows(await api(request, 'GET', `/api/${type}?filter[${field}][eq]=${encodeURIComponent(value)}&page[size]=100`, undefined, client));
  return listed.find((row) => attrs(row)[field] === value);
}

/** The seeded `password` row of the tenant; fails the case when it is missing. */
export async function passwordMethod(request: APIRequestContext, client: Client = admin()): Promise<Json> {
  const row = await rowBy(request, 'auth-methods', 'name', 'password', client);
  expect(row, 'the tenant has the seeded password method').toBeDefined();
  return row as Json;
}

/**
 * Patches a row and returns the step that puts the changed attributes back. Fails the case unless
 * the patch answers 200.
 */
export async function changeRow(request: APIRequestContext, type: string, row: Json, attributes: Json, client: Client = admin()): Promise<() => Promise<void>> {
  const id = String(row.id);
  const before = attrs(row);
  const changed = await patchRow(request, type, id, attributes, client);
  expect(changed.status, show(changed)).toBe(200);
  const restore: Json = {};
  for (const key of Object.keys(attributes)) restore[key] = before[key] ?? null;
  return async () => {
    const back = await patchRow(request, type, id, restore, client);
    expect(back.status, show(back)).toBe(200);
  };
}

/** Sets the tenant-scope value of a setting and returns the step that restores it. */
export async function writeTenantSetting(request: APIRequestContext, key: string, value: unknown, client: Client = admin()): Promise<() => Promise<void>> {
  const listed = rows(await api(request, 'GET', `/api/admin/setting-values?filter[key]=${encodeURIComponent(key)}`, undefined, client));
  const before = listed.find((row) => attrs(row).scope === 'tenant');
  if (before === undefined) {
    const made = await api(request, 'POST', '/api/admin/setting-values', jsonapi('setting-values', { key, scope: 'tenant', value }), client);
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    return async () => {
      const gone = await api(request, 'DELETE', `/api/admin/setting-values/${id}`, undefined, client);
      expect([204, 404]).toContain(gone.status);
    };
  }
  const id = String(before.id);
  const write = (next: unknown) => api(request, 'PATCH', `/api/admin/setting-values/${id}`, jsonapi('setting-values', { value: next }, id), client);
  const changed = await write(value);
  expect(changed.status, show(changed)).toBe(200);
  return async () => { expect((await write(attrs(before).value)).status).toBe(200); };
}

/** Restore steps run in reverse after each case, even when it failed. */
export class Undo {
  private readonly steps: Array<() => Promise<void>> = [];
  add(step: () => Promise<void>): void { this.steps.push(step); }
  async run(): Promise<void> {
    while (this.steps.length > 0) {
      const step = this.steps.pop();
      if (step !== undefined) await step();
    }
  }
}

// ---------------------------------------------------------------------------------------------
// Themes (spec p2/23): complete maps that pass every contrast pair, as acceptance/ui-runtime's
// ---------------------------------------------------------------------------------------------

export const LIGHT: Record<string, string> = {
  bg: '#ffffff', surface: '#ffffff', muted: '#f1f1f1', accent: '#ececec', fg: '#111111', 'muted-fg': '#444444', border: '#777777',
  'input-border': '#777777', primary: '#1a4d8f', 'primary-hover': '#163f75', 'primary-fg': '#ffffff', danger: '#a11212',
  'danger-fg': '#ffffff', success: '#1b6e2c', warning: '#7a4b00', ring: '#1a4d8f',
};
export const DARK: Record<string, string> = {
  ...LIGHT, bg: '#111111', surface: '#1b1b1b', muted: '#262626', accent: '#2c2c2c', fg: '#f5f5f5', 'muted-fg': '#c4c4c4', border: '#8a8a8a',
  'input-border': '#8a8a8a', primary: '#9cc3f5', 'primary-hover': '#b6d3f8', 'primary-fg': '#111111', danger: '#f5a3a3',
  'danger-fg': '#111111', success: '#9bdcaa', warning: '#f2c777', ring: '#9cc3f5',
};

/** Creates a theme, makes it the tenant's active one, and registers both undo steps. */
export async function activateTheme(request: APIRequestContext, undo: Undo, extra: Json = {}, client: Client = admin()): Promise<Json> {
  const body = { name: unique('acc-p502'), displayName: 'Acceptance sign-in theme', tokens: { light: LIGHT, dark: DARK }, defaultMode: 'light', ...extra };
  const id = await createRow(request, 'ui-themes', body, client);
  undo.add(() => dropRow(request, 'ui-themes', id, client));
  undo.add(await writeTenantSetting(request, 'ui.theme.active', body.name, client));
  return body;
}

// ---------------------------------------------------------------------------------------------
// Tenant pages (kn-identity)
// ---------------------------------------------------------------------------------------------

export interface Page {
  readonly url: string;
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly location: string | null;
  readonly text: string;
}

function b64url(bytes: Buffer): string {
  return bytes.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/**
 * OIDC_REDIRECT_URI moved to `issuer`'s tenant: the client's callback under that tenant's slug, so
 * another tenant's flow passes kn-identity's `origin-tenant-callback` redirect rule.
 */
export function redirectUriFor(issuer: string = env.issuer): string {
  return env.redirectUri.replace(`/${slugOf(env.issuer)}/`, `/${slugOf(issuer)}/`);
}

/** The authorization URL of a fresh code flow with PKCE for `issuer`. */
export function authorizeUrl(issuer: string = env.issuer, extra: Record<string, string> = {}): string {
  const verifier = b64url(randomBytes(32));
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: env.clientId,
    redirect_uri: redirectUriFor(issuer),
    scope: 'openid profile email',
    state: b64url(randomBytes(16)),
    nonce: b64url(randomBytes(16)),
    code_challenge: b64url(createHash('sha256').update(verifier).digest()),
    code_challenge_method: 'S256',
    ...extra,
  });
  return `${issuer}/oauth2/authorize?${query.toString()}`;
}

export function slugOf(issuer: string): string {
  return new URL(issuer).pathname.split('/').filter((part) => part !== '').pop() ?? '';
}

async function fetchPage(request: APIRequestContext, url: string, headers: Record<string, string> = {}): Promise<Page> {
  const response = await request.get(url, { headers: { Accept: 'text/html', ...headers }, maxRedirects: 0, failOnStatusCode: false });
  const all = response.headers();
  return {
    url,
    status: response.status(),
    headers: all,
    location: all.location === undefined ? null : new URL(all.location, url).toString(),
    text: await response.text(),
  };
}

/** Follows the authorization request's redirects on the auth host to the sign-in page. */
export async function signInPage(
  request: APIRequestContext,
  issuer: string = env.issuer,
  extra: Record<string, string> = {},
  headers: Record<string, string> = {},
): Promise<Page> {
  let page = await fetchPage(request, authorizeUrl(issuer, extra), headers);
  for (let hop = 0; hop < 6 && page.location !== null && page.location.startsWith(issuer); hop++) {
    page = await fetchPage(request, page.location, headers);
  }
  expect(page.status, `the sign-in page: ${page.text.slice(0, 200)}`).toBe(200);
  return page;
}

/** A tenant page with no pending request: 09a's "Sign-in error" page (400). */
export async function errorPage(request: APIRequestContext, issuer: string = env.issuer): Promise<Page> {
  return fetchPage(request, `${issuer}/login`);
}

export interface Section {
  readonly name: string;
  readonly kind: string;
  readonly label: string;
}

/** The method sections of a sign-in page, in document order. */
export function sections(page: Page): Section[] {
  return [...page.text.matchAll(/<section\b([^>]*)>/gi)]
    .map((m) => m[1])
    .filter((tag) => /\bclass="[^"]*\bmethod\b/.test(tag))
    .map((tag) => ({
      name: (tag.match(/\bid="method-([^"]+)"/)?.[1]) ?? '',
      kind: (tag.match(/\bdata-method-kind="([^"]+)"/)?.[1]) ?? '',
      label: decode(tag.match(/\baria-label="([^"]*)"/)?.[1] ?? ''),
    }));
}

export function decode(value: string): string {
  return decodeEntities(value);
}

export function heading(page: Page): string {
  return decode(page.text.match(/<h1[^>]*>([^<]*)<\/h1>/i)?.[1]?.trim() ?? '');
}

/** The text of `<style id="kn-theme">`, or null. */
export function themeStyle(page: Page): string | null {
  return page.text.match(/<style id="kn-theme">([\s\S]*?)<\/style>/)?.[1] ?? null;
}

/** One CSP directive's sources, or null when the policy has none. */
export function directive(page: Page, name: string): string[] | null {
  const policy = page.headers['content-security-policy'] ?? '';
  const found = policy.split(';').map((part) => part.trim().split(/\s+/)).find((parts) => parts[0] === name);
  return found === undefined ? null : found.slice(1);
}

export function cspHash(text: string): string {
  return `'sha256-${createHash('sha256').update(text, 'utf-8').digest('base64')}'`;
}

/**
 * Fetches the sign-in page `times` times, each on a new connection (`Connection: close`), so with
 * two replicas the reads spread over both. It does not prove each replica was reached: kn's
 * two-instance test does (spec p5/02 §6, review finding 10).
 */
export async function everyRender(
  playwright: { request: { newContext: () => Promise<APIRequestContext> } },
  times: number,
  check: (page: Page) => void,
): Promise<void> {
  for (let i = 0; i < times; i++) {
    const context = await playwright.request.newContext();
    try {
      check(await signInPage(context, env.issuer, {}, { Connection: 'close' }));
    } finally {
      await context.dispose();
    }
  }
}

/** The tree as exported, without its manifest (spec p2/37 D1). */
export async function exportedTree(request: APIRequestContext, client: Client = admin()): Promise<Array<{ path: string; content: string }>> {
  const exported = await api(request, 'POST', '/api/admin/config/exports', jsonapi('config-exports', {}), client);
  expect(exported.status, show(exported)).toBe(200);
  const data = isRecord(exported.body.data) ? attrs(exported.body.data) : {};
  return (Array.isArray(data.files) ? data.files : []).filter(isRecord)
    .map((file) => ({ path: String(file.path), content: String(file.content) }))
    .filter((file) => file.path !== 'config-tree.json');
}

export async function planTree(request: APIRequestContext, files: Array<{ path: string; content: string }>, client: Client = admin()): Promise<Reply> {
  return api(request, 'POST', '/api/admin/config/plans', {
    data: { type: 'config-plans', attributes: { environment: 'default', mode: 'full', files } },
  }, client);
}

/** The password method's file in a tree, edited by `edit`. */
export function withPasswordFile(
  files: Array<{ path: string; content: string }>,
  edit: (item: Json) => Json,
): Array<{ path: string; content: string }> {
  const index = files.findIndex((file) => file.path.startsWith('auth-methods/') && file.path.includes('password'));
  expect(index, 'the tree holds the password method').toBeGreaterThanOrEqual(0);
  const item = JSON.parse(files[index]?.content ?? '{}') as Json;
  const next = [...files];
  next[index] = { path: files[index]?.path ?? '', content: `${JSON.stringify(edit(item), null, 2)}\n` };
  return next;
}
