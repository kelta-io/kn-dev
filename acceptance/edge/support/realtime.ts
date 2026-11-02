/**
 * P2.02 — WebSocket handshakes for ../tests/realtime.spec.ts (spec: kn-dev/specs/p2/02-realtime.md,
 * the edge's part). Not a test file.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/02
 * is built (`forSlice('p2/02')` on its describe, ./slices.ts).
 *
 * A handshake is sent with Node's `http` client, so a case sees the edge's status and error
 * envelope when it refuses (a browser's WebSocket sees only a close). A `101` resolves with the
 * response head and drops the connection.
 *
 * Environment (besides support/edge.ts):
 *   PAT_TOKEN   optional. A personal access token of a tenant A user (slice p2/01): the case that
 *               refuses PATs at the handshake skips without it.
 */
import { createHash, randomBytes } from 'node:crypto';
import { request as httpRequest, type IncomingHttpHeaders } from 'node:http';
import { request as httpsRequest } from 'node:https';

import { edgeUrl, isRecord, optional } from './edge';

export const PAT_TOKEN = optional('PAT_TOKEN');

export interface Handshake {
  readonly status: number;
  /** Header names in lower case. */
  readonly headers: Record<string, string>;
  readonly body: Record<string, unknown>;
}

export interface HandshakeOptions {
  /** The request target on the edge origin. Default `/ws/realtime`. */
  readonly target?: string;
  readonly method?: string;
  /** Added to (or replacing) the upgrade headers; `null` removes one. */
  readonly headers?: Record<string, string | null>;
}

/** The `Sec-WebSocket-Accept` value RFC 6455 §4.2.2 derives from a key. */
export function acceptOf(key: string): string {
  return createHash('sha1').update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest('base64');
}

function lower(headers: IncomingHttpHeaders): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (value !== undefined) {
      out[name.toLowerCase()] = Array.isArray(value) ? value.join(', ') : String(value);
    }
  }
  return out;
}

/**
 * One WebSocket opening handshake to the edge origin. Resolves with `101` and the response head
 * once the edge switched protocols (the connection is then dropped), or with the refusal.
 */
export async function handshake(options: HandshakeOptions = {}): Promise<Handshake & { key: string }> {
  if (edgeUrl === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const base = new URL(edgeUrl);
  const key = randomBytes(16).toString('base64');
  const headers: Record<string, string> = {
    Connection: 'Upgrade',
    Upgrade: 'websocket',
    'Sec-WebSocket-Version': '13',
    'Sec-WebSocket-Key': key,
  };
  for (const [name, value] of Object.entries(options.headers ?? {})) {
    if (value === null) {
      delete headers[name];
    } else {
      headers[name] = value;
    }
  }
  const open = base.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const outgoing = open({
      protocol: base.protocol,
      hostname: base.hostname,
      port: base.port === '' ? undefined : base.port,
      method: options.method ?? 'GET',
      path: options.target ?? '/ws/realtime',
      headers,
      timeout: 30_000,
    });
    outgoing.on('upgrade', (incoming, socket) => {
      socket.destroy();
      resolve({ status: incoming.statusCode ?? 0, headers: lower(incoming.headers), body: {}, key });
    });
    outgoing.on('response', (incoming) => {
      const parts: Buffer[] = [];
      incoming.on('data', (part: Buffer) => parts.push(part));
      incoming.on('end', () => {
        const text = Buffer.concat(parts).toString('utf8');
        let body: unknown = {};
        try {
          body = text.trim() === '' ? {} : JSON.parse(text);
        } catch {
          body = { raw: text };
        }
        resolve({ status: incoming.statusCode ?? 0, headers: lower(incoming.headers), body: isRecord(body) ? body : { value: body }, key });
      });
      incoming.on('error', reject);
    });
    outgoing.on('timeout', () => outgoing.destroy(new Error('handshake: no answer in 30 s')));
    outgoing.on('error', reject);
    outgoing.end();
  });
}

/** The socket target with a token in the query. */
export function withToken(token: string, target = '/ws/realtime'): string {
  return `${target}?token=${encodeURIComponent(token)}`;
}

/** The first error of an edge envelope. */
export function firstError(reply: Handshake): { code?: string; detail?: string } {
  const errors = reply.body.errors;
  return Array.isArray(errors) && isRecord(errors[0]) ? (errors[0] as { code?: string; detail?: string }) : {};
}
