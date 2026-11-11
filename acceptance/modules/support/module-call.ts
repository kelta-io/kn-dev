/**
 * P4.02: a reference verifier of a module call (spec kn-dev specs/p4/02-service-principals.md →
 * Module verification, M1–M12). Not a test file. The cases check each call the stack sends to the
 * module fixture with it, one check at a time, so a tampered or expired call fails with the check
 * that catches it. It never trusts a key or a URL from the token itself (M3).
 *
 * Environment:
 *   MODULE_ISSUER  optional. The platform's module issuer, `{platform.public-base-url}/api/modules`
 *                  (C8). Default: API_BASE_URL's origin plus `/api/modules`, which is the stack
 *                  origin `scripts/stack-origin.sh` sets as `platform.public-base-url`.
 */
import { createHash, createPublicKey, timingSafeEqual, verify as verifySignature, type webcrypto } from 'node:crypto';
import { request as httpsRequest } from 'node:https';

import type { APIRequestContext } from '@playwright/test';

import { isRecord } from './api';
import type { ModuleFixture, RecordedRequest } from './module-fixture.mjs';

/** A JWK as the module JWKS serves it. */
export type JsonWebKey = webcrypto.JsonWebKey;

/** The checks of the spec's Module verification table that a module makes on one call. */
export type Check = 'M1' | 'M2' | 'M3' | 'M4' | 'M5' | 'M6' | 'M7' | 'M8' | 'M9' | 'M10' | 'M11' | 'M12';

export const CALL_TYP = 'kn-module-call+jwt';
/** The most `exp − iat` a module accepts (M7), whatever the platform's lifetime setting. */
export const MAX_LIFETIME_SECONDS = 60;
/** The skew the fixture allows (M7: at most 30 s). */
export const SKEW_SECONDS = 30;
const MAX_ASSERTION_BYTES = 8 * 1024;

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

/** The module issuer the cases trust (M5). */
export function moduleIssuer(): string {
  const configured = optional('MODULE_ISSUER');
  if (configured !== null) return configured.replace(/\/+$/, '');
  const base = optional('API_BASE_URL');
  if (base === null) throw new Error('API_BASE_URL (or MODULE_ISSUER) is required (see README.md)');
  return `${new URL(base).origin}/api/modules`;
}

/** The module JWKS URL under the issuer (C6, M3). */
export function jwksUrl(issuer = moduleIssuer()): string {
  return `${issuer}/.well-known/jwks.json`;
}

export interface Jwks {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly keys: JsonWebKey[];
}

/** `GET` the module JWKS with no credential. */
export async function readJwks(request: APIRequestContext, headers: Record<string, string> = {}): Promise<Jwks> {
  const response = await request.get(jwksUrl(), { headers, failOnStatusCode: false });
  const text = await response.text();
  let keys: JsonWebKey[] = [];
  if (response.status() === 200) {
    const parsed: unknown = JSON.parse(text);
    if (isRecord(parsed) && Array.isArray(parsed.keys)) keys = parsed.keys.filter(isRecord) as JsonWebKey[];
  }
  return { status: response.status(), headers: response.headers(), keys };
}

function base64url(bytes: Buffer): string {
  return bytes.toString('base64url');
}

/** The RFC 7638 thumbprint of a P-256 public JWK. */
export function thumbprint(jwk: JsonWebKey): string {
  const canonical = JSON.stringify({ crv: jwk.crv, kty: jwk.kty, x: jwk.x, y: jwk.y });
  return base64url(createHash('sha256').update(canonical, 'utf8').digest());
}

/** `body_sha256` of `body` (C10): base64url, unpadded, of its SHA-256. */
export function bodyHash(body: Uint8Array): string {
  return base64url(createHash('sha256').update(body).digest());
}

export interface Decoded {
  readonly header: Record<string, unknown>;
  readonly claims: Record<string, unknown>;
  readonly signingInput: string;
  readonly signature: Buffer;
}

/** The three parts of a compact JWS; `null` when it is not one (M1). */
export function decode(token: string): Decoded | null {
  const parts = token.split('.');
  if (parts.length !== 3) return null;
  try {
    const header: unknown = JSON.parse(Buffer.from(parts[0], 'base64url').toString('utf8'));
    const claims: unknown = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'));
    if (!isRecord(header) || !isRecord(claims)) return null;
    return { header, claims, signingInput: `${parts[0]}.${parts[1]}`, signature: Buffer.from(parts[2], 'base64url') };
  } catch {
    return null;
  }
}

/** The assertion of a recorded call (`Authorization: Bearer …`), or null. */
export function assertionOf(call: Pick<RecordedRequest, 'headers'>): string | null {
  const value = call.headers.authorization;
  if (value === undefined) return null;
  const match = /^Bearer ([^\s]+)$/.exec(value);
  return match === null ? null : match[1];
}

/** The principal token of a recorded call (`Kn-Access-Token`), or null. */
export function principalTokenOf(call: Pick<RecordedRequest, 'headers'>): string | null {
  return call.headers['kn-access-token'] ?? null;
}

/** What a module knows about itself and what it has seen. */
export interface VerifierContext {
  /** The trusted issuer (M5). */
  readonly issuer: string;
  /** The module's own base URL, normalized (M6, C9). */
  readonly audience: string;
  /** The origin the module is reached at: the base URL's origin. */
  readonly origin: string;
  /** The current JWKS keys (M3). */
  readonly keys: readonly JsonWebKey[];
  /** Seconds since the epoch; default now. */
  readonly now?: number;
  /** `jti`s already admitted (M12); verify adds to it when given. */
  readonly seen?: Set<string>;
}

export type Verdict =
  | { readonly ok: true; readonly header: Record<string, unknown>; readonly claims: Record<string, unknown> }
  | { readonly ok: false; readonly check: Check; readonly reason: string };

