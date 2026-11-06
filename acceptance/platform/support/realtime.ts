/**
 * P2.02 — the realtime socket for the specs in ../tests/realtime.spec.ts
 * (spec: kn-dev/specs/p2/02-realtime.md). Not a test file.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every case skips until slice p2/02
 * is built (`forSlice('p2/02')` on its describe, ./slices.ts).
 *
 * Kelta Next only. The socket is `<tenant base>/ws/realtime` (`ws://<edge>/<slug>/ws/realtime`,
 * spec E6), opened with the subprotocols `kn.realtime.v1` and `kn.bearer.<access token>` (spec E2).
 * Messages are JSON text frames with a `type` member (kn-protocol `asyncapi/realtime.v1.yaml`).
 *
 * Environment (besides support/events.ts and support/settings.ts):
 *   SOCKET_REVOCABLE_TOKEN  optional. An access token of a tenant A user from a sign-in of its
 *                           own with a public client, used by nothing else: the revocation case
 *                           revokes its grant (as acceptance/edge's REVOCABLE_TOKEN).
 *   SHORT_LIVED_TOKEN       optional. An access token of a tenant A user that expires between
 *                           30 s and 240 s after the case starts: the expiry case waits for it.
 *   REVOCATION_BOUND_MS     optional. How long a revocation may take to reach a socket (default
 *                           1500: spec p1/09b's 1 s plus a margin, as in acceptance/edge).
 */
import { mintPublicToken } from '../../support/credential-command';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export const SOCKET_REVOCABLE_TOKEN = optional('SOCKET_REVOCABLE_TOKEN');
export const SHORT_LIVED_TOKEN = optional('SHORT_LIVED_TOKEN');
/** Mint at the case boundary: a suite-start 60-second token would expire before this job. */
export async function freshRealtimeToken(expiring: boolean): Promise<string> {
  const supplied = expiring ? SHORT_LIVED_TOKEN : SOCKET_REVOCABLE_TOKEN;
  if (supplied !== null) return supplied;
  const required = (name: string): string => {
    const value = optional(name);
    if (value === null) throw new Error(`realtime credential fixture requires ${name}`);
    return value;
  };
  return (await mintPublicToken({issuer: required('REALTIME_ISSUER'), username: required('REALTIME_USERNAME'),
    password: required('REALTIME_PASSWORD'), clientId: required(expiring ? 'REALTIME_EXPIRING_CLIENT_ID' : 'REALTIME_CLIENT_ID')})).accessToken;
}

export const REVOCATION_BOUND_MS = Number(optional('REVOCATION_BOUND_MS') ?? '1500');

export const WAITS = {
  revocable: 'needs SOCKET_REVOCABLE_TOKEN: a tenant A access token from its own sign-in with a public client',
  shortLived: 'needs SHORT_LIVED_TOKEN: a tenant A access token that expires 30 s to 240 s from now',
} as const;

// ---------------------------------------------------------------------------------------------
// The socket
// ---------------------------------------------------------------------------------------------

export type Message = Record<string, unknown>;

/** The socket URL of a tenant base `apiBase` ("<edge>/<slug>"): ws:// or wss:// as its scheme. */
export function socketUrl(apiBase: string): string {
  return `${apiBase.replace(/\/$/, '').replace(/^http/, 'ws')}/ws/realtime`;
}

/** The subprotocols a browser offers: the protocol, then the token's entry (spec E2, C20). */
export function protocolsOf(token: string): string[] {
  return ['kn.realtime.v1', `kn.bearer.${token}`];
}

export class Socket {
  private readonly messages: Message[] = [];
  private readonly waiters: (() => void)[] = [];
  /** Resolves with the close code and reason once the socket closed. */
  readonly closed: Promise<{ code: number; reason: string }>;

  private constructor(private readonly socket: WebSocket) {
    socket.binaryType = 'arraybuffer';
    socket.addEventListener('message', (event) => {
      const text = typeof event.data === 'string' ? event.data : Buffer.from(event.data as ArrayBuffer).toString('utf8');
      try {
        const parsed: unknown = JSON.parse(text);
        this.messages.push(typeof parsed === 'object' && parsed !== null && !Array.isArray(parsed) ? (parsed as Message) : { value: parsed });
      } catch {
        this.messages.push({ raw: text });
      }
      this.wake();
    });
    this.closed = new Promise((resolve) =>
      socket.addEventListener('close', (event) => {
        resolve({ code: event.code, reason: event.reason });
        this.wake();
      }),
    );
  }

