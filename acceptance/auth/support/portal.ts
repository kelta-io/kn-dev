/**
 * P5/10 portal sign-in (specs/p5/10-portal-sign-in.md): portal users, the `magic-link` method, the
 * mailed sign-in links (magic link and portal invite) read from the disposable Mailpit sink, the
 * request, the landing and the redemption, and the portal home. Not a test file.
 *
 * Mail is read with Node's fetch, so an emailed token never enters a Playwright trace. Every token
 * is registered with the run's secret inventory before it is kept, and never put in a message.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { formWith, uniqueEmail, type Browser, type Form, type Page } from './auth';
import { methodForm, openSignIn, type Authorization } from './federation';
import {
  admin, api, attrs, createRow, dropRow, env, isRecord, optional, platformBase, patchRow, rowBy, rows, show, writeTenantSetting, type Client, type Json,
  type Reply, type Undo,
} from './sign-in';
import { decodeEntities } from './entities';

export const METHOD = 'magic-link';

// ---------------------------------------------------------------------------------------------
// Mail (Mailpit)
// ---------------------------------------------------------------------------------------------

export function needsMailpit(): void {
  if (optional('MAILPIT_URL') === null) throw new Error('P5/10 needs the disposable MAILPIT_URL sink (README.md)');
}

function mailpit(path: string): string {
  return `${String(optional('MAILPIT_URL')).replace(/\/+$/, '')}${path}`;
}

async function mailJson(path: string): Promise<Json> {
  const response = await fetch(mailpit(path), { signal: AbortSignal.timeout(10_000) });
  expect(response.status, 'the Mailpit read').toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

/** The ids of every message sent to `email`. */
export async function mailIds(email: string): Promise<string[]> {
  const body = await mailJson(`/api/v1/search?query=${encodeURIComponent(`to:"${email}"`)}`);
  return (Array.isArray(body.messages) ? body.messages.filter(isRecord) : []).map((m) => String(m.ID));
}

export interface SignInMail {
  readonly id: string;
  readonly subject: string;
  /** `I/magic-link/continue#<token>`: a run secret. */
  readonly link: string;
}

