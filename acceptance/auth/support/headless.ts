/**
 * P5/11 headless portal and self-signup (specs/p5/11-headless-portal.md): portal apps (connected
 * apps with `signInLinks`), the bot challenge and its proof-of-work solution, the headless request
 * (`POST I/sign-in-links`) and the signup (`POST I/portal-signups`), the mailed link-code read from
 * the disposable Mailpit sink, and its redemption at the token endpoint with PKCE. Not a test file.
 *
 * Mail is read with Node's fetch, so a mailed link-code never enters a Playwright trace. Every
 * link-code, verifier and token is registered with the run's secret inventory before it is kept.
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';
import { registerRunSecret } from '../../support/run-secrets.mjs';
import { createApp, clientIdOf } from './connected-apps';
import {
  env, isRecord, jsonApi, newVerifier, reach, s256, secret, sleep, tokenRequest, uniqueName, until,
  type Resource, type Result, type TokenAnswer,
} from './issuer';
import { mailIds } from './portal';
import { optional } from './sign-in';
import { decodeEntities } from './entities';

/** A redirect URI no server answers: the cases read the code from the mailed link itself. */
export const REDIRECT = 'http://127.0.0.1:53683/p511/callback';
/** The initiate-login URI of the landing-app cases (spec → Invites land on the frontend). */
export const INITIATE = 'http://127.0.0.1:53683/p511/start';
/** Spec Terms: `ksl_` and 43 base64url characters. */
export const LINK_CODE = /^ksl_[A-Za-z0-9_-]{43}$/;
/** The one answer of both requests from step 4 on (spec → The headless request, step 4). */
export const ACCEPTED = { jsonapi: { version: '1.1' }, meta: { status: 'accepted' } };

// ---------------------------------------------------------------------------------------------
// Portal apps
// ---------------------------------------------------------------------------------------------