  private wake(): void {
    for (const wake of this.waiters.splice(0)) {
      wake();
    }
  }

  /** Opens a socket with `token`; rejects when the handshake is refused or it closes first. */
  static async open(apiBase: string, token: string): Promise<Socket> {
    const socket = new WebSocket(socketUrl(apiBase), protocolsOf(token));
    const client = new Socket(socket);
    await new Promise<void>((resolve, reject) => {
      socket.addEventListener('open', () => resolve(), { once: true });
      void client.closed.then(({ code }) => reject(new Error(`socket closed before open: ${code}`)));
    });
    return client;
  }

  /** Opens a socket and subscribes it to each collection, waiting for every `subscribed`. */
  static async subscribed(apiBase: string, token: string, ...collections: string[]): Promise<Socket> {
    const socket = await Socket.open(apiBase, token);
    for (const collection of collections) {
      await socket.subscribe(collection);
    }
    return socket;
  }

  get readyState(): number {
    return this.socket.readyState;
  }

  send(message: Message): void {
    this.socket.send(JSON.stringify(message));
  }

  /** Sends a frame as given: a text frame for a string, a binary frame for bytes. */
  sendRaw(data: string | Uint8Array): void {
    this.socket.send(data);
  }

  /** Subscribes to `collection` and waits for its `subscribed` reply. */
  async subscribe(collection: string): Promise<void> {
    this.send({ type: 'subscribe', collection });
    await this.next(`subscribed ${collection}`, (m) => m.type === 'subscribed' && m.collection === collection);
  }

  /** Unsubscribes from `collection` and waits for its `unsubscribed` reply. */
  async unsubscribe(collection: string): Promise<void> {
    this.send({ type: 'unsubscribe', collection });
    await this.next(`unsubscribed ${collection}`, (m) => m.type === 'unsubscribed' && m.collection === collection);
  }

  /** The first reply to a subscribe of `collection`: `subscribed` or an error naming it. */
  async subscribeReply(collection: string): Promise<Message> {
    this.send({ type: 'subscribe', collection });
    return this.next(
      `reply to subscribe ${collection}`,
      (m) => (m.type === 'subscribed' || m.type === 'error') && m.collection === collection,
    );
  }

  /** The messages received so far that `match` accepts, left on the queue. */
  received(match: (message: Message) => boolean): Message[] {
    return this.messages.filter(match);
  }

  /**
   * The first message (received so far or later) that `match` accepts; it is taken off the
   * queue. Rejects after `timeoutMs` with the messages seen, or when the socket closes first.
   */
  async next(what: string, match: (message: Message) => boolean, timeoutMs = 20_000): Promise<Message> {
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      const index = this.messages.findIndex(match);
      if (index >= 0) {
        return this.messages.splice(index, 1)[0];
      }
      if (this.socket.readyState === WebSocket.CLOSED) {
        const { code, reason } = await this.closed;
        throw new Error(`${what}: the socket closed (${code} ${reason}); seen ${JSON.stringify(this.messages)}`);
      }
      const left = deadline - Date.now();
      if (left <= 0) {
        throw new Error(`${what}: not within ${timeoutMs} ms; seen ${JSON.stringify(this.messages)}`);
      }
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, left);
        this.waiters.push(() => {
          clearTimeout(timer);
          resolve();
        });
      });
    }
  }

  /** The close code, or a rejection after `timeoutMs` when the socket stays open. */
  async closeCode(what: string, timeoutMs = 20_000): Promise<number> {
    return Promise.race([
      this.closed.then(({ code }) => code),
      new Promise<number>((_, reject) => setTimeout(() => reject(new Error(`${what}: still open after ${timeoutMs} ms`)), timeoutMs)),
    ]);
  }

  close(): void {
    if (this.socket.readyState === WebSocket.OPEN || this.socket.readyState === WebSocket.CONNECTING) {
      this.socket.close(1000);
    }
  }
}

/** A `record.changed` event of `recordId`. */
export function changeOf(recordId: string, changeType?: string): (m: Message) => boolean {
  return (m) => m.type === 'record.changed' && m.recordId === recordId && (changeType === undefined || m.changeType === changeType);
}

/** Decodes a JWT's claims without verifying it (the case only reads `exp` or `iss`). */
export function claimsOf(token: string): Record<string, unknown> {
  const part = token.split('.')[1] ?? '';
  return JSON.parse(Buffer.from(part, 'base64url').toString('utf8')) as Record<string, unknown>;
}