function fail(check: Check, reason: string): Verdict {
  return { ok: false, check, reason };
}

function usable(jwk: JsonWebKey): boolean {
  return jwk.kty === 'EC' && jwk.crv === 'P-256' && (jwk.use === undefined || jwk.use === 'sig') &&
    (jwk.alg === undefined || jwk.alg === 'ES256');
}

/** The request a module received, as the parts verification reads. */
export interface ReceivedCall {
  readonly method: string;
  readonly path: string;
  /** With its `?`, or empty. */
  readonly query: string;
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array;
}

/** Constant-time equality of `expected` and a claim that should hold it. */
function sameText(expected: string, claimed: unknown): boolean {
  const a = Buffer.from(expected, 'utf8');
  const b = Buffer.from(typeof claimed === 'string' ? claimed : '', 'utf8');
  return a.length === b.length && timingSafeEqual(a, b);
}

/** The headers M10 binds (C8): claim, header, and the claim's value for a header value. */
const BOUND_HEADERS: readonly (readonly [string, string, (value: string) => string])[] = [
  ['hct', 'content-type', (value) => value],
  ['idk', 'idempotency-key', (value) => value],
  ['ath', 'kn-access-token', (value) => bodyHash(Buffer.from(value, 'utf8'))],
];

/** M1–M12 on one received call, in the spec's order. M13 is the module's own data, not a check here. */
export function verifyCall(call: ReceivedCall, context: VerifierContext): Verdict {
  const now = context.now ?? Math.floor(Date.now() / 1000);
  const token = assertionOf(call);
  if (token === null || Buffer.byteLength(token, 'utf8') > MAX_ASSERTION_BYTES) return fail('M1', 'no bearer JWS');
  const decoded = decode(token);
  if (decoded === null) return fail('M1', 'not a compact JWS');
  const { header, claims } = decoded;
  if (typeof header.typ !== 'string' || header.typ.toLowerCase() !== CALL_TYP) return fail('M2', `typ ${String(header.typ)}`);
  if (header.alg !== 'ES256') return fail('M2', `alg ${String(header.alg)}`);
  if (header.crit !== undefined) return fail('M2', 'crit');
  if (typeof header.kid !== 'string' || header.kid === '') return fail('M2', 'no kid');
  const jwk = context.keys.filter(usable).find((key) => (key as Record<string, unknown>).kid === header.kid);
  if (jwk === undefined) return fail('M3', `kid ${header.kid} not in the JWKS`);
  const key = createPublicKey({ key: jwk, format: 'jwk' });
  const signed = verifySignature('sha256', Buffer.from(decoded.signingInput, 'ascii'), { key, dsaEncoding: 'ieee-p1363' }, decoded.signature);
  if (!signed) return fail('M4', 'signature');
  if (claims.iss !== context.issuer) return fail('M5', `iss ${String(claims.iss)}`);
  if (claims.aud !== context.audience) return fail('M6', `aud ${String(claims.aud)}`);
  if (typeof claims.iat !== 'number' || typeof claims.exp !== 'number') return fail('M7', 'iat or exp missing');
  if (claims.iat > now + SKEW_SECONDS) return fail('M7', 'iat in the future');
  if (claims.exp <= now - SKEW_SECONDS) return fail('M7', 'expired');
  if (claims.exp - claims.iat > MAX_LIFETIME_SECONDS) return fail('M7', 'lifetime over 60 s');
  if (claims.htm !== call.method.toUpperCase()) return fail('M8', `htm ${String(claims.htm)}`);
  if (claims.htu !== `${context.origin}${call.path}${call.query}`) return fail('M9', `htu ${String(claims.htu)}`);
  if (!sameText(bodyHash(call.body), claims.body_sha256)) return fail('M10', 'body_sha256');
  for (const [claim, header, expected] of BOUND_HEADERS) {
    const value = call.headers[header];
    if (value === undefined) {
      if (claims[claim] !== undefined) return fail('M10', `${claim} without ${header}`);
    } else if (!sameText(expected(value), claims[claim])) {
      return fail('M10', `${claim} does not match ${header}`);
    }
  }
  if (claims.kpv !== 2) return fail('M11', `kpv ${String(claims.kpv)}`);
  if (typeof claims.jti !== 'string' || claims.jti === '') return fail('M12', 'no jti');
  if (context.seen?.has(claims.jti)) return fail('M12', 'jti replayed');
  context.seen?.add(claims.jti);
  return { ok: true, header, claims };
}

/** The claims of a JWT without verifying it (for the principal token, which the edge verifies). */
export function claimsOf(token: string): { header: Record<string, unknown>; claims: Record<string, unknown> } {
  const decoded = decode(token);
  if (decoded === null) throw new Error('not a compact JWS');
  return { header: decoded.header, claims: decoded.claims };
}

/** Sends `call` to the fixture itself, as the stack would (a replay), and answers the status. */
export async function replay(fixture: ModuleFixture, call: ReceivedCall): Promise<number> {
  const target = new URL(`${call.path}${call.query}`, fixture.localOrigin);
  const headers: Record<string, string> = {};
  for (const name of ['authorization', 'kn-access-token', 'content-type', 'idempotency-key']) {
    const value = call.headers[name];
    if (value !== undefined) headers[name] = value;
  }
  headers['content-length'] = String(call.body.byteLength);
  return new Promise((resolve, reject) => {
    const outgoing = httpsRequest(
      target,
      { method: call.method, headers, ca: fixture.caPem, servername: 'module-fixture' },
      (response) => {
        response.resume();
        response.on('end', () => resolve(response.statusCode ?? 0));
      },
    );
    outgoing.on('error', reject);
    outgoing.end(Buffer.from(call.body));
  });
}
