/**
 * Native sign-in fixtures for slice p8/03 (kn-dev specs/p8/03-native-auth.md). Not a test file.
 *
 * The native client (`kelta-native`, R1) is a public client whose redirect is an app scheme
 * (R3) and whose refresh families are DPoP-bound (R6–R9). A DPoP key here is a P-256 key from
 * node's crypto; a proof is RFC 9449 §4.2's JWS. Device sessions (R20–R23) and device approvals
 * (R17) are kn-identity's JSON:API routes on the issuer base, called with a code-flow token
 * through the edge.
 *
 * Environment (besides ./identity.ts and ./sessions.ts):
 *   NATIVE_CLIENT_ID      optional; the native client, default `kelta-native` (R1).
 *   NATIVE_APP_SCHEME     the app scheme of a bundle id the stack lists in the platform setting
 *                         `native.apple.app-ids` (the bundle id lower-cased, R3), e.g.
 *                         `io.kelta.app` for `ABCDE12345.io.kelta.App`.
 *   NATIVE_ANDROID_SCHEME optional; the package name of one entry of `native.android.app-ids`
 *                         (R29).
 */
import { createHash, generateKeyPairSync, randomBytes, sign, type KeyObject } from 'node:crypto';
import { expect, type APIRequestContext } from '@playwright/test';
import { credentialRequest, credentialText } from '../../support/credential-results';
import {
  env,
  getDiscovery,
  isRecord,
  optional,
  reach,
  tokenRequest,
  type Fetched,
} from './identity';

export const NATIVE_CLIENT_ID = optional('NATIVE_CLIENT_ID') ?? 'kelta-native';
export const NATIVE_APP_SCHEME = optional('NATIVE_APP_SCHEME');
export const NATIVE_ANDROID_SCHEME = optional('NATIVE_ANDROID_SCHEME');
export const DEVICE_CODE_GRANT = 'urn:ietf:params:oauth:grant-type:device_code';

export const WAITS_P8 = {
  scheme: "needs NATIVE_APP_SCHEME: an app scheme of the stack's native.apple.app-ids (kn-dev spec p8/03 R3)",
  android: "needs NATIVE_ANDROID_SCHEME: a package of the stack's native.android.app-ids (kn-dev spec p8/03 R29)",
} as const;

/** The tenant slug of the issuer (`…/<slug>`). */
export function issuerSlug(issuer = env.issuer): string {
  return new URL(issuer).pathname.split('/').filter((s) => s !== '').at(-1) ?? '';
}

/** R3's one redirect: `<scheme>:/<slug>/auth/callback`. */
export function nativeRedirect(scheme: string, slug = issuerSlug()): string {
  return `${scheme}:/${slug}/auth/callback`;
}

function b64url(bytes: Buffer | string): string {
  return Buffer.from(bytes).toString('base64url');
}

/** A device's DPoP key (P-256) and the proofs it signs. */
export class DpopKey {
  private readonly privateKey: KeyObject;
  readonly jwk: { kty: string; crv: string; x: string; y: string };

  constructor() {
    const { privateKey, publicKey } = generateKeyPairSync('ec', { namedCurve: 'P-256' });
    this.privateKey = privateKey;
    const jwk = publicKey.export({ format: 'jwk' });
    this.jwk = { kty: 'EC', crv: 'P-256', x: String(jwk.x), y: String(jwk.y) };
  }

  /** RFC 7638's thumbprint, the `dpop_jkt`. */
  get jkt(): string {
    const canonical = JSON.stringify({ crv: this.jwk.crv, kty: this.jwk.kty, x: this.jwk.x, y: this.jwk.y });
    return createHash('sha256').update(canonical).digest('base64url');
  }

  /** A proof for `POST htu`, issued now, with a fresh `jti`. */
  proof(htu: string, claims: Record<string, unknown> = {}): string {
    const header = b64url(JSON.stringify({ typ: 'dpop+jwt', alg: 'ES256', jwk: this.jwk }));
    const body = b64url(
      JSON.stringify({ htm: 'POST', htu, iat: Math.floor(Date.now() / 1000), jti: randomBytes(16).toString('base64url'), ...claims }),
    );
    const input = `${header}.${body}`;
    const signature = sign('sha256', Buffer.from(input), { key: this.privateKey, dsaEncoding: 'ieee-p1363' });
    return `${input}.${b64url(signature)}`;
  }
}

/** The token endpoint's public URL as discovery names it: a proof's `htu`. */
export async function tokenHtu(request: APIRequestContext, issuer = env.issuer): Promise<string> {
  const { document } = await getDiscovery(request, issuer);
  return String(document.token_endpoint);
}

