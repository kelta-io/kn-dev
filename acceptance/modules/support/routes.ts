/**
 * P4.06 helpers: a fixture module with routes, calls through the edge to its routes, an event
 * stream reader and a WebSocket client (spec kn-dev specs/p4/06-module-routes.md). Not a test file.
 * Tokens are never printed: every token a case sends is registered as a run secret.
 *
 * A route call reaches the fixture at `{base URL}/routes{rest}` (spec C14), so a case serves
 * `routes/<path>` in the install's space.
 */
import { randomBytes } from 'node:crypto';
import { request as httpRequest, type IncomingHttpHeaders } from 'node:http';
import { request as httpsRequest } from 'node:https';
import type { Duplex } from 'node:stream';

import type { APIRequestContext } from '@playwright/test';

import { isRecord, type Client } from './api';
import { installFixtureModule, type FixtureInstall, type ObjectGrant } from './installs';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from './module-fixture.mjs';
import type { TreeFile } from './modules';
import { registerSecret } from './run-secrets';

/** The package file that declares a module's routes (spec C1). */
export const ROUTES_FILE = 'module-routes.json';

export type RouteMethod = 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

/** One entry of `module-routes.json` (kn-protocol `module-routes.v1`, spec C1). */
export interface ModuleRoute {
  readonly key: string;
  readonly path: string;
  readonly methods: readonly RouteMethod[];
  readonly auth: 'required' | 'public';
  readonly permission?: string;
  readonly kind?: 'http' | 'sse' | 'ws';
  readonly timeoutMs?: number;
  readonly maxBodyBytes?: number;
}

/** `module-routes.json` holding `routes` (anything, so a case can write an invalid file). */
export function routesFile(routes: readonly unknown[], extra: Record<string, unknown> = {}): TreeFile {
  return { path: ROUTES_FILE, content: `${JSON.stringify({ formatVersion: 1, routes, ...extra }, null, 2)}\n` };
}

export interface RoutesInstallOptions {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  readonly routes: readonly ModuleRoute[];
  /** The object grants the admin consents to (default none). */
  readonly grants?: readonly ObjectGrant[];
}

/** Installs a fixture module whose package declares `routes`; waits until it is active. */
export function installRoutesModule(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  options: RoutesInstallOptions,
): Promise<FixtureInstall> {
  return installFixtureModule(request, client, fixture, {
    space: options.space,
    grants: options.grants ?? [],
    packageFiles: [routesFile(options.routes)],
  });
}

/** The public URL of `rest` below a module's prefix on `client`'s tenant (spec C9). */
export function routeUrl(client: Client, moduleId: string, rest = ''): string {
  return `${client.base}/modules/${moduleId}${rest}`;
}

/** The route calls `space` received (paths at or below `{base}/routes`), oldest first. */
export function routeCallsOf(space: FixtureSpace): RecordedRequest[] {
  const root = `${space.prefix}routes`;
  return space.requests().filter((received) => received.path === root || received.path.startsWith(`${root}/`));
}

export interface RouteAnswer {
  readonly status: number;
  /** Lower-case names. */
  readonly headers: Record<string, string>;
  readonly body: Buffer;
}

export interface RouteRequest {
  /** Default `GET`; `OPTIONS` for a CORS preflight. */
  readonly method?: RouteMethod | 'OPTIONS';
  readonly headers?: Record<string, string>;
  readonly body?: string | Buffer;
  /** The bearer token; default `client.token`, `null` sends none. */
  readonly token?: string | null;
}

/** One request to a module route through the edge; follows no redirect and asserts nothing. */
export async function routeCall(
  request: APIRequestContext,
  client: Client,
  moduleId: string,
  rest: string,
  options: RouteRequest = {},
): Promise<RouteAnswer> {
  if (client.base === '') throw new Error(`${client.label}: API_BASE_URL is required (see README.md)`);
  const headers: Record<string, string> = { ...(options.headers ?? {}) };
  const token = options.token === undefined ? client.token : options.token;
  if (token !== null && token !== '') headers.Authorization = `Bearer ${registerSecret(token)}`;
  const response = await request.fetch(routeUrl(client, moduleId, rest), {
    method: options.method ?? 'GET',
    headers,
    data: options.body,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  return { status: response.status(), headers: response.headers(), body: await response.body() };
}

/** The first JSON:API error code of an answer, or `null`. */
export function errorCodeOf(answer: RouteAnswer): string | null {
  try {
    const parsed: unknown = JSON.parse(answer.body.toString('utf8'));
    if (!isRecord(parsed) || !Array.isArray(parsed.errors)) return null;
    const first: unknown = parsed.errors[0];
    return isRecord(first) && typeof first.code === 'string' ? first.code : null;
  } catch {
    return null;
  }
}

/** The first JSON:API error's `meta`, or `{}`. */
export function errorMetaOf(answer: RouteAnswer): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(answer.body.toString('utf8'));
    if (!isRecord(parsed) || !Array.isArray(parsed.errors)) return {};
    const first: unknown = parsed.errors[0];
    return isRecord(first) && isRecord(first.meta) ? first.meta : {};
  } catch {
    return {};
  }
}

/** A streamed answer: its head and each chunk with the time it arrived (ms since the epoch). */
export interface StreamedAnswer {
  readonly status: number;
  readonly headers: IncomingHttpHeaders;
  readonly chunks: readonly { readonly at: number; readonly text: string }[];
}

