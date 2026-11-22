/**
 * P5/03 password recovery and email verification (specs/p5/03-password-recovery.md): the
 * "Forgot password?" link and request, the mailed reset link on the claim page, the verification
 * command, its mailed link and landing, and the user's `emailVerifiedAt`. Not a test file.
 *
 * Mail is read with Node's fetch, so an emailed token never enters a Playwright trace. Every token
 * is registered with the run's secret inventory before it is kept, and never put in a message.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { formWith, type Browser, type Form, type Page } from './auth';
import { openSignIn, type Authorization } from './federation';
import { admin, api, attrs, env, isRecord, optional, show, type Client, type Json, type Reply } from './sign-in';
import { decodeEntities } from './entities';

export const ENABLED = 'identity.password-reset.enabled';
export const RESET_MAX = 'identity.password-reset.max-requests';
export const RESET_WINDOW = 'identity.password-reset.window-seconds';

// ---------------------------------------------------------------------------------------------
// Mail (Mailpit)
// ---------------------------------------------------------------------------------------------

export function needsMailpit(): void {
  if (optional('MAILPIT_URL') === null) throw new Error('P5/03 needs the disposable MAILPIT_URL sink (README.md)');
}

async function mailJson(path: string): Promise<Json> {
  const response = await fetch(`${String(optional('MAILPIT_URL')).replace(/\/+$/, '')}${path}`, { signal: AbortSignal.timeout(10_000) });
  expect(response.status, 'the Mailpit read').toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

/** The ids of every message sent to `email`. */
export async function mailIds(email: string): Promise<string[]> {
  const body = await mailJson(`/api/v1/search?query=${encodeURIComponent(`to:"${email}"`)}`);
  return (Array.isArray(body.messages) ? body.messages.filter(isRecord) : []).map((m) => String(m.ID));
}

/** Waits `ms`, then answers whether any message to `email` arrived that is not in `before`. */
export async function mailArrivedWithin(email: string, before: readonly string[], ms = 5_000): Promise<boolean> {
  await new Promise((resolve) => setTimeout(resolve, ms));
  return (await mailIds(email)).some((id) => !before.includes(id));
}

/** `claim` (a reset link, `I/claim#…`) or `verify-email` (`I/verify-email#…`). */
export type LinkPage = 'claim' | 'verify-email';

export interface LinkMail {
  readonly id: string;
  readonly subject: string;
  /** `I/<page>#<token>`: a run secret. */
  readonly link: string;
}

function linksTo(body: string, issuer: string, page: LinkPage): string[] {
  return [...new Set([...body.matchAll(/https?:\/\/[^\s<>"']+/g)].map((m) => m[0]).filter((candidate) => {
    try {
      const url = new URL(decodeEntities(candidate));
      return `${url.origin}${url.pathname}` === `${issuer}/${page}` && url.search === '' && /^#[A-Za-z0-9_-]{43}$/.test(url.hash);
    } catch { return false; }
  }))];
}

/** Waits for one new message to `email`, not in `before`, holding a link to `I/<page>`. */
export async function nextLinkMail(email: string, before: readonly string[], page: LinkPage, issuer: string = env.issuer): Promise<LinkMail> {
  const seen = new Set(before);
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    for (const id of await mailIds(email)) {
      if (seen.has(id)) continue;
      seen.add(id);
      const message = await mailJson(`/api/v1/message/${encodeURIComponent(id)}`);
      const links = linksTo(`${String(message.Text ?? '')}\n${String(message.HTML ?? '')}`, issuer, page);
      if (links.length === 0) continue;
      expect(links.length, 'one distinct link per message').toBe(1);
      const token = new URL(links[0]).hash.slice(1);
      registerRunSecret(token);
      const subject = String(message.Subject ?? '');
      expect(subject.includes(token), 'the token is never in the subject').toBe(false);
      return { id, subject, link: links[0] };
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error(`no mail with a ${page} link arrived within 60 s`);
}

// ---------------------------------------------------------------------------------------------
// Pages
// ---------------------------------------------------------------------------------------------

/** True when `page` holds an element with the id `id`. */
export function hasId(page: Page, id: string): boolean {
  return new RegExp(`<[^>]*\\bid="${id}"`).test(page.text);
}

/** The `href` of the anchor `<a id="<id>">`, absolute, or null. */
export function hrefOf(page: Page, id: string): string | null {
  for (const match of page.text.matchAll(/<a\b([^>]*)>/gi)) {
    if (!new RegExp(`\\bid="${id}"`).test(match[1])) continue;
    const href = match[1].match(/\bhref="([^"]*)"/);
    return href === null ? null : new URL(decodeEntities(href[1]), page.url).toString();
  }
  return null;
}

/** The body of an answer without the echoed address and the pending request's ids. */
export function comparable(page: Page, email: string): string {
  return page.text.split(email).join('<email>').replace(/name="auth_request" value="[^"]*"/g, '').replace(/auth_request=[^"&]*/g, '');
}

// ---------------------------------------------------------------------------------------------
// The request
// ---------------------------------------------------------------------------------------------

export interface ResetRequest {
  readonly signIn: Page;
  readonly auth: Authorization;
  readonly answer: Page;
}

/**
 * Opens tenant A's sign-in page in `browser`, follows "Forgot password?" and asks for a reset link
 * for `email`, as a user does.
 */