/** A public portal app with the code flow, refresh and `signInLinks`; answers once kn-identity knows it. */
export async function portalApp(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Resource> {
  const app = await createApp(request, {
    name: uniqueName('acc-p511'),
    clientType: 'public',
    grantTypes: ['authorization_code', 'refresh_token'],
    scopes: ['openid', 'email', 'api'],
    redirectUris: [REDIRECT],
    signInLinks: true,
    ...attributes,
  });
  await appKnown(request, app);
  return app;
}

/**
 * Waits until kn-identity's registry knows `app` as a portal app (spec → The connected app: a change
 * reaches it through `ConfigChanged`): a request for an address nobody has answers `202`, not
 * `400` `INVALID_CLIENT`. Nothing is mailed. It always probes `POST I/sign-in-links`, which never
 * creates a user, also for a signup app (a signup probe would mint a signup and spend the tenant's
 * hourly cap).
 */
export async function appKnown(request: APIRequestContext, app: Resource, issuer: string = env.issuer): Promise<void> {
  const last = await until(
    async () => (await ask(request, app, `nobody-${randomBytes(6).toString('hex')}@example.invalid`, { issuer })).result,
    (r) => r.status !== 400,
    20_000,
  );
  expect(last.status, 'kn-identity knows the portal app').toBe(202);
}

// ---------------------------------------------------------------------------------------------
// The bot challenge (ALTCHA format)
// ---------------------------------------------------------------------------------------------

export interface Challenge {
  readonly algorithm: string;
  readonly challenge: string;
  readonly maxnumber: number;
  readonly salt: string;
  readonly signature: string;
}

/** `POST I/bot-challenges`; answers the raw result. */
export function issueChallenge(request: APIRequestContext, issuer: string = env.issuer): Promise<Result> {
  return jsonApi(request, reach(`${issuer}/bot-challenges`, issuer), null, 'POST', { data: { type: 'bot-challenges' } });
}

export function challengeOf(result: Result): Challenge {
  const data = isRecord(result.body.data) ? result.body.data : {};
  const a = isRecord(data.attributes) ? data.attributes : {};
  return {
    algorithm: String(a.algorithm), challenge: String(a.challenge), maxnumber: Number(a.maxnumber),
    salt: String(a.salt), signature: String(a.signature),
  };
}

/** Brute-forces the number, as the widget does; answers the base64 solution. */
export function solve(c: Challenge): string {
  for (let number = 0; number <= c.maxnumber; number += 1) {
    if (createHash('sha256').update(`${c.salt}${number}`).digest('hex') === c.challenge) {
      return Buffer.from(JSON.stringify({ algorithm: c.algorithm, challenge: c.challenge, number, salt: c.salt, signature: c.signature })).toString('base64');
    }
  }
  throw new Error('the challenge has no solution up to maxnumber');
}

/** A fresh, solved challenge of `issuer`. */
export async function solved(request: APIRequestContext, issuer: string = env.issuer): Promise<string> {
  const issued = await issueChallenge(request, issuer);
  expect(issued.status, JSON.stringify(issued.body).slice(0, 300)).toBe(201);
  return solve(challengeOf(issued));
}

// ---------------------------------------------------------------------------------------------
// The headless request and the signup
// ---------------------------------------------------------------------------------------------

export interface AskOptions {
  /** `POST I/portal-signups` instead of `POST I/sign-in-links`. */
  readonly signup?: boolean;
  readonly redirectUri?: string;
  readonly scope?: string;
  /** The solution to send; `null` sends none; absent solves a fresh one. */
  readonly botChallenge?: string | null;
  readonly issuer?: string;
  readonly attributes?: Record<string, unknown>;
}

export interface Asked {
  readonly result: Result;
  readonly verifier: string;
  readonly state: string;
  readonly nonce: string;
  /** Milliseconds from the post to its answer. */
  readonly ms: number;
}

/** One headless request (or signup) for `email` by `app`, with a fresh PKCE pair. */
export async function ask(request: APIRequestContext, app: Resource, email: string, options: AskOptions = {}): Promise<Asked> {
  const issuer = options.issuer ?? env.issuer;
  const verifier = newVerifier();
  const state = randomBytes(12).toString('base64url');
  const nonce = randomBytes(12).toString('base64url');
  const botChallenge = options.botChallenge === undefined ? await solved(request, issuer) : options.botChallenge;
  const type = options.signup === true ? 'portal-signups' : 'sign-in-links';
  const attributes: Record<string, unknown> = {
    email,
    clientId: clientIdOf(app),
    redirectUri: options.redirectUri ?? REDIRECT,
    scope: options.scope ?? 'openid email api',
    state,
    nonce,
    codeChallenge: s256(verifier),
    codeChallengeMethod: 'S256',
    ...(botChallenge === null ? {} : { botChallenge }),
    ...(options.signup === true ? { firstName: 'Signup', lastName: 'Acceptance' } : {}),
    ...(options.attributes ?? {}),
  };
  const started = Date.now();
  const result = await jsonApi(request, reach(`${issuer}/${type}`, issuer), null, 'POST', { data: { type, attributes } });
  return { result, verifier, state, nonce, ms: Date.now() - started };
}

/** The request was accepted with the one answer of step 4. */
export function expectAccepted(asked: Asked): void {
  expect(asked.result.status, JSON.stringify(asked.result.body).slice(0, 300)).toBe(202);
  expect(asked.result.body).toEqual(ACCEPTED);
}

// ---------------------------------------------------------------------------------------------
// Mail (Mailpit): the link-code on the redirect URI
// ---------------------------------------------------------------------------------------------

function mailpit(path: string): string {
  return `${String(optional('MAILPIT_URL')).replace(/\/+$/, '')}${path}`;
}

async function message(id: string): Promise<Record<string, unknown>> {
  const response = await fetch(mailpit(`/api/v1/message/${encodeURIComponent(id)}`), { signal: AbortSignal.timeout(10_000) });
  expect(response.status, 'the Mailpit read').toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

export interface CodeMail {
  readonly id: string;
  readonly subject: string;
  /** The mail's text and HTML bodies, joined. */
  readonly body: string;
  /** The mailed link: `redirect` with `code`, `state` and `iss` in the fragment. */
  readonly link: URL;
  /** The link's fragment parameters (spec → The mailed link). */
  readonly fragment: URLSearchParams;
  /** The link-code: a run secret. */
  readonly code: string;
}

/** The fragment parameters of `url`. */
export function fragmentOf(url: URL): URLSearchParams {
  return new URLSearchParams(url.hash.replace(/^#/, ''));
}

/** The links of a body that open `redirect` with a link-code in the fragment. */
function codeLinks(body: string, redirect: string): URL[] {
  const found = new Map<string, URL>();
  for (const match of body.matchAll(/https?:\/\/[^\s<>"']+/g)) {
    try {
      const url = new URL(decodeEntities(match[0]));
      if (`${url.origin}${url.pathname}` === redirect && LINK_CODE.test(fragmentOf(url).get('code') ?? '')) found.set(url.href, url);
    } catch { /* not a URL */ }
  }
  return [...found.values()];
}

/** Waits for one new message to `email`, not in `before`, holding a link-code for `redirect`. */
export async function nextCodeMail(email: string, before: readonly string[], redirect: string = REDIRECT): Promise<CodeMail> {
  const seen = new Set(before);
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    for (const id of await mailIds(email)) {
      if (seen.has(id)) continue;
      seen.add(id);
      const m = await message(id);
      const body = `${String(m.Text ?? '')}\n${String(m.HTML ?? '')}`;
      const links = codeLinks(body, redirect);
      if (links.length === 0) continue;
      expect(links.length, 'one distinct link-code per message').toBe(1);
      const fragment = fragmentOf(links[0]);
      const code = String(fragment.get('code'));
      registerRunSecret(code);
      const subject = String(m.Subject ?? '');
      expect(subject.includes(code), 'the code is never in the subject').toBe(false);
      return { id, subject, body, link: links[0], fragment, code };
    }
    await sleep(250);
  }
  throw new Error('no link-code mail arrived within 60 s');
}

// ---------------------------------------------------------------------------------------------
// The token endpoint
// ---------------------------------------------------------------------------------------------

/** `grant_type=authorization_code` with the link-code, as a public portal app redeems it. */
export function redeemCode(
  request: APIRequestContext,
  clientId: string,
  code: string,
  verifier: string,
  redirect: string = REDIRECT,
  issuer: string = env.issuer,
): Promise<TokenAnswer> {
  return tokenRequest(request, issuer, { grant_type: 'authorization_code', code, redirect_uri: redirect, client_id: clientId, code_verifier: verifier });
}

/** A raw post to a headless route with `contentType` (spec → The headless request, step 1). */
export async function postAs(request: APIRequestContext, path: string, contentType: string, data: string): Promise<number> {
  const response = await request.post(reach(`${env.issuer}${path}`, env.issuer), {
    headers: { 'Content-Type': contentType, Accept: 'application/vnd.api+json' },
    data,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return response.status();
}

export function refresh(request: APIRequestContext, clientId: string, refreshToken: string): Promise<TokenAnswer> {
  return tokenRequest(request, env.issuer, { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: clientId });
}

/** `POST I/oauth2/revoke` of `token` by a public app (RFC 7009); answers the status. */
export async function revoke(request: APIRequestContext, clientId: string, token: string): Promise<number> {
  const response = await request.post(reach(`${env.issuer}/oauth2/revoke`, env.issuer), {
    form: { token: secret(token), client_id: clientId },
    headers: { Accept: 'application/json' },
    failOnStatusCode: false,
  });
  return response.status();
}

/** An `OPTIONS` preflight of `path` on the issuer from `origin`; answers the CORS headers. */
export async function preflight(request: APIRequestContext, path: string, origin: string): Promise<Record<string, string>> {
  const response = await request.fetch(reach(`${env.issuer}${path}`, env.issuer), {
    method: 'OPTIONS',
    headers: { Origin: origin, 'Access-Control-Request-Method': 'POST', 'Access-Control-Request-Headers': 'content-type' },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return response.headers();
}
