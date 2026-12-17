/**
 * The reference client of the customer app profile (kn-dev spec p10/15 R32;
 * kn-protocol/docs/app-profile.md). Node, no browser: it uses only the public API, as an app on
 * its own origin does, and is the suite's driver. A profile change without a change here fails
 * review.
 *
 * Environment (tenant A's, as acceptance/org-tree/support/org-tree.ts and sign-in.ts read it):
 *   API_BASE_URL, ADMIN_TOKEN   the tenant API and an admin's token.
 *   OIDC_ISSUER                 tenant A's issuer; the sign-in cases skip without it.
 *   AUTH_BASE_URL               optional, as for the org-tree suite.
 *   APP_REDIRECT_URI            optional, a loopback redirect the registered app uses
 *                               (default http://127.0.0.1:8123/callback).
 *   APP_WEB_ORIGIN              optional, the origin of the app's web build
 *                               (default https://app.example.test).
 *   DEPRECATED_FIXTURE          optional, `METHOD /path` of a deprecated fixture operation the
 *                               stack serves; the deprecation cases skip without it.
 */
import { createHash, generateKeyPairSync, randomBytes, randomUUID, sign, type KeyObject } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import { admin, call, resourceOf, type ApiResult, type Client } from '../../org-tree/support/org-tree';
import { claimsOf, discovery, tokenRequest, type Fetched, type OidcClient } from '../../org-tree/support/sign-in';

export const APPS = 'connected-apps';
export const JSON_API = 'application/vnd.api+json';
export const REDIRECT_URI = process.env.APP_REDIRECT_URI ?? 'http://127.0.0.1:8123/callback';
export const WEB_ORIGIN = process.env.APP_WEB_ORIGIN ?? 'https://app.example.test';
export const DEPRECATED_FIXTURE = process.env.DEPRECATED_FIXTURE ?? null;

/** What an app of the profile registers (R1-R7, R11, R16): a public code-flow client. */
export interface AppOptions {
  readonly firstParty?: boolean;
  readonly requireDpop?: boolean;
  readonly browserSessionBound?: boolean;
  readonly realtime?: boolean;
  readonly rateLimitPerMinute?: number | null;
  readonly redirectUris?: readonly string[];
}

export interface RegisteredApp {
  readonly id: string;
  readonly clientId: string;
  readonly client: OidcClient;
}

/** Registers an app as an admin and returns its client id. */
export async function registerApp(request: APIRequestContext, name: string, options: AppOptions = {}): Promise<RegisteredApp> {
  const redirectUris = options.redirectUris ?? [REDIRECT_URI];
  const result = await call(request, admin, 'POST', `/api/${APPS}`, {
    data: {
      type: APPS,
      attributes: {
        name,
        displayName: name,
        clientType: 'public',
        grantTypes: ['authorization_code', 'refresh_token'],
        redirectUris,
        scopes: ['openid', 'profile', 'offline_access'],
        requireConsent: false,
        active: true,
        firstParty: options.firstParty ?? true,
        requireDpop: options.requireDpop ?? false,
        browserSessionBound: options.browserSessionBound ?? true,
        realtime: options.realtime ?? false,
        rateLimitPerMinute: options.rateLimitPerMinute ?? null,
      },
    },
  });
  const resource = resourceOf(result);
  const clientId = String(resource.attributes.clientId);
  return { id: resource.id, clientId, client: { clientId, redirectUri: redirectUris[0] } };
}

export async function patchApp(request: APIRequestContext, id: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, admin, 'PATCH', `/api/${APPS}/${id}`, { data: { type: APPS, id, attributes } });
}

export async function dropApp(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'DELETE', `/api/${APPS}/${id}`);
}

/** The app's own client: an `amr` `app` token's bearer calls. */
export function asApp(token: string): Client {
  return { label: 'customer app', base: admin.base, token };
}

/** `GET <base><path>` with `token`, as a browser app does, returning status, headers and JSON. */
export async function get(
  token: string,
  path: string,
  headers: Record<string, string> = {},
): Promise<{ status: number; headers: Headers; json: unknown }> {
  const response = await fetch(`${admin.base}${path}`, {
    headers: { Accept: JSON_API, Authorization: `Bearer ${token}`, ...headers },
  });
  const text = await response.text();
  let json: unknown = null;
  try {
    json = text === '' ? null : JSON.parse(text);
  } catch {
    json = text;
  }
  return { status: response.status, headers: response.headers, json };
}

