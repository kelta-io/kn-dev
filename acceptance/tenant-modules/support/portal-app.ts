/**
 * A portal member signed in through a connected app (kn-dev spec p5/11), as a portal frontend signs
 * them in: a public app with `signInLinks`, a mailed link-code and its redemption with PKCE. The
 * token's `auth_method` is `app` (spec p5/08 C17), which no admin-minted PAT stands in for. Not a
 * test file. Mail is read with Node's fetch, so a link-code never enters a trace.
 *
 * Environment: OIDC_ISSUER and MAILPIT_URL, both required.
 */
import { createHash, randomBytes } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';

import { credentialRequest, credentialText } from '../../support/credential-results';
import { issuerA, type Caller } from './alerting';
import { admin, call, create, isRecord, resourceOf, show, uniqueName, until, type Client, type Resource } from './api';
import { mailIds, offerMagicLink } from './browser';
import { registerSecret } from './run-secrets';

/** No server answers it: the code is read from the mailed link. */
const REDIRECT = 'http://127.0.0.1:53684/p613/callback';

export interface PortalApp {
  readonly app: Resource;
  readonly clientId: string;
  readonly redirectUri: string;
  /** Deletes the app and puts the tenant's magic-link method back. */
  readonly remove: (request: APIRequestContext) => Promise<void>;
}

/** Whether a member can sign in through an app here. */
export function portalAppConfigured(): boolean {
  return issuerA !== null && (process.env.MAILPIT_URL ?? '').trim() !== '';
}

function issuerUrl(path: string): string {
  if (issuerA === null) throw new Error('OIDC_ISSUER is required');
  const via = (process.env.AUTH_BASE_URL ?? '').trim();
  const url = new URL(`${issuerA}${path}`);
  return via === '' ? url.href : `${new URL(via).origin}${url.pathname}`;
}

interface Answer { readonly status: number; readonly json: Record<string, unknown> }

async function post(request: APIRequestContext, path: string, body: unknown): Promise<Answer> {
  const response = await request.post(issuerUrl(path), {
    data: JSON.stringify(body),
    headers: { Accept: 'application/vnd.api+json', 'Content-Type': 'application/vnd.api+json' },
    failOnStatusCode: false,
  });
  const json: unknown = await response.json().catch(() => ({}));
  return { status: response.status(), json: isRecord(json) ? json : {} };
}

/** A solved bot challenge (spec p5/11, the ALTCHA format). */
async function solved(request: APIRequestContext): Promise<string> {
  const issued = await post(request, '/bot-challenges', { data: { type: 'bot-challenges' } });
  expect(issued.status, 'a bot challenge').toBe(201);
  const data = isRecord(issued.json.data) ? issued.json.data : {};
  const { algorithm, challenge, maxnumber, salt, signature } = isRecord(data.attributes) ? data.attributes : {};
  for (let number = 0; number <= Number(maxnumber); number += 1) {
    if (createHash('sha256').update(`${String(salt)}${number}`).digest('hex') === challenge) {
      return Buffer.from(JSON.stringify({ algorithm, challenge, number, salt, signature })).toString('base64');
    }
  }
  throw new Error('the challenge has no solution');
}

async function askFor(request: APIRequestContext, portal: Pick<PortalApp, 'clientId' | 'redirectUri'>, email: string, verifier: string): Promise<Answer> {
  return post(request, '/sign-in-links', {
    data: {
      type: 'sign-in-links',
      attributes: {
        email, clientId: portal.clientId, redirectUri: portal.redirectUri, scope: 'openid email api',
        state: randomBytes(12).toString('base64url'), nonce: randomBytes(12).toString('base64url'),
        codeChallenge: createHash('sha256').update(verifier).digest('base64url'), codeChallengeMethod: 'S256',
        botChallenge: await solved(request),
      },
    },
  });
}

/** A portal app of tenant A that kn-identity knows; mailed links lead to `redirectUri`. */
export async function portalApp(request: APIRequestContext, redirectUri = REDIRECT): Promise<PortalApp> {
  const restore = await offerMagicLink(request);
  const made = await create(request, admin, '/api/connected-apps', 'connected-apps', {
    name: uniqueName('acc-p613').replace(/_/g, '-').toLowerCase(),
    clientType: 'public', grantTypes: ['authorization_code'], scopes: ['openid', 'email', 'api'],
    redirectUris: [redirectUri], signInLinks: true,
  });
  expect(made.status, show(made)).toBe(201);
  const app = resourceOf(made);
  const clientId = String(app.attributes.clientId);
  const nobody = `nobody-${randomBytes(6).toString('hex')}@example.invalid`;
  const known = await until(() => askFor(request, { clientId, redirectUri }, nobody, randomBytes(32).toString('base64url')), (a) => a.status !== 400, 20_000);
  expect(known.status, 'kn-identity knows the app').toBe(202);
  return {
    app, clientId, redirectUri,
    remove: async (context) => {
      await call(context, admin, 'DELETE', `/api/connected-apps/${app.id}`);
      await restore();
    },
  };
}

async function mailedCode(email: string, before: readonly string[]): Promise<string> {
  const base = String(process.env.MAILPIT_URL).trim().replace(/\/+$/, '');
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    for (const id of (await mailIds(email)).filter((found) => !before.includes(found))) {
      const response = await fetch(`${base}/api/v1/message/${encodeURIComponent(id)}`, { signal: AbortSignal.timeout(10_000) });
      const message: unknown = await response.json();
      const code = (isRecord(message) ? String(message.Text ?? '') : '').match(/ksl_[A-Za-z0-9_-]{43}/)?.[0];
      if (code !== undefined) return registerSecret(code);
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error('no sign-in mail arrived within 60 s');
}

/** Signs `member` in through `portal`; asserts the token is the app's and the member's. */
export async function signInThroughApp(request: APIRequestContext, portal: PortalApp, member: Caller): Promise<Client> {
  const before = await mailIds(member.email);
  const verifier = registerSecret(randomBytes(32).toString('base64url'));
  const asked = await askFor(request, portal, member.email, verifier);
  expect(asked.status, 'the sign-in link is accepted').toBe(202);
  const code = await mailedCode(member.email, before);
  const url = issuerUrl('/oauth2/token');
  const response = await credentialRequest(url, () =>
    request.post(url, {
      form: { grant_type: 'authorization_code', code, redirect_uri: portal.redirectUri, client_id: portal.clientId, code_verifier: verifier },
      headers: { Accept: 'application/json' }, failOnStatusCode: false, maxRedirects: 0,
    }), 'POST');
  const body: unknown = JSON.parse(await credentialText(response));
  expect(response.status(), 'the link-code is redeemed').toBe(200);
  const token = registerSecret(String(isRecord(body) ? body.access_token : ''));
  const claims: unknown = JSON.parse(Buffer.from(token.split('.')[1] ?? '', 'base64url').toString('utf8'));
  expect(claims).toMatchObject({ auth_method: 'app', client_id: portal.clientId });
  return { label: 'portal member through a connected app', base: admin.base, token };
}
