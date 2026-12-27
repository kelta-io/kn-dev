/**
 * Helpers of slice p5/05's cases (kn-dev spec specs/p5/05-mfa.md). Not a test file. TOTP is
 * computed here from the seed the enrolment page shows (RFC 6238: SHA-1, 6 digits, 30 s), so the
 * cases need no authenticator app.
 */
import { storedId } from '../../support/wire';
import { createHmac } from 'node:crypto';
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { credentialRequest } from '../../support/credential-results';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import {
  adminForMutation, appOrigin, as, attemptSignIn, call, claimPassword, createUser, env, follow, formWith, isRecord, randomToken, show, withBrowser,
  type ApiClient, type ApiResult, type Attempt, type Browser, type Form, type Page, type TestUser,
} from './auth';
import { attrs, changeRow, createRow, dropRow, passwordMethod, type Json } from './sign-in';
import { decodeEntities } from './entities';

export const TYPE = 'auth-methods';

// ---------------------------------------------------------------------------------------------
// TOTP
// ---------------------------------------------------------------------------------------------

const BASE32 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ234567';

/** RFC 4648 base32 (no padding, any case) to bytes. */
export function base32Decode(text: string): Buffer {
  const clean = text.replace(/[\s=]/g, '').toUpperCase();
  let bits = 0;
  let value = 0;
  const out: number[] = [];
  for (const char of clean) {
    const index = BASE32.indexOf(char);
    if (index < 0) {
      throw new Error(`not base32: ${char}`);
    }
    value = (value << 5) | index;
    bits += 5;
    if (bits >= 8) {
      out.push((value >>> (bits - 8)) & 0xff);
      bits -= 8;
    }
  }
  return Buffer.from(out);
}

/** The current TOTP time step. */
export function currentStep(): number {
  return Math.floor(Date.now() / 1000 / 30);
}

/** The 6-digit TOTP code of `seed` (base32) at `step` (RFC 6238 with HMAC-SHA-1). */
export function totp(seed: string, step: number = currentStep()): string {
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const mac = createHmac('sha1', base32Decode(seed)).update(counter).digest();
  const offset = mac[mac.length - 1] & 0x0f;
  const binary = ((mac[offset] & 0x7f) << 24) | (mac[offset + 1] << 16) | (mac[offset + 2] << 8) | mac[offset + 3];
  return String(binary % 1_000_000).padStart(6, '0');
}

/** A 6-digit code that is not `seed`'s at any step near now. */
export function wrongCode(seed: string): string {
  const near = new Set([-2, -1, 0, 1, 2].map((d) => totp(seed, currentStep() + d)));
  for (let n = 0; ; n += 1) {
    const candidate = String((123_456 + n * 7_919) % 1_000_000).padStart(6, '0');
    if (!near.has(candidate)) {
      return candidate;
    }
  }
}

/** Waits until the next TOTP step starts, so a fresh code exists. */
export async function nextStep(): Promise<void> {
  const ms = 30_000 - (Date.now() % 30_000) + 250;
  await new Promise((resolve) => setTimeout(resolve, ms));
}

// ---------------------------------------------------------------------------------------------
// The pages (spec C7, C8)
// ---------------------------------------------------------------------------------------------

/** The text of the element with `id`, tags removed, or null. */
export function elementText(page: Page, id: string): string | null {
  const match = page.text.match(new RegExp(`<([a-z0-9]+)\\b[^>]*\\bid\\s*=\\s*["']${id}["'][^>]*>([\\s\\S]*?)</\\1>`, 'i'));
  return match === null ? null : match[2].replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();
}

/** The `href` of the element with `id`, or null. */
export function elementHref(page: Page, id: string): string | null {
  const match = page.text.match(new RegExp(`<a\\b[^>]*\\bid\\s*=\\s*["']${id}["'][^>]*>`, 'i'));
  const href = match === null ? null : match[0].match(/href\s*=\s*"([^"]*)"/i);
  return href === null || href === undefined ? null : decodeEntities(href[1]);
}