/** A CORS preflight from `origin` to the tenant API (R9, R10). */
export async function preflight(origin: string, path = '/api/me'): Promise<Response> {
  return fetch(`${admin.base}${path}`, {
    method: 'OPTIONS',
    headers: {
      Origin: origin,
      'Access-Control-Request-Method': 'GET',
      'Access-Control-Request-Headers': 'authorization',
    },
  });
}

/** The tenant OpenAPI document of the caller (R19-R25). */
export async function openapi(token: string, query = ''): Promise<{ status: number; headers: Headers; json: Record<string, unknown> }> {
  const answer = await get(token, `/api/openapi.json${query}`, { Accept: 'application/json' });
  return { ...answer, json: (answer.json ?? {}) as Record<string, unknown> };
}

/** Types of the document, as an app generates them (R24): `openapi-typescript`. */
export async function generateTypes(document: Record<string, unknown>): Promise<string> {
  const { default: openapiTS, astToString } = await import('openapi-typescript');
  return astToString(await openapiTS(document as never));
}

/** Calls `path` `times` in a row, returning the first non-2xx answer (R16-R18). */
export async function untilLimited(token: string, path: string, times: number): Promise<{ status: number; headers: Headers; json: unknown } | null> {
  for (let attempt = 0; attempt < times; attempt += 1) {
    const answer = await get(token, path);
    if (answer.status === 429) return answer;
  }
  return null;
}

/** A realtime socket handshake with the app token: the HTTP status of the upgrade (R13). */
export async function socketStatus(token: string, path = '/api/realtime'): Promise<number> {
  const response = await fetch(`${admin.base}${path}`, {
    headers: {
      Connection: 'Upgrade',
      Upgrade: 'websocket',
      'Sec-WebSocket-Version': '13',
      'Sec-WebSocket-Key': Buffer.from(randomUUID()).toString('base64').slice(0, 24),
      Authorization: `Bearer ${token}`,
    },
  });
  return response.status;
}

/** `amr` and `client_id` of an app token (R15). */
export function appClaims(token: string): { amr: unknown; clientId: unknown } {
  const claims = claimsOf(token);
  return { amr: claims.amr, clientId: claims.client_id };
}

/** The private-use redirect of an app of the reverse domain `domain` (R6, RFC 8252 §7.1). */
export function privateUseRedirect(domain: string): string {
  return `${domain}:/callback`;
}

/** A device's DPoP key (P-256, RFC 9449): its thumbprint is the authorize request's `dpop_jkt`. */
export class DpopKey {
  private readonly privateKey: KeyObject;
  readonly jwk: { kty: string; crv: string; x: string; y: string };

  constructor() {
    const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
    this.privateKey = privateKey;
    const jwk = publicKey.export({ format: 'jwk' });
    this.jwk = { kty: 'EC', crv: 'P-256', x: String(jwk.x), y: String(jwk.y) };
  }

  /** RFC 7638's thumbprint. */
  get jkt(): string {
    const canonical = JSON.stringify({ crv: this.jwk.crv, kty: this.jwk.kty, x: this.jwk.x, y: this.jwk.y });
    return createHash('sha256').update(canonical).digest('base64url');
  }

  /** A proof for `POST htu`, issued now, with a fresh `jti`. */
  proof(htu: string): string {
    const part = (value: unknown): string => Buffer.from(JSON.stringify(value)).toString('base64url');
    const input = `${part({ typ: 'dpop+jwt', alg: 'ES256', jwk: this.jwk })}.${part({
      htm: 'POST',
      htu,
      iat: Math.floor(Date.now() / 1000),
      jti: randomBytes(16).toString('base64url'),
    })}`;
    const signature = sign('sha256', Buffer.from(input), { key: this.privateKey, dsaEncoding: 'ieee-p1363' });
    return `${input}.${signature.toString('base64url')}`;
  }
}

/** The token endpoint, with `key`'s proof when there is one (R6's DPoP-bound app). */
export async function dpopToken(request: APIRequestContext, form: Record<string, string>, key: DpopKey | null): Promise<Fetched> {
  const headers: Record<string, string> = {};
  if (key !== null) {
    const document = await discovery(request);
    headers.DPoP = key.proof(String(document.token_endpoint));
  }
  return tokenRequest(request, form, headers);
}