/** Redeems a native code with `key`'s proof (none when `key` is null). */
export async function nativeRedeem(
  request: APIRequestContext,
  code: string,
  verifier: string,
  redirectUri: string,
  key: DpopKey | null,
  issuer = env.issuer,
): Promise<Fetched> {
  const headers: Record<string, string> = { 'User-Agent': 'Kelta/1.0 (acceptance; iOS 26)' };
  if (key !== null) {
    headers.DPoP = key.proof(await tokenHtu(request, issuer));
  }
  return tokenRequest(
    request,
    { grant_type: 'authorization_code', code, redirect_uri: redirectUri, client_id: NATIVE_CLIENT_ID, code_verifier: verifier },
    issuer,
    headers,
  );
}

/** A native refresh with `key`'s proof (none when `key` is null). */
export async function nativeRefresh(
  request: APIRequestContext,
  refreshToken: string,
  key: DpopKey | null,
  issuer = env.issuer,
): Promise<Fetched> {
  const headers: Record<string, string> = {};
  if (key !== null) {
    headers.DPoP = key.proof(await tokenHtu(request, issuer));
  }
  return tokenRequest(request, { grant_type: 'refresh_token', refresh_token: refreshToken, client_id: NATIVE_CLIENT_ID }, issuer, headers);
}

/** The next refresh token of a successful answer. */
export function nextRefresh(answer: Fetched): string {
  expect(answer.status, answer.text.slice(0, 300)).toBe(200);
  expect(typeof answer.json.refresh_token).toBe('string');
  return String(answer.json.refresh_token);
}

/** `POST I/oauth2/device_authorization` (RFC 8628 §3.1) for `clientId`. */
export async function deviceAuthorization(
  request: APIRequestContext,
  form: Record<string, string>,
  issuer = env.issuer,
): Promise<Fetched> {
  const { document } = await getDiscovery(request, issuer);
  const url = reach(String(document.device_authorization_endpoint), issuer);
  const response = await credentialRequest(
    url,
    () => request.post(url, { form, headers: { Accept: 'application/json' }, failOnStatusCode: false, maxRedirects: 0 }),
    'POST',
  );
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : {};
  } catch {
    json = {};
  }
  return { status: response.status(), headers: response.headers(), text, json };
}

/** The device grant's poll (RFC 8628 §3.4) with `key`'s proof. */
export async function pollDevice(
  request: APIRequestContext,
  deviceCode: string,
  key: DpopKey,
  clientId = NATIVE_CLIENT_ID,
  issuer = env.issuer,
): Promise<Fetched> {
  return tokenRequest(
    request,
    { grant_type: DEVICE_CODE_GRANT, device_code: deviceCode, client_id: clientId },
    issuer,
    { DPoP: key.proof(await tokenHtu(request, issuer)), 'User-Agent': 'Kelta Watch/1.0 (acceptance)' },
  );
}

/** A JSON:API answer of kn-identity. */
export interface JsonApi {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

/** One JSON:API call on the issuer base with a bearer token, through the edge. */
export async function identityApi(
  request: APIRequestContext,
  token: string,
  method: 'GET' | 'POST' | 'DELETE',
  path: string,
  body?: unknown,
  issuer = env.issuer,
): Promise<JsonApi> {
  const url = reach(`${issuer}${path}`, issuer);
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json', Authorization: `Bearer ${token}` };
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(
    url,
    () =>
      request.fetch(url, {
        method,
        headers,
        data: body === undefined ? undefined : JSON.stringify(body),
        failOnStatusCode: false,
        maxRedirects: 0,
      }),
    method,
  );
  const text = await credentialText(response);
  let parsed: Record<string, unknown> = {};
  try {
    const value: unknown = JSON.parse(text);
    parsed = isRecord(value) ? value : {};
  } catch {
    parsed = {};
  }
  return { status: response.status(), headers: response.headers(), body: parsed };
}

/** `POST I/device-approvals` (R17). */
export function decide(request: APIRequestContext, token: string, userCode: string, decision: 'approve' | 'deny'): Promise<JsonApi> {
  return identityApi(request, token, 'POST', '/device-approvals', {
    data: { type: 'device-approvals', attributes: { userCode, decision } },
  });
}

/** The rows of a JSON:API collection answer. */
export function rows(answer: JsonApi): Array<Record<string, unknown>> {
  expect(answer.status, JSON.stringify(answer.body).slice(0, 400)).toBe(200);
  const data = answer.body.data;
  expect(Array.isArray(data)).toBe(true);
  return (data as unknown[]).filter(isRecord);
}

/** A row's attributes. */
export function attributesOf(row: Record<string, unknown>): Record<string, unknown> {
  return isRecord(row.attributes) ? row.attributes : {};
}
