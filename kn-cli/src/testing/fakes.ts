/**
 * Test doubles: a runtime with a private config directory, captured output, an in-memory
 * keychain and a routed `fetch`. Not shipped (the binary's entry never imports it).
 */
import { randomBytes } from 'node:crypto';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import type { BuildInfo } from '../build.ts';
import { type ChildOutcome, type Keychain, KeychainUnavailable, type Runtime } from '../runtime.ts';

export interface Captured {
  out: string;
  err: string;
}

export interface FakeKeychain extends Keychain {
  items: Map<string, string>;
  mode: 'ok' | 'unavailable';
  /** Resolves each call after this many ms (a pending unlock prompt). */
  delayMs: number;
  calls: number;
}

export function fakeKeychain(mode: 'ok' | 'unavailable' = 'ok'): FakeKeychain {
  const keychain: FakeKeychain = {
    items: new Map(),
    mode,
    delayMs: 0,
    calls: 0,
    async get(account) {
      keychain.calls += 1;
      await new Promise((resolve) => setTimeout(resolve, keychain.delayMs));
      if (keychain.mode === 'unavailable') throw new KeychainUnavailable('no secret service');
      return keychain.items.get(account) ?? null;
    },
    async set(account, value) {
      keychain.calls += 1;
      if (keychain.mode === 'unavailable') throw new KeychainUnavailable('no secret service');
      keychain.items.set(account, value);
    },
    async delete(account) {
      keychain.calls += 1;
      if (keychain.mode === 'unavailable') throw new KeychainUnavailable('no secret service');
      return keychain.items.delete(account);
    },
  };
  return keychain;
}

export type Handler = (request: Request) => Response | Promise<Response>;

export interface RecordedRequest {
  method: string;
  url: string;
  headers: Record<string, string>;
  body: string;
  redirect: string | undefined;
}

export interface FakeRuntime extends Runtime {
  captured: Captured;
  requests: RecordedRequest[];
  spawned: Array<{ command: string; args: readonly string[]; env: Readonly<Record<string, string>> }>;
  keychain: FakeKeychain;
  dir: string;
  setNow(ms: number): void;
  stdin: string;
  confirmAnswer: boolean;
  /** What `io.readLine` answers. */
  typed: string;
  tty: { stdin: boolean; stdout: boolean; stderr: boolean };
  /** The handlers `onInterrupt` holds; `interrupt()` calls them. */
  interrupts: Array<() => void>;
  interrupt(): void;
  /** Standard input as a stream, when set; else `stdin` in one chunk. */
  stdinStream: AsyncIterable<Uint8Array> | null;
  /** The children `process.run` was asked to run, and how each ends. */
  children: Array<{
    command: string;
    args: readonly string[];
    env: Readonly<Record<string, string>>;
    timeoutMs: number;
  }>;
  childOutcome: (command: string, args: readonly string[]) => ChildOutcome;
}

/** A standard input a test writes to line by line, then ends. */
export function pushableStdin(): { stream: AsyncIterable<Uint8Array>; write(text: string): void; end(): void } {
  const queue: Array<Uint8Array | null> = [];
  let wake: (() => void) | null = null;
  const push = (item: Uint8Array | null): void => {
    queue.push(item);
    wake?.();
    wake = null;
  };
  return {
    stream: {
      async *[Symbol.asyncIterator]() {
        for (;;) {
          if (queue.length === 0)
            await new Promise<void>((resolve) => {
              wake = resolve;
            });
          const item = queue.shift();
          if (item === null || item === undefined) return;
          yield item;
        }
      },
    },
    write: (text) => push(new TextEncoder().encode(text)),
    end: () => push(null),
  };
}

/** A private parent directory; the config directory inside it does not exist yet. */
export function tempConfigDir(): string {
  return path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-test-')), 'config');
}

