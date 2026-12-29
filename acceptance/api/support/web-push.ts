/**
 * P6.14 browser push: a member signed in through a connected app, the app's VAPID key, and the
 * browser push service stand-in (compose/push-stand-in.yaml). Not a test file.
 *
 * A browser enrolls only with an access token its member got through the app (`amr` `app`), so
 * `signInThrough` runs the code flow with PKCE as a browser does. The stand-in plays the browser
 * and its push service: it makes a subscription, keeps its private half, and reports what each
 * one received, decrypted.
 *
 * Environment, beyond ./tenancy.ts's: OIDC_ISSUER_BASE, and
 *   PUSH_STAND_IN_URL  required. The stand-in's admin API as this runner reaches it
 *                      (http://localhost:8034; http://push-stand-in:8080 in the gate). A case that
 *                      cannot reach it fails: it is never skipped (spec p6/14, test map).
 */
import { createHash, generateKeyPairSync, randomBytes } from 'node:crypto';
import { expect, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';

import { credentialRequest, credentialText, registerGeneratedSecret } from '../../support/credential-results';
import {
  admin,
  call,
  claimUser,
  createUser,
  isRecord,
  profileId,
  resourceOf,
  token,
  uniqueEmail,
  type ApiResult,
  type Client,
  type Resource,
} from './tenancy';

export const DEVICES = '/api/notify/push-devices';
/** The app's HTTPS origin, which its VAPID key names. No server answers it. */
export const ORIGIN = 'https://app.example.test';
const REDIRECT_URI = `${ORIGIN}/callback`;

type Playwright = PlaywrightWorkerArgs['playwright'];

function required(name: string): string {
  const value = (process.env[name] ?? '').trim().replace(/\/+$/, '');
  if (value === '') throw new Error(`${name} is required (see ../README.md)`);
  return value;
}

function attributesOf(result: ApiResult): Record<string, unknown> {
  return resourceOf(result).attributes;
}

// ---------------------------------------------------------------------------------------------
// The app and its key
// ---------------------------------------------------------------------------------------------

export interface WebApp {
  readonly id: string;
  readonly clientId: string;
  /** The app's VAPID credential: its id, version and public key. */
  readonly key: Resource;
  readonly keyVersion: string;
  readonly publicKey: string;
}

function p256(): { publicKey: string; privateKey: string } {
  const { privateKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
  const { d, x, y } = privateKey.export({ format: 'jwk' });
  const point = Buffer.concat([Buffer.from([4]), Buffer.from(String(x), 'base64url'), Buffer.from(String(y), 'base64url')]);
  registerGeneratedSecret(String(d));
  return { publicKey: point.toString('base64url'), privateKey: String(d) };
}

/** A public web app and its current VAPID key, made by `owner`'s admin. */
export async function webApp(request: APIRequestContext, owner: Client = admin): Promise<WebApp> {
  const made = await call(request, owner, 'POST', '/api/connected-apps', {
    data: {
      type: 'connected-apps',
      attributes: {
        name: `acc-p614-${token()}`,
        clientType: 'public',
        grantTypes: ['authorization_code'],
        scopes: ['openid', 'email', 'api'],
        redirectUris: [REDIRECT_URI],
        requireConsent: false,
      },
    },
  });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  const app = resourceOf(made);
  const clientId = String(app.attributes.clientId);
  const { publicKey, privateKey } = p256();
  const keyVersion = `v-${token()}`;
  const key = await call(request, owner, 'POST', '/api/credentials', {
    data: {
      type: 'credentials',
      attributes: {
        name: `acc-p614-${token()}`,
        credentialType: 'web-push-vapid',
        properties: { appId: clientId, origin: ORIGIN, keyVersion, publicKey, contact: 'mailto:push@example.test', state: 'current' },
        secret: { privateKey },
      },
    },
  });
  expect(key.status, `create the VAPID key: ${key.status}`).toBe(201);
  expect(JSON.stringify(key.body)).not.toContain(privateKey);
  return { id: app.id, clientId, key: resourceOf(key), keyVersion, publicKey };
}

/** Deletes the app's key, then the app (cleanup; any status). */
export async function dropApp(request: APIRequestContext, app: WebApp | null, owner: Client = admin): Promise<void> {
  if (app === null) return;
  await call(request, owner, 'DELETE', `/api/credentials/${app.key.id}`);
  await call(request, owner, 'DELETE', `/api/connected-apps/${app.id}`);
}

// ---------------------------------------------------------------------------------------------
// A member, signed in through the app
// ---------------------------------------------------------------------------------------------

export interface Member {
  readonly id: string;
  readonly email: string;
  readonly password: string;
}

/** A tenant A member on the Standard User profile, with a password. */
export async function newMember(playwright: Playwright, request: APIRequestContext): Promise<Member> {
  const email = uniqueEmail('acc-p614');
  const id = await createUser(request, { email, username: email, firstName: 'Push', lastName: 'Member', profileId: await profileId(request, admin, 'Standard User') });
  const claimed = await claimUser(playwright, request, admin, id);
  expect([200, 302, 303], 'the claim').toContain(claimed.status);
  return { id, email, password: claimed.password };
}

/** The issuer's URL on OIDC_ISSUER_BASE's origin (its documents name the public one). */
function reach(url: string): string {
  const target = new URL(url);
  return `${new URL(required('OIDC_ISSUER_BASE')).origin}${target.pathname}${target.search}`;
}

function decoded(text: string): string {
  return text
    .replace(/&#x([0-9a-f]+);/gi, (_, hex: string) => String.fromCodePoint(Number.parseInt(hex, 16)))
    .replace(/&#([0-9]+);/g, (_, dec: string) => String.fromCodePoint(Number.parseInt(dec, 10)))
    .replace(/&quot;/g, '"')
    .replace(/&amp;/g, '&');
}

function attribute(tag: string, name: string): string | null {
  const found = new RegExp(`\\s${name}\\s*=\\s*"([^"]*)"`, 'i').exec(tag);
  return found === null ? null : decoded(found[1]);
}

/** The password form of a sign-in page: where it posts and its hidden fields. */
function passwordForm(html: string, page: string): { action: string; fields: Record<string, string> } | null {
  for (const [, open, inner] of html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)) {
    const inputs = [...inner.matchAll(/<input\b[^>]*>/gi)].map(([tag]) => tag);
    if (!inputs.some((tag) => attribute(tag, 'name') === 'password')) continue;
    const fields: Record<string, string> = {};
    for (const tag of inputs) {
      const name = attribute(tag, 'name');
      if (name !== null && attribute(tag, 'type')?.toLowerCase() === 'hidden') fields[name] = attribute(tag, 'value') ?? '';
    }
    return { action: new URL(attribute(open, 'action') ?? page, page).toString(), fields };
  }
  return null;
}

/** Signs `person` in through `app` with a password; answers the API client of the app's token. */
export async function signInThrough(playwright: Playwright, app: WebApp, person: Member): Promise<Client> {
  const slug = new URL(admin.base).pathname.replace(/^\/+/, '');
  const issuer = `${required('OIDC_ISSUER_BASE')}/${slug}`;
  const verifier = randomBytes(32).toString('base64url');
  const query = new URLSearchParams({
    response_type: 'code',
    client_id: app.clientId,
    redirect_uri: REDIRECT_URI,
    scope: 'openid email api',
    state: randomBytes(12).toString('base64url'),
    nonce: randomBytes(12).toString('base64url'),
    code_challenge: createHash('sha256').update(verifier).digest('base64url'),
    code_challenge_method: 'S256',
  });
  const browser = await playwright.request.newContext();
  try {
    const documentUrl = `${issuer}/.well-known/openid-configuration`;
    const document = (await (await browser.get(documentUrl)).json()) as Record<string, unknown>;
    const start = `${String(document.authorization_endpoint)}?${query.toString()}`;
    const open = (url: string) =>
      credentialRequest(reach(url), () => browser.get(reach(url), { headers: { Accept: 'text/html' }, maxRedirects: 0, failOnStatusCode: false }), 'GET');
    let url = start;
    let answer = await open(url);
    // kn-identity's registry learns a new app from `ConfigChanged` (400 until then).
    for (let attempt = 0; attempt < 60 && answer.status() === 400; attempt += 1) {
      await new Promise((resolve) => setTimeout(resolve, 250));
      answer = await open(url);
    }
    let code: string | null = null;
    let posted = 0;
    for (let hop = 0; hop < 16 && code === null; hop += 1) {
      const { location } = answer.headers();
      if (location !== undefined) {
        const next = new URL(location, url);
        if (next.href.startsWith(REDIRECT_URI)) {
          code = next.searchParams.get('code');
          expect(code, `the callback has no code: ${next.searchParams.get('error') ?? ''}`).not.toBeNull();
          break;
        }
        url = next.toString();
        answer = await open(url);
        continue;
      }
      const form = passwordForm(await credentialText(answer), url);
      // A full sign-in admission answers 503 (spec p2/11): the form is posted again.
      if (form === null || posted >= 5) throw new Error(`sign-in stopped on ${answer.status()} at ${new URL(url).pathname}`);
      posted += 1;
      const target = form.action;
      const fields = { ...form.fields, username: person.email, password: person.password };
      answer = await credentialRequest(reach(target), () =>
        browser.post(reach(target), {
          form: fields,
          headers: { Accept: 'text/html', Origin: new URL(target).origin },
          maxRedirects: 0,
          failOnStatusCode: false,
        }), 'POST');
      url = target;
      if (answer.status() === 503) {
        await new Promise((resolve) => setTimeout(resolve, 1000));
        url = start;
        answer = await open(url);
      }
    }
    if (code === null) throw new Error('sign-in ended without a code');
    const tokenUrl = String(document.token_endpoint);
    const form = { grant_type: 'authorization_code', code, redirect_uri: REDIRECT_URI, client_id: app.clientId, code_verifier: verifier };
    const redeemed = await credentialRequest(reach(tokenUrl), () => browser.post(reach(tokenUrl), { form, failOnStatusCode: false }), 'POST');
    const tokens: unknown = JSON.parse(await credentialText(redeemed));
    expect(redeemed.status(), 'the code is redeemed').toBe(200);
    const accessToken = String(isRecord(tokens) ? tokens.access_token : '');
    registerGeneratedSecret(accessToken);
    return { label: 'a member of the web app', base: admin.base, token: accessToken };
  } finally {
    await browser.dispose();
  }
}

// ---------------------------------------------------------------------------------------------
// The stand-in: a browser and its push service
// ---------------------------------------------------------------------------------------------

export interface Received {
  /** What the stand-in answered. */
  readonly status: number;
  readonly ttl: number;
  readonly topic: string | null;
  readonly vapid: { readonly aud: string; readonly sub: string; readonly key: string };
  readonly payload: Record<string, unknown>;
}

export interface Subscription {
  readonly endpoint: string;
  readonly p256dh: string;
  readonly auth: string;
}

export interface BrowserStandIn {
  readonly subscription: Subscription;
  /** Every message its push service took for it, oldest first. */
  received(): Promise<Received[]>;
  /** The next answers: `times` of them (0 is every one), each held back `delayMs`. */
  answer(script: { status: 201 | 404 | 410 | 429 | 503; times?: number; retryAfter?: number; delayMs?: number }): Promise<void>;
}

async function standIn(method: string, path: string, body?: unknown): Promise<unknown> {
  const response = await fetch(`${required('PUSH_STAND_IN_URL')}/_admin${path}`, {
    method,
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(10_000),
  });
  expect(response.ok, `the push stand-in: ${method} ${path} answered ${response.status}`).toBe(true);
  return response.json();
}

/** A new browser with a push subscription. */
export async function newBrowser(): Promise<BrowserStandIn> {
  const { id, subscription } = (await standIn('POST', '/subscriptions')) as { id: string; subscription: Subscription };
  for (const value of [subscription.endpoint, subscription.auth]) registerGeneratedSecret(value);
  return {
    subscription,
    received: async () => ((await standIn('GET', `/subscriptions/${id}`)) as { messages: Received[] }).messages,
    answer: async (script) => {
      await standIn('PUT', `/subscriptions/${id}`, script);
    },
  };
}

// ---------------------------------------------------------------------------------------------
// Enrollment
// ---------------------------------------------------------------------------------------------

export function enroll(
  request: APIRequestContext,
  client: Client,
  app: WebApp,
  subscription: Subscription,
  overrides: Record<string, unknown> = {},
): Promise<ApiResult> {
  return call(request, client, 'POST', DEVICES, {
    data: {
      type: 'push-devices',
      attributes: { platform: 'web', appId: app.clientId, keyVersion: app.keyVersion, locale: 'en-US', subscription, ...overrides },
    },
  });
}

/** Enrolls and answers the device; asserts `201`, a closed answer and no subscription in it. */
export async function enrolled(request: APIRequestContext, client: Client, app: WebApp, browser: BrowserStandIn): Promise<Resource> {
  const reply = await enroll(request, client, app, browser.subscription);
  expect(reply.status, JSON.stringify(reply.body)).toBe(201);
  expect(Object.keys(attributesOf(reply)).sort()).toEqual(['appId', 'createdAt', 'keyVersion', 'locale', 'platform', 'updatedAt']);
  expectNoMaterial(reply, browser.subscription);
  return resourceOf(reply);
}

export function expectNoMaterial(reply: ApiResult, subscription: Subscription): void {
  const text = JSON.stringify(reply.body);
  for (const [name, value] of Object.entries(subscription)) {
    expect(text.includes(value), `the answer repeats the subscription's ${name}`).toBe(false);
  }
}