/** The sign-in links (`I/magic-link/continue#<43 chars>`) of a message body. */
function signInLinks(body: string, issuer: string): string[] {
  return [...new Set([...body.matchAll(/https?:\/\/[^\s<>"']+/g)].map((m) => m[0]).filter((candidate) => {
    try {
      const url = new URL(decodeEntities(candidate));
      return `${url.origin}${url.pathname}` === `${issuer}/magic-link/continue` && url.search === '' && /^#[A-Za-z0-9_-]{43}$/.test(url.hash);
    } catch { return false; }
  }))];
}

/** Waits for one new message to `email`, not in `before`, holding a sign-in link. */
export async function nextSignInMail(email: string, before: readonly string[], issuer: string = env.issuer): Promise<SignInMail> {
  const seen = new Set(before);
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    for (const id of await mailIds(email)) {
      if (seen.has(id)) continue;
      seen.add(id);
      const message = await mailJson(`/api/v1/message/${encodeURIComponent(id)}`);
      const links = signInLinks(`${String(message.Text ?? '')}\n${String(message.HTML ?? '')}`, issuer);
      if (links.length === 0) continue;
      expect(links.length, 'one distinct sign-in link per message').toBe(1);
      const token = new URL(links[0]).hash.slice(1);
      registerRunSecret(token);
      const subject = String(message.Subject ?? '');
      expect(subject.includes(token), 'the token is never in the subject').toBe(false);
      return { id, subject, link: links[0] };
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error('no sign-in mail arrived within 60 s');
}

/** Waits `ms`, then answers whether any message to `email` arrived that is not in `before`. */
export async function mailArrivedWithin(email: string, before: readonly string[], ms = 5_000): Promise<boolean> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  return (await mailIds(email)).some((id) => !before.includes(id));
}

// ---------------------------------------------------------------------------------------------
// The method and portal users
// ---------------------------------------------------------------------------------------------

/** Makes tenant A's `magic-link` method enabled and offered to PORTAL, and restores it after the case. */
export async function magicLinkMethod(request: APIRequestContext, undo: Undo, attributes: Json = {}, client: Client = admin()): Promise<Json> {
  const wanted = { kind: METHOD, enabled: true, userTypes: ['PORTAL'], position: 200, ...attributes };
  const existing = await rowBy(request, 'auth-methods', 'name', METHOD, client);
  if (existing === undefined) {
    const id = await createRow(request, 'auth-methods', { name: METHOD, ...wanted }, client);
    undo.add(() => dropRow(request, 'auth-methods', id, client));
  } else {
    const before = attrs(existing);
    const changed = await patchRow(request, 'auth-methods', String(existing.id), { ...wanted, kind: undefined }, client);
    expect(changed.status, show(changed)).toBe(200);
    undo.add(async () => {
      await patchRow(request, 'auth-methods', String(existing.id), { enabled: before.enabled, userTypes: before.userTypes, position: before.position, label: before.label ?? null, profiles: before.profiles ?? null }, client);
    });
  }
  const row = await rowBy(request, 'auth-methods', 'name', METHOD, client);
  expect(row, 'the magic-link method exists').toBeDefined();
  return row as Json;
}

export async function profileIdOf(request: APIRequestContext, name: string, client: Client = admin()): Promise<string> {
  const found = await rowBy(request, 'profiles', 'name', name, client);
  expect(found, `the profile ${name}`).toBeDefined();
  return String((found as Json).id);
}

export interface PortalUser {
  readonly id: string;
  readonly email: string;
}

/** `POST /api/users` with `userType` (default PORTAL); answers the raw reply. */
export async function postUser(request: APIRequestContext, email: string, userType = 'PORTAL', profile = 'Portal User', extra: Json = {}, client: Client = admin()): Promise<Reply> {
  return api(request, 'POST', '/api/users', {
    data: {
      type: 'users',
      attributes: { email, firstName: 'Portal', lastName: 'Acceptance', userType, ...extra },
      relationships: { profileId: { data: { type: 'profiles', id: await profileIdOf(request, profile, client) } } },
    },
  }, client);
}

/** Creates an ACTIVE portal user and deactivates it after the case. */
export async function portalUser(request: APIRequestContext, undo: Undo, email: string = uniqueEmail('acc-p510'), client: Client = admin()): Promise<PortalUser> {
  const made = await postUser(request, email, 'PORTAL', 'Portal User', {}, client);
  expect(made.status, show(made)).toBe(201);
  const id = String(isRecord(made.body.data) ? made.body.data.id : '');
  undo.add(() => setStatus(request, id, 'INACTIVE', client).then(() => undefined));
  return { id, email };
}

export async function setStatus(request: APIRequestContext, id: string, status: string, client: Client = admin()): Promise<Reply> {
  return patchRow(request, 'users', id, { status }, client);
}

/** Sets tenant A's `identity.auto-invite-on-create`, restored after the case. */
export async function autoInvite(request: APIRequestContext, undo: Undo, value: boolean, client: Client = admin()): Promise<void> {
  undo.add(await writeTenantSetting(request, 'identity.auto-invite-on-create', value, client));
}

/**
 * Sets a quota for tenant A as the platform operator (quotas are platform-set, spec p2/06) and
 * answers the restore step; null without PLATFORM_TOKEN. As support/provisioning.ts's seatLimit.
 */
export async function quotaLimit(request: APIRequestContext, key: string, value: number): Promise<(() => Promise<void>) | null> {
  const token = optional('PLATFORM_TOKEN');
  if (token === null) return null;
  const me = await api(request, 'GET', '/api/me');
  const data = isRecord(me.body.data) ? me.body.data : {};
  const relationships = isRecord(data.relationships) ? data.relationships : {};
  const tenant = isRecord(relationships.tenant) && isRecord(relationships.tenant.data) ? relationships.tenant.data : {};
  const operator: Client = { base: platformBase(), token };
  const path = `/api/admin/tenants/${encodeURIComponent(String(tenant.id))}/setting-values`;
  const listed = rows(await api(request, 'GET', `${path}?filter[key]=${encodeURIComponent(key)}`, undefined, operator));
  const before = listed.find((row) => attrs(row).key === key && attrs(row).scope === 'tenant');
  if (before === undefined) {
    const made = await api(request, 'POST', path, { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } }, operator);
    expect(made.status, show(made)).toBe(201);
    const id = String(isRecord(made.body.data) ? made.body.data.id : '');
    return async () => { expect([204, 404]).toContain((await api(request, 'DELETE', `${path}/${id}`, undefined, operator)).status); };
  }
  const id = String(before.id);
  const write = (next: unknown) => api(request, 'PATCH', `${path}/${id}`, { data: { type: 'setting-values', id, attributes: { value: next } } }, operator);
  expect((await write(value)).status).toBe(200);
  return async () => { expect((await write(attrs(before).value)).status).toBe(200); };
}

