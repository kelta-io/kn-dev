// Test doubles for the sign-in and boot tests: an in-memory Storage, an issuer behind a fake
// fetch, unsigned JWTs and a recording navigation. Never imported by app code.
import { vi } from 'vitest';
import type { PageNavigation } from '../auth/navigation.ts';
import type { ShellConfig } from '../boot/config.ts';

export class MemoryStorage implements Storage {
  private readonly items = new Map<string, string>();
  get length(): number {
    return this.items.size;
  }
  clear(): void {
    this.items.clear();
  }
  getItem(key: string): string | null {
    return this.items.get(key) ?? null;
  }
  key(index: number): string | null {
    return [...this.items.keys()][index] ?? null;
  }
  removeItem(key: string): void {
    this.items.delete(key);
  }
  setItem(key: string, value: string): void {
    this.items.set(key, String(value));
  }
  keys(): string[] {
    return [...this.items.keys()];
  }
}

export const SLUG = 'acme-co';
export const ORIGIN = 'https://app.example.com';
export const ISSUER_BASE = 'https://auth.example.com';
export const ISSUER = `${ISSUER_BASE}/${SLUG}`;
export const CONFIG: ShellConfig = { issuerBase: ISSUER_BASE, clientId: 'kelta-platform', version: '0.1.0' };

const b64url = (value: string): string => btoa(value).replaceAll('+', '-').replaceAll('/', '_').replace(/=+$/, '');

/** A JWT with an RS256 header and a dummy signature: the shell never checks ID token signatures. */
export function unsignedJwt(payload: Record<string, unknown>): string {
  return `${b64url(JSON.stringify({ alg: 'RS256', typ: 'JWT', kid: 'k1' }))}.${b64url(JSON.stringify(payload))}.c2ln`;
}

export function idToken(overrides: Record<string, unknown> = {}, now = Date.now()): string {
  return unsignedJwt({
    iss: ISSUER,
    sub: '00000000-0000-7000-8000-000000000001',
    aud: CONFIG.clientId,
    exp: Math.floor(now / 1000) + 3600,
    iat: Math.floor(now / 1000),
    email: 'admin@example.com',
    name: 'Ada Admin',
    ...overrides,
  });
}

export interface RecordedCall {
  readonly url: string;
  readonly method: string;
  readonly headers: Headers;
  readonly body: string;
  readonly credentials: RequestCredentials | undefined;
}

export type Handler = (call: RecordedCall) => Response | Promise<Response>;

export const json = (status: number, body: unknown, headers: Record<string, string> = {}): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });

export function discoveryDocument(issuer = ISSUER, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    issuer,
    authorization_endpoint: `${issuer}/oauth2/authorize`,
    token_endpoint: `${issuer}/oauth2/token`,
    revocation_endpoint: `${issuer}/oauth2/revoke`,
    end_session_endpoint: `${issuer}/connect/logout`,
    userinfo_endpoint: `${issuer}/userinfo`,
    jwks_uri: `${issuer}/oauth2/jwks`,
    response_types_supported: ['code'],
    code_challenge_methods_supported: ['S256'],
    id_token_signing_alg_values_supported: ['RS256'],
    authorization_response_iss_parameter_supported: true,
    ...extra,
  };
}

/** A fake fetch routing by URL; every call is recorded. Unrouted URLs answer 404. */
export function fakeFetch(routes: Record<string, Handler>) {
  const calls: RecordedCall[] = [];
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    const body =
      init.body === undefined || init.body === null
        ? ''
        : init.body instanceof URLSearchParams
          ? init.body.toString()
          : String(init.body);
    const call: RecordedCall = {
      url,
      method: init.method ?? 'GET',
      headers: new Headers(init.headers),
      body,
      credentials: init.credentials,
    };
    calls.push(call);
    const path = url.split('?')[0] ?? url;
    const handler = routes[path];
    return handler === undefined ? json(404, { errors: [{ status: '404', code: 'NOT_FOUND' }] }) : handler(call);
  });
  return { fetch: fetchImpl as unknown as typeof fetch, calls };
}

/** The issuer's discovery route. */
export function discoveryRoute(issuer = ISSUER, extra: Record<string, unknown> = {}): Record<string, Handler> {
  return { [`${issuer}/.well-known/openid-configuration`]: () => json(200, discoveryDocument(issuer, extra)) };
}

export function recordingNavigation(): PageNavigation & { moves: Array<[string, string]> } {
  const moves: Array<[string, string]> = [];
  return {
    moves,
    assign: (url) => moves.push(['assign', url]),
    replace: (url) => moves.push(['replace', url]),
    replaceUrl: (url) => moves.push(['replaceUrl', url]),
  };
}