export function fakeRuntime(
  options: { handler?: Handler; env?: Record<string, string | undefined>; keychain?: FakeKeychain } = {},
): FakeRuntime {
  const dir = tempConfigDir();
  let now = Date.now();
  const captured: Captured = { out: '', err: '' };
  const requests: RecordedRequest[] = [];
  const spawned: FakeRuntime['spawned'] = [];
  const handler: Handler = options.handler ?? (() => new Response('not found', { status: 404 }));
  const rt: FakeRuntime = {
    captured,
    requests,
    spawned,
    dir,
    stdin: '',
    confirmAnswer: false,
    typed: '',
    tty: { stdin: false, stdout: false, stderr: false },
    env: { KN_CONFIG_DIR: dir, ...options.env },
    io: {
      out: (text) => {
        captured.out += text;
      },
      err: (text) => {
        captured.err += text;
      },
      get stdinIsTTY() {
        return rt.tty.stdin;
      },
      get stdoutIsTTY() {
        return rt.tty.stdout;
      },
      get stderrIsTTY() {
        return rt.tty.stderr;
      },
      readStdin: async () => rt.stdin,
      stdinChunks: () =>
        rt.stdinStream ??
        (async function* () {
          if (rt.stdin !== '') yield new TextEncoder().encode(rt.stdin);
        })(),
      readSecretLine: async () => rt.stdin.split(/\r?\n/)[0] ?? '',
      readLine: async (prompt) => {
        captured.err += prompt;
        return rt.typed;
      },
      confirm: async () => rt.confirmAnswer,
    },
    fetch: (async (input: string | URL | Request, init?: RequestInit) => {
      const request = new Request(input, init);
      const body = init?.body === undefined || init.body === null ? '' : String(init.body);
      const headers: Record<string, string> = {};
      request.headers.forEach((value, name) => {
        headers[name] = value;
      });
      requests.push({ method: request.method, url: request.url, headers, body, redirect: init?.redirect });
      const answer = Promise.resolve(
        handler(
          new Request(request.url, {
            method: request.method,
            headers: request.headers,
            ...(body === '' ? {} : { body }),
          }),
        ),
      );
      const signal = init?.signal;
      if (signal === undefined || signal === null) return answer;
      return Promise.race([
        answer,
        new Promise<never>((_, reject) => {
          const abort = (): void => reject(new DOMException('aborted', 'AbortError'));
          if (signal.aborted) abort();
          else signal.addEventListener('abort', abort, { once: true });
        }),
      ]);
    }) as typeof fetch,
    keychain: options.keychain ?? fakeKeychain('unavailable'),
    process: {
      spawnDetached(command, args, env) {
        spawned.push({ command, args, env });
      },
      hostname: () => 'test-host',
      pid: 4242,
      startedAt: 1,
      pidAlive: () => true,
      uid: () => (typeof process.getuid === 'function' ? process.getuid() : -1),
      execPath: '/nonexistent/kelta',
      platform: 'linux',
      arch: 'x64',
      homedir: () => path.dirname(dir),
      cwd: () => path.dirname(dir),
      onInterrupt(handler) {
        rt.interrupts.push(handler);
        return () => {
          rt.interrupts = rt.interrupts.filter((h) => h !== handler);
        };
      },
      onStop(handler) {
        rt.interrupts.push(handler);
        return () => {
          rt.interrupts = rt.interrupts.filter((h) => h !== handler);
        };
      },
      async run(command, args, runOptions) {
        rt.children.push({ command, args, env: runOptions.env, timeoutMs: runOptions.timeoutMs });
        return rt.childOutcome(command, args);
      },
    },
    now: () => now,
    timeZone: () => 'Europe/Berlin',
    sleep: async (ms) => {
      now += ms;
      await new Promise((resolve) => setImmediate(resolve));
    },
    random: (bytes) => new Uint8Array(randomBytes(bytes)),
    setNow(ms) {
      now = ms;
    },
    stdinStream: null,
    children: [],
    childOutcome: () => ({ kind: 'exited', code: 0, stderr: '' }),
    interrupts: [],
    interrupt() {
      for (const handler of [...rt.interrupts]) handler();
    },
  };
  return rt;
}

export const RELEASE: BuildInfo = { version: '1.4.0', commit: 'a'.repeat(40), target: 'linux-x64', release: true };
export const DEV: BuildInfo = { version: '0.0.0-dev+unknown', commit: 'unknown', target: 'linux-x64', release: false };

export function json(body: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json', ...headers } });
}

export function jsonApi(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/vnd.api+json' } });
}

export const ORIGIN = 'https://kelta.example';
export const SLUG = 'acme';
export const BASE = `${ORIGIN}/${SLUG}`;
export const ISSUER_BASE = `${ORIGIN}/auth`;
export const ISSUER = `${ISSUER_BASE}/${SLUG}`;

export function token(prefix: string): string {
  return `${prefix}_${randomBytes(18).toString('base64url')}`;
}

/**
 * A fake platform: `/cli/config.json`, the issuer's discovery, token and revocation endpoints,
 * and `/api/me`. Each issued access token is valid until revoked; refresh tokens rotate, and a
 * second use of a rotated one revokes the family (reuse), as kn-identity does.
 */
export class FakePlatform {
  readonly families = new Map<string, { live: boolean; current: string; used: Set<string> }>();
  readonly access = new Map<string, string>();
  readonly revoked: string[] = [];
  readonly pats = new Map<string, { id: string; token: string }>();
  refreshCount = 0;
  failRefresh: 'none' | 'lost' | 'server' = 'none';
  expiresIn = 900;
  issueRefresh = true;
  email = 'admin@example.com';
  extra: Handler | null = null;