/** `POST I/user-invitations` with the admin's session (spec p2/17's command). */
export async function invite(request: APIRequestContext, userId: string, client: Client = admin(), issuer: string = env.issuer): Promise<Reply> {
  return api(request, 'POST', '/user-invitations', { data: { type: 'user-invitations', attributes: { userId } } }, { base: issuer, token: client.token });
}

// ---------------------------------------------------------------------------------------------
// The request, the landing and the redemption
// ---------------------------------------------------------------------------------------------

export interface Request {
  readonly page: Page;
  readonly auth: Authorization;
  readonly answer: Page;
  /** Milliseconds from the post to its answer. */
  readonly ms: number;
}

/** Opens tenant A's sign-in page in `browser` and asks for a link for `email`. */
export async function requestLink(browser: Browser, email: string, method: string = METHOD, issuer: string = env.issuer): Promise<Request> {
  // A method written just before reaches each replica through its ConfigChanged handler (rule 3):
  // with two replicas the first page can come from the one that has not run it yet, so poll.
  let opened = await openSignIn(browser, issuer);
  let form = methodForm(opened.page, method);
  const deadline = Date.now() + 15_000;
  while (form === null && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    opened = await openSignIn(browser, issuer);
    form = methodForm(opened.page, method);
  }
  const { page, auth } = opened;
  expect(form, `the sign-in page offers ${method}`).not.toBeNull();
  const started = Date.now();
  const answer = await browser.postForm((form as Form).action, { ...(form as Form).hidden, email });
  return { page, auth, answer, ms: Date.now() - started };
}

export function sentNotice(page: Page): boolean {
  return /<[^>]*\bid="magic-link-sent"/.test(page.text);
}

export function expiredNotice(page: Page): boolean {
  return /<[^>]*\bid="magic-link-expired"/.test(page.text);
}

/** The body of the answer without the echoed address and the pending request's ids. */
export function comparable(page: Page, email: string): string {
  return page.text.split(email).join('<email>').replace(/name="auth_request" value="[^"]*"/g, '').replace(/auth_request=[^"&]*/g, '');
}

export interface Landing {
  readonly page: Page;
  readonly form: Form | null;
}

/** `GET` of a mailed link: the landing page. The fragment never reaches the server. */
export async function land(browser: Browser, link: string): Promise<Landing> {
  const page = await browser.get(link.split('#')[0]);
  return { page, form: formWith(page, 'csrf') };
}

/** Lands on `link` and posts Continue with the fragment's token, as the page's script does. */
export async function continueLink(browser: Browser, link: string): Promise<Page> {
  const { page, form } = await land(browser, link);
  expect(page.status, page.text.slice(0, 200)).toBe(200);
  expect(form, 'the landing page has the Continue form').not.toBeNull();
  return browser.postForm((form as Form).action, { ...(form as Form).hidden, token: new URL(link).hash.slice(1) });
}

export function confirmNotice(page: Page): boolean {
  return /<[^>]*\bid="magic-link-confirm"/.test(page.text);
}

/**
 * Lands and continues in `browser`; in another browser (no matching pending request) the first post
 * answers the "Continue as" page, and this posts its confirm form (spec redeem step 4).
 */
export async function continueAndConfirm(browser: Browser, link: string): Promise<Page> {
  const first = await continueLink(browser, link);
  if (!confirmNotice(first)) return first;
  const form = formWith(first, 'confirm');
  expect(form, 'the confirm page has its form').not.toBeNull();
  return browser.postForm((form as Form).action, { ...(form as Form).hidden, token: new URL(link).hash.slice(1) });
}

/** Follows redirects from `page` on any origin up to the client's redirect URI; null if none reaches it. */
export async function toClient(browser: Browser, page: Page): Promise<{ last: Page; code: URL | null }> {
  let current = page;
  for (let hop = 0; hop < 10 && current.location !== null; hop += 1) {
    if (current.location.startsWith(env.redirectUri)) return { last: current, code: new URL(current.location) };
    current = await browser.get(current.location);
  }
  return { last: current, code: null };
}

// ---------------------------------------------------------------------------------------------
// The portal in the shell
// ---------------------------------------------------------------------------------------------

/** `GET /api/ui/manifest` as `client`: the whole document. */
export async function manifest(request: APIRequestContext, client: Client): Promise<Json> {
  const read = await api(request, 'GET', '/api/ui/manifest', undefined, client);
  expect(read.status, show(read)).toBe(200);
  return read.body;
}

/** The manifest's `attributes.home`: the route id the caller lands on, or null. */
export function homeOf(doc: Json): unknown {
  const data = isRecord(doc.data) ? doc.data : {};
  return isRecord(data.attributes) ? (data.attributes.home ?? null) : undefined;
}
