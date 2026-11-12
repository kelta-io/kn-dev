/** Draft protocol examples. No mocked backend, login injection, or capability skip. */
import { test as base, expect, type APIRequestContext, type Page } from '@playwright/test';
import { captureAuthSecrets } from '../../identity/support/auth-secret-capture';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { credentialRequest, credentialText } from '../../support/credential-results';
export { expect };
export const test = base.extend<{ _authCapture: void }>({
  _authCapture: [async ({ context }, use) => {
    const capture = await captureAuthSecrets(context);
    try { await use(); } finally { await capture.finish(); }
  }, { auto: true }],
});
export type Json = Record<string, unknown>;
export const object = (value: unknown): value is Json => typeof value === 'object' && value !== null && !Array.isArray(value);
export function required(key: string): string {
  const value = process.env[key];
  if (!value?.trim()) throw new Error(`${key} required when selecting the P2/29 contracts`);
  return value.trim();
}
export const name = () => `acc_view_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
/** A natural key in the `ui-views.name` grammar: dotted lowercase segments. */
export const viewKey = () => `acc.${name().replaceAll('_', '-')}`;
export function path(view: string): string { return `/${required('UI_TENANT_SLUG')}/app/views/${encodeURIComponent(view)}`; }
export async function api(request: APIRequestContext, method: 'GET' | 'POST' | 'PATCH' | 'DELETE', route: string,
  body?: unknown, options: { token?: string; base?: string; timeout?: number; headers?: Record<string, string> } = {},
): Promise<{ status: number; body: Json; headers: Record<string, string> }> {
  const token = options.token ?? required('API_TOKEN');
  registerRunSecret(token);
  const origin = (options.base ?? `${required('UI_BASE_URL')}/${required('UI_TENANT_SLUG')}`).replace(/\/+$/, '');
  const url = `${origin}${route}`;
  const reply = await credentialRequest(url, () => request.fetch(url, {
    method, headers: { Accept: 'application/vnd.api+json', Authorization: `Bearer ${token}`,
      ...(body === undefined ? {} : { 'Content-Type': 'application/vnd.api+json' }), ...options.headers },
    // 30 s by default, as the suite's slow calls pass: a 5 s budget failed a DELETE during a
    // 6.7 s database stall (gate 42808228438, split).
    data: body === undefined ? undefined : JSON.stringify(body), failOnStatusCode: false, timeout: options.timeout ?? 30_000,
  }), method);
  const text = await credentialText(reply);
  let parsed: unknown = {};
  try { parsed = text ? JSON.parse(text) : {}; } catch { throw new Error(`invalid JSON:API response HTTP ${reply.status()}`); }
  return { status: reply.status(), body: object(parsed) ? parsed : {}, headers: reply.headers() };
}
export function heading(title = 'Work queue'): Json {
  return { kind: 'component', id: 'heading', type: 'kn.page-header', componentVersion: '1.0.0', props: { title }, slots: {}, events: {} };
}
export function definition(nodes: Json[] = [heading()]): Json {
  return { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes };
}
export function resource(body: Json): Json { expect(object(body.data)).toBe(true); return body.data as Json; }
export function attributes(body: Json): Json { const data = resource(body); expect(object(data.attributes)).toBe(true); return data.attributes as Json; }
/** Positive setup barrier: only the exact just-created metadata row, not negative/assertion reads. */
async function ready(request: APIRequestContext, id: string, key: string): Promise<void> {
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    const got = await api(request, 'GET', `/api/ui-views/${id}`, undefined, { timeout: Math.max(1, deadline - Date.now()) });
    if (![200, 403, 503].includes(got.status)) throw new Error(`owned view setup HTTP ${got.status}`);
    if (got.status === 200 && resource(got.body).id === id && attributes(got.body).name === key) return;
    await new Promise(resolve => setTimeout(resolve, Math.min(100, Math.max(0, deadline - Date.now()))));
  }
  throw new Error('owned view setup exceeded five seconds');
}
export async function createView(request: APIRequestContext, def = definition(), extra: Json = {}): Promise<{ id: string; name: string }> {
  const key = viewKey();
  const made = await api(request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
    name: key, displayName: 'Acceptance view', active: true, published: true, requiredPermission: null, definition: def, ...extra,
  } } });
  expect(made.status, 'create owned view once').toBe(201);
  const id = String(resource(made.body).id);
  try { await ready(request, id, key); } catch (failure) {
    await dropView(request, id);
    throw failure;
  }
  return { id, name: key };
}
export async function dropView(request: APIRequestContext, id: string): Promise<void> {
  const reply = await api(request, 'DELETE', `/api/ui-views/${id}`);
  expect([204, 404], 'delete only owned view').toContain(reply.status);
}
export async function render(request: APIRequestContext, key: string, token?: string) {
  return api(request, 'GET', `/api/ui-views/${encodeURIComponent(key)}/render`, undefined, { token });
}
export async function validate(request: APIRequestContext, def: Json, published = true) {
  return api(request, 'POST', '/api/ui-view-validations', { data: { type: 'view-validations', attributes: { definition: def, published } } });
}
export async function signIn(page: Page, member = false): Promise<void> {
  const prefix = member ? 'UI_MEMBER_' : 'UI_';
  const username = required(`${prefix}USERNAME`), password = required(`${prefix}PASSWORD`);
  registerRunSecret(password);
  // kn-identity answers the form 503 while it is busy; the refused attempt changed nothing, so
  // sign-in starts again, as a person would, backing off 1, 2, then 4 s for five more tries (about
  // 15 s): kn-identity stayed busy for 8 s in gate 43122099218 (all-in-one). Any other answer goes on.
  for (let attempt = 1; ; attempt++) {
    // The login page's own start can meet the same busy 503 at the authorize endpoint (gate
    // 42879191033, all-in-one); the browser then stays on that answer, so sign-in starts again too.
    const busy = page.waitForResponse(reply => reply.request().isNavigationRequest() && reply.status() === 503 &&
      new URL(reply.url()).pathname.endsWith('/oauth2/authorize'), { timeout: 45_000 })
      .then(() => 'busy' as const, () => new Promise<never>(() => undefined));
    await page.goto(`/${required('UI_TENANT_SLUG')}/login`);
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