/** `GET url` with `token` and `Accept: text/event-stream`, read to its end (or `timeoutMs`). */
export function readStream(url: string, token: string, timeoutMs = 30_000): Promise<StreamedAnswer> {
  const target = new URL(url);
  const send = target.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const outgoing = send(target, {
      method: 'GET',
      headers: { Authorization: `Bearer ${registerSecret(token)}`, Accept: 'text/event-stream' },
      timeout: timeoutMs,
    });
    outgoing.on('response', (response) => {
      const chunks: { at: number; text: string }[] = [];
      response.on('data', (chunk: Buffer) => chunks.push({ at: Date.now(), text: chunk.toString('utf8') }));
      response.on('end', () => resolve({ status: response.statusCode ?? 0, headers: response.headers, chunks }));
      response.on('error', reject);
    });
    outgoing.on('timeout', () => outgoing.destroy(new Error(`no end of ${target.pathname} in ${timeoutMs} ms`)));
    outgoing.on('error', reject);
    outgoing.end();
  });
}

/** One frame a socket received. */
export interface Frame {
  readonly opcode: number;
  readonly payload: Buffer;
}

/** An open WebSocket to a module route, or the answer that refused the handshake. */
export interface RouteSocket {
  readonly status: number;
  readonly headers: IncomingHttpHeaders;
  /** Sends one masked text frame (RFC 6455 §5.3). */
  sendText(text: string): void;
  /** Sends a close frame with `code`. */
  close(code: number): void;
  /** The next whole frame (default wait 10 s). */
  next(timeoutMs?: number): Promise<Frame>;
  destroy(): void;
}

function clientFrame(opcode: number, payload: Buffer): Buffer {
  const mask = randomBytes(4);
  const masked = Buffer.from(payload);
  for (let i = 0; i < masked.length; i += 1) masked[i] ^= mask[i % 4];
  let header: Buffer;
  if (masked.length < 126) {
    header = Buffer.from([0x80 | opcode, 0x80 | masked.length]);
  } else {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 0x80 | 126;
    header.writeUInt16BE(masked.length, 2);
  }
  return Buffer.concat([header, mask, masked]);
}

/** Reads whole server frames (unmasked, unfragmented) from `socket`, starting with `head`. */
function frameReader(socket: Duplex, head: Buffer): (timeoutMs: number) => Promise<Frame> {
  let buffered = Buffer.from(head);
  const frames: Frame[] = [];
  const waiting: ((frame: Frame) => void)[] = [];
  const drain = (): void => {
    for (;;) {
      if (buffered.length < 2) return;
      let length = buffered[1] & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (buffered.length < 4) return;
        length = buffered.readUInt16BE(2);
        offset = 4;
      } else if (length === 127) {
        if (buffered.length < 10) return;
        length = Number(buffered.readBigUInt64BE(2));
        offset = 10;
      }
      if (buffered.length < offset + length) return;
      const frame = { opcode: buffered[0] & 0x0f, payload: Buffer.from(buffered.subarray(offset, offset + length)) };
      buffered = buffered.subarray(offset + length);
      const waiter = waiting.shift();
      if (waiter === undefined) frames.push(frame);
      else waiter(frame);
    }
  };
  socket.on('data', (chunk: Buffer) => {
    buffered = Buffer.concat([buffered, chunk]);
    drain();
  });
  drain();
  return (timeoutMs) =>
    new Promise((resolve, reject) => {
      const ready = frames.shift();
      if (ready !== undefined) {
        resolve(ready);
        return;
      }
      const timer = setTimeout(() => reject(new Error(`no frame in ${timeoutMs} ms`)), timeoutMs);
      waiting.push((frame) => {
        clearTimeout(timer);
        resolve(frame);
      });
    });
}

/**
 * Opens a WebSocket to `url` with `token` as the `kn.bearer.` subprotocol entry (spec p2/02 E2), as a
 * browser does, followed by `protocols`. Resolves on the handshake's answer.
 */
export function openRouteSocket(url: string, token: string, protocols: readonly string[]): Promise<RouteSocket> {
  const target = new URL(url);
  const send = target.protocol === 'https:' ? httpsRequest : httpRequest;
  const offered = [`kn.bearer.${registerSecret(token)}`, ...protocols].join(', ');
  return new Promise((resolve, reject) => {
    const outgoing = send(target, {
      method: 'GET',
      headers: {
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Version': '13',
        'Sec-WebSocket-Key': randomBytes(16).toString('base64'),
        'Sec-WebSocket-Protocol': offered,
      },
    });
    outgoing.on('upgrade', (response, socket, head) => {
      const next = frameReader(socket, head);
      resolve({
        status: response.statusCode ?? 101,
        headers: response.headers,
        sendText: (text) => socket.write(clientFrame(0x1, Buffer.from(text, 'utf8'))),
        close: (code) => {
          const payload = Buffer.alloc(2);
          payload.writeUInt16BE(code, 0);
          socket.write(clientFrame(0x8, payload));
        },
        next: (timeoutMs = 10_000) => next(timeoutMs),
        destroy: () => socket.destroy(),
      });
    });
    outgoing.on('response', (response) => {
      response.resume();
      const refused = (): Promise<Frame> => Promise.reject(new Error(`handshake answered ${response.statusCode}`));
      resolve({
        status: response.statusCode ?? 0,
        headers: response.headers,
        sendText: () => undefined,
        close: () => undefined,
        next: refused,
        destroy: () => undefined,
      });
    });
    outgoing.on('error', reject);
    outgoing.end();
  });
}