  issue(): { access_token: string; refresh_token?: string; expires_in: number; token_type: string } {
    const accessToken = token('at');
    const family = token('fam');
    const refresh = token('rt');
    this.families.set(family, { live: true, current: refresh, used: new Set() });
    this.access.set(accessToken, family);
    return {
      access_token: accessToken,
      ...(this.issueRefresh ? { refresh_token: refresh } : {}),
      expires_in: this.expiresIn,
      token_type: 'Bearer',
    };
  }

  private familyOf(refresh: string): [string, { live: boolean; current: string; used: Set<string> }] | null {
    for (const entry of this.families) {
      if (entry[1].current === refresh || entry[1].used.has(refresh)) return entry;
    }
    return null;
  }

  /** The request carries a live access token or a known PAT. */
  authorized(request: Request): boolean {
    const bearer = request.headers.get('authorization')?.replace(/^Bearer /, '') ?? '';
    const family = this.access.get(bearer);
    const pat = [...this.pats.values()].find((p) => p.token === bearer);
    return (family !== undefined && this.families.get(family)?.live === true) || pat !== undefined;
  }

  handler: Handler = async (request) => {
    const url = new URL(request.url);
    if (this.extra !== null) {
      const answer = await this.extra(request);
      if (answer.status !== 599) return answer;
    }
    if (url.pathname === '/cli/config.json')
      return json({ issuerBase: ISSUER_BASE, clientId: 'kelta-cli', version: '1.4.0' });
    if (url.pathname === `/auth/${SLUG}/.well-known/openid-configuration`) {
      return json({
        issuer: ISSUER,
        authorization_endpoint: `${ISSUER}/oauth2/authorize`,
        token_endpoint: `${ISSUER}/oauth2/token`,
        revocation_endpoint: `${ISSUER}/oauth2/revoke`,
      });
    }
    if (url.pathname === `/auth/${SLUG}/oauth2/token`) {
      const form = new URLSearchParams(await request.text());
      if (form.get('grant_type') === 'authorization_code') return json(this.issue());
      if (form.get('grant_type') === 'refresh_token') {
        this.refreshCount += 1;
        if (this.failRefresh === 'lost') throw new TypeError('socket hang up');
        if (this.failRefresh === 'server') return json({ error: 'server_error' }, 500);
        const presented = form.get('refresh_token') ?? '';
        const found = this.familyOf(presented);
        if (found === null || !found[1].live) return json({ error: 'invalid_grant' }, 400);
        const [name, family] = found;
        if (family.current !== presented) {
          family.live = false;
          return json({ error: 'invalid_grant' }, 400);
        }
        family.used.add(presented);
        family.current = token('rt');
        const accessToken = token('at');
        this.access.set(accessToken, name);
        return json({
          access_token: accessToken,
          refresh_token: family.current,
          expires_in: this.expiresIn,
          token_type: 'Bearer',
        });
      }
      return json({ error: 'unsupported_grant_type' }, 400);
    }
    if (url.pathname === `/auth/${SLUG}/oauth2/revoke`) {
      const presented = new URLSearchParams(await request.text()).get('token') ?? '';
      this.revoked.push(presented);
      const found = this.familyOf(presented);
      if (found !== null) found[1].live = false;
      const family = this.access.get(presented);
      if (family !== undefined) {
        const f = this.families.get(family);
        if (f !== undefined) f.live = false;
      }
      return new Response(null, { status: 200 });
    }
    if (url.pathname.startsWith(`/${SLUG}/api/`)) {
      if (!this.authorized(request))
        return jsonApi({ errors: [{ status: '401', code: 'UNAUTHENTICATED', title: 'Unauthorized' }] }, 401);
      const rest = url.pathname.slice(SLUG.length + 1);
      if (rest === '/api/me') return jsonApi({ data: { type: 'users', id: 'u1', attributes: { email: this.email } } });
      if (rest === '/api/me/tokens' && request.method === 'GET') {
        return jsonApi({
          data: [...this.pats.values()].map((p) => ({
            type: 'personal-access-tokens',
            id: p.id,
            attributes: { tokenPrefix: p.token.slice(0, 8) },
          })),
        });
      }
      const del = /^\/api\/me\/tokens\/(.+)$/.exec(rest);
      if (del !== null && request.method === 'DELETE') {
        for (const [key, p] of this.pats) if (p.id === del[1]) this.pats.delete(key);
        return new Response(null, { status: 204 });
      }
      return jsonApi({ errors: [{ status: '404', code: 'NOT_FOUND', title: 'Not found' }] }, 404);
    }
    return new Response('not found', { status: 404 });
  };
}