/** The enrolment page's seed (`#mfa-secret`); fails the case unless the page is the enrolment page. */
export function seedOf(page: Page): string {
  expect(page.status, page.text.slice(0, 300)).toBe(200);
  const seed = elementText(page, 'mfa-secret');
  expect(seed, `the enrolment page shows the seed; got ${page.text.slice(0, 300)}`).not.toBeNull();
  registerRunSecret(seed as string);
  return (seed as string).replace(/\s/g, '');
}

/** The recovery codes of the codes page (`#recovery-codes`). */
export function recoveryCodesOf(page: Page): string[] {
  const list = page.text.match(/<ol\b[^>]*\bid\s*=\s*["']recovery-codes["'][^>]*>([\s\S]*?)<\/ol>/i);
  expect(list, `the codes page lists the recovery codes; got ${page.text.slice(0, 300)}`).not.toBeNull();
  const codes = [...(list as RegExpMatchArray)[1].matchAll(/<li\b[^>]*>([\s\S]*?)<\/li>/gi)]
    .map((m) => m[1].replace(/<[^>]*>/g, '').trim());
  for (const code of codes) {
    registerRunSecret(code);
  }
  return codes;
}

/** Posts `fields` to the page's form that has `field`; fails the case when there is none. */
export async function submit(browser: Browser, page: Page, field: string, fields: Record<string, string>): Promise<Page> {
  const form = formWith(page, field);
  expect(form, `a form with ${field}; got ${page.status}: ${page.text.slice(0, 300)}`).not.toBeNull();
  return browser.postForm((form as Form).action, { ...(form as Form).hidden, ...fields });
}

/** Is this the challenge page (a form with `code` and one with `recovery_code`)? */
export function isChallenge(page: Page): boolean {
  return page.status === 200 && formWith(page, 'recovery_code') !== null && formWith(page, 'code') !== null;
}

/** Is this the enrolment page? */
export function isEnrolment(page: Page): boolean {
  return page.status === 200 && elementText(page, 'mfa-secret') !== null && formWith(page, 'code') !== null;
}

/** Enrols from the enrolment page: returns the seed, the recovery codes and the step used. */
export async function enrol(browser: Browser, page: Page): Promise<{ seed: string; codes: string[]; step: number; codesPage: Page }> {
  const seed = seedOf(page);
  const step = currentStep();
  const codesPage = await submit(browser, page, 'code', { code: totp(seed, step) });
  return { seed, codes: recoveryCodesOf(codesPage), step, codesPage };
}

/** Continues from the codes page; returns the callback with a code, or null. */
export async function continueSignIn(browser: Browser, codesPage: Page): Promise<URL | null> {
  const continued = await submit(browser, codesPage, 'mfa_request', {});
  return follow(browser, continued);
}

/** Answers the challenge with a TOTP code; returns the page and the callback, if any. */
export async function answerCode(browser: Browser, challenge: Page, code: string): Promise<{ page: Page; callback: URL | null }> {
  const page = await submit(browser, challenge, 'code', { code });
  return { page, callback: await follow(browser, page) };
}

/** Answers the challenge with a recovery code. */
export async function answerRecovery(browser: Browser, challenge: Page, code: string): Promise<{ page: Page; callback: URL | null }> {
  const page = await submit(browser, challenge, 'recovery_code', { recovery_code: code });
  return { page, callback: await follow(browser, page) };
}

/** Redeems a sign-in callback's code at the token endpoint; returns the access token. */
export async function redeem(browser: Browser, attempt: Attempt, callback: URL): Promise<string> {
  const url = `${env.issuer}/oauth2/token`;
  const answer = await credentialRequest(url, () => browser.request.post(url, {
    form: {
      grant_type: 'authorization_code', code: String(callback.searchParams.get('code')),
      redirect_uri: env.redirectUri, client_id: env.clientId, code_verifier: attempt.verifier,
    },
    headers: { Accept: 'application/json', Origin: appOrigin() }, failOnStatusCode: false, maxRedirects: 0,
  }), 'POST');
  const text = await answer.text();
  expect(answer.status(), text.slice(0, 300)).toBe(200);
  const token = String((JSON.parse(text) as Record<string, unknown>).access_token);
  registerRunSecret(token);
  return token;
}

// ---------------------------------------------------------------------------------------------
// Users with a factor
// ---------------------------------------------------------------------------------------------

export interface MfaUser extends TestUser {
  readonly password: string;
  readonly seed: string;
  readonly codes: string[];
  /** The step the enrolment used: it is spent. */
  readonly step: number;
}

/**
 * Signs `user` in once, enrols at the enrolment page and finishes the sign-in. The user's method
 * must require a factor (a profile rule, `withMfaProfile`).
 */
export async function enrolUser(
  playwright: PlaywrightWorkerArgs['playwright'],
  user: TestUser & { password: string },
): Promise<MfaUser> {
  return withBrowser(playwright, async (browser) => {
    const attempt = await attemptSignIn(browser, user.email, user.password);
    expect(isEnrolment(attempt.posted), `the enrolment page; got ${attempt.posted.status}: ${attempt.posted.text.slice(0, 300)}`).toBe(true);
    const { seed, codes, step, codesPage } = await enrol(browser, attempt.posted);
    const callback = await continueSignIn(browser, codesPage);
    expect(callback, 'continue finishes the sign-in with a code').not.toBeNull();
    return { ...user, seed, codes, step };
  });
}

// ---------------------------------------------------------------------------------------------
// The rule (spec C2, C4)
// ---------------------------------------------------------------------------------------------

/** The p5/05 C11 factor filter still carries a stored UUID. */
export async function factorsOf(request: APIRequestContext, api: ApiClient, issuer: string, userId: string): Promise<ApiResult> {
  return call(request, api, 'GET', `${issuer}/mfa-factors?filter[user]=${encodeURIComponent(storedId('usr', userId))}`);
}

/** The one factor resource of a `GET I/mfa-factors` answer, or null. */
export function oneFactor(result: ApiResult): Record<string, unknown> | null {
  expect(result.status, show(result)).toBe(200);
  const data = Array.isArray(result.body.data) ? result.body.data.filter(isRecord) : [];
  expect(data.length, show(result)).toBeLessThanOrEqual(1);
  return data[0] ?? null;
}

/**
 * Creates a scratch profile, sets the password method's rule to `profiles` with that profile alone
 * for the length of `run`, then puts the rule back. Only users of the scratch profile are asked, so
 * the tenant's admin is never affected. Afterwards every user still on the profile moves to
 * Standard User, so the profile's delete must succeed (spec C2 → Profiles in use: a user holds it).
 */
export async function withMfaProfile(
  request: APIRequestContext,
  run: (profile: string) => Promise<void>,
): Promise<void> {
  const profile = `acc-mfa-${randomToken(4).replace(/[^a-zA-Z0-9]/g, 'x')}`;
  const profileId = await createRow(request, 'profiles', { name: profile, description: 'p5/05 acceptance' });
  const row = await passwordMethod(request);
  const restore = await changeRow(request, TYPE, row, { mfa: { required: 'profiles', profiles: [profile] } });
  try {
    await new Promise((resolve) => setTimeout(resolve, Number(process.env.SETTLE_MS ?? '2000')));
    await run(profile);
  } finally {
    await restore();
    await releaseProfile(request, profileId);
    await dropRow(request, 'profiles', profileId);
  }
}

/** Moves every user of `profileId` to Standard User. */
async function releaseProfile(request: APIRequestContext, profileId: string): Promise<void> {
  const api = adminForMutation();
  const standard = await call(request, api, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('Standard User')}`);
  const standardId = String((Array.isArray(standard.body.data) ? standard.body.data.filter(isRecord) : [])[0]?.id);
  const held = await call(request, api, 'GET', `/api/users?filter[profileId][eq]=${encodeURIComponent(profileId)}&page[size]=100`);
  expect(held.status, show(held)).toBe(200);
  for (const user of Array.isArray(held.body.data) ? held.body.data.filter(isRecord) : []) {
    const id = String(user.id);
    const moved = await call(request, api, 'PATCH', `/api/users/${id}`, {
      data: { type: 'users', id, relationships: { profileId: { data: { type: 'profiles', id: standardId } } } },
    });
    expect(moved.status, show(moved)).toBe(200);
  }
}

/**
 * A new System Administrator who has just signed in: an admin client whose session is recent
 * enough for a reset (spec C11 → Step-up). The caller retires the user.
 */
export async function freshAdmin(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
): Promise<{ client: ApiClient; userId: string }> {
  const user = await userOf(playwright, request, api, 'System Administrator');
  const token = await withBrowser(playwright, async (browser) => {
    const attempt = await attemptSignIn(browser, user.email, user.password);
    expect(attempt.callback, attempt.posted.text.slice(0, 300)).not.toBeNull();
    return redeem(browser, attempt, attempt.callback as URL);
  });
  return { client: as(api, token, 'fresh admin'), userId: user.id };
}

/** The form of `page` whose action ends in `/mfa/cancel`, or null. */
export function cancelForm(page: Page): { action: string; hidden: Record<string, string> } | null {
  for (const match of page.text.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const raw = match[1].match(/action\s*=\s*"([^"]*)"/i)?.[1];
    if (raw === undefined) continue;
    const action = decodeEntities(raw);
    if (!new URL(action, page.url).pathname.endsWith('/mfa/cancel')) continue;
    const hidden: Record<string, string> = {};
    for (const input of match[2].matchAll(/<input\b[^>]*>/gi)) {
      const name = input[0].match(/name\s*=\s*"([^"]*)"/i)?.[1];
      if (name !== undefined && /type\s*=\s*"hidden"/i.test(input[0])) {
        hidden[name] = decodeEntities(input[0].match(/value\s*=\s*"([^"]*)"/i)?.[1] ?? '');
      }
    }
    return { action: new URL(action, page.url).toString(), hidden };
  }
  return null;
}

/** A new user of `profile` with a first password (claim link). */
export async function userOf(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  api: ApiClient,
  profile: string,
): Promise<TestUser & { password: string }> {
  const user = await createUser(request, api, profile);
  return { ...user, password: await claimPassword(playwright, request, api, user) };
}

/** The `mfa` member of the seeded password method. */
export async function passwordRule(request: APIRequestContext): Promise<Json> {
  return attrs(await passwordMethod(request)).mfa as Json;
}

/** `POST I/auth/direct-login` (test only, spec p1/09a). */
export async function directLogin(
  request: APIRequestContext,
  username: string,
  password: string,
): Promise<{ status: number; json: Record<string, unknown> }> {
  const send = () => request.post(`${env.issuer}/auth/direct-login`, {
    data: { username, password }, headers: { Accept: 'application/json' }, failOnStatusCode: false, maxRedirects: 0,
  });
  let answer = await send();
  // spec p2/11: an attempt holds its address permit through the failure floor; wait Retry-After
  for (let waits = 0; waits < 5 && answer.status() === 503 && answer.headers()['retry-after']; waits += 1) {
    await new Promise((resolve) => setTimeout(resolve, Number(answer.headers()['retry-after']) * 1000));
    answer = await send();
  }
  const text = await answer.text();
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : {};
  } catch {
    json = {};
  }
  if (typeof json.access_token === 'string') {
    registerRunSecret(json.access_token);
  }
  return { status: answer.status(), json };
}