export async function requestReset(browser: Browser, email: string, issuer: string = env.issuer): Promise<ResetRequest> {
  const { page, auth } = await openSignIn(browser, issuer);
  const href = hrefOf(page, 'forgot-password');
  expect(href, 'the sign-in page links to the forgot-password page').not.toBeNull();
  const forgot = await browser.get(String(href));
  expect(forgot.status, forgot.text.slice(0, 200)).toBe(200);
  const form = formWith(forgot, 'email');
  expect(form, 'the forgot-password page has its form').not.toBeNull();
  const answer = await browser.postForm((form as Form).action, { ...(form as Form).hidden, email });
  return { signIn: page, auth, answer };
}

/** Asks for a reset link for `email` and answers the mailed link. */
export async function mailedReset(browser: Browser, email: string): Promise<ResetRequest & { mail: LinkMail }> {
  const before = await mailIds(email);
  const asked = await requestReset(browser, email);
  expect(asked.answer.status).toBe(200);
  expect(hasId(asked.answer, 'password-reset-sent'), 'the "Check your email" page').toBe(true);
  return { ...asked, mail: await nextLinkMail(email, before, 'claim') };
}

// ---------------------------------------------------------------------------------------------
// The reset (the claim page) and the verification landing
// ---------------------------------------------------------------------------------------------

/** Opens a mailed reset link and posts `password` with the fragment's token, as the page's script does. */
export async function setPassword(browser: Browser, link: string, password: string, confirm: string = password): Promise<Page> {
  const page = await browser.get(link.split('#')[0]);
  expect(page.status, page.text.slice(0, 200)).toBe(200);
  const form = formWith(page, 'newPassword');
  expect(form, 'the claim page has the password form').not.toBeNull();
  return browser.postForm((form as Form).action, {
    ...(form as Form).hidden, token: new URL(link).hash.slice(1), newPassword: password, confirmPassword: confirm,
  });
}

/** The "Link expired" page of the claim page: `400`, with the way to a new link. */
export function expectLinkExpired(page: Page): void {
  expect(page.status, page.text.slice(0, 200)).toBe(400);
  // The page is autoescaped (`/` is `&#x2f;`): match the decoded text.
  expect(decodeEntities(page.text), 'the expired page offers a new link').toMatch(/href="[^"]*\/forgot-password[^"]*"/);
}

export interface Landing {
  readonly page: Page;
  readonly form: Form | null;
}

/** `GET` of a mailed verification link: the landing page. The fragment never reaches the server. */
export async function landVerification(browser: Browser, link: string): Promise<Landing> {
  const page = await browser.get(link.split('#')[0]);
  return { page, form: formWith(page, 'token') };
}

/** Lands on a verification link and posts it, as the page's script and button do. */
export async function verify(browser: Browser, link: string): Promise<Page> {
  const { page, form } = await landVerification(browser, link);
  expect(page.status, page.text.slice(0, 200)).toBe(200);
  expect(form, 'the landing page has the verify form').not.toBeNull();
  return browser.postForm((form as Form).action, { ...(form as Form).hidden, token: new URL(link).hash.slice(1) });
}

// ---------------------------------------------------------------------------------------------
// The verification command and the fact
// ---------------------------------------------------------------------------------------------

/** `POST I/email-verifications` for `userId` as `client` (a code-flow access token or a PAT). */
export async function askVerification(request: APIRequestContext, userId: string, client: Client = admin(), issuer: string = env.issuer): Promise<Reply> {
  return api(request, 'POST', `${issuer}/email-verifications`, { data: { type: 'email-verifications', attributes: { userId } } }, { base: '', token: client.token });
}

/** The user's `emailVerifiedAt` (null when not verified). */
export async function verifiedAt(request: APIRequestContext, userId: string, client: Client = admin()): Promise<unknown> {
  const read = await api(request, 'GET', `/api/users/${encodeURIComponent(userId)}`, undefined, client);
  expect(read.status, show(read)).toBe(200);
  const data = isRecord(read.body.data) ? read.body.data : {};
  return attrs(data).emailVerifiedAt ?? null;
}

/** Waits until the user's `emailVerifiedAt` is set (`true`) or empty (`false`). */
export async function expectVerified(request: APIRequestContext, userId: string, verified: boolean): Promise<void> {
  await expect.poll(async () => (await verifiedAt(request, userId)) !== null, { timeout: 30_000 }).toBe(verified);
}

/** Userinfo with `accessToken`: the whole JSON answer. */
export async function userinfo(request: APIRequestContext, accessToken: string, issuer: string = env.issuer): Promise<Json> {
  const answer = await request.get(`${issuer}/userinfo`, { headers: { Authorization: `Bearer ${accessToken}`, Accept: 'application/json' }, failOnStatusCode: false });
  expect(answer.status(), (await answer.text()).slice(0, 200)).toBe(200);
  const body: unknown = await answer.json();
  return isRecord(body) ? body : {};
}

/**
 * Waits for a `password-reset.refused` entry with `reason` whose entry names `needle` (the typed
 * address, as `actor.login`, or the user's id), so an older entry of another case never matches.
 */
export async function refusal(request: APIRequestContext, reason: string, needle: string, client: Client = admin()): Promise<void> {
  await expect.poll(async () => {
    const listed = await api(request, 'GET', `/api/audit-events?filter[eventType][eq]=password-reset.refused&sort=-occurredAt&page[size]=50`, undefined, client);
    const events = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
    return events.some((event) => {
      const details = attrs(event).details;
      return isRecord(details) && details.reason === reason && JSON.stringify(event).includes(needle);
    });
  }, { timeout: 30_000 }).toBe(true);
}
