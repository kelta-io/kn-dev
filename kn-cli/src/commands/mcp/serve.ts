/**
 * `kelta mcp serve` (kn-dev spec p5/22 C6–C10): a stdio MCP proxy to the tenant's kn-mcp endpoint
 * with the profile's session. Security path: a long-running process that sends the session's token.
 *
 * - stdin is MCP's stdio transport: one JSON-RPC message per line. Each message is `POST`ed to
 *   `<origin>/<slug>/modules/kn-mcp`, or with `--admin` its admin address (kn-dev spec p8/41 R29;
 *   `http/module.ts` builds both URLs), unchanged, and each answer is written to
 *   stdout as one line. A 2026-07-28 message carries its own `_meta` version: the proxy sends it as
 *   `MCP-Protocol-Version` with `Mcp-Method` and `Mcp-Name` (`mcpHeaders`); a 2025 message gets
 *   the version `initialize` answered. stdout carries JSON-RPC lines only; stderr a start line and error lines.
 * - The first message is forwarded alone; then up to `--max-in-flight` requests at once, in order;
 *   notifications, client responses and `ping` never wait. Each request has `--timeout`'s deadline
 *   (`MCP_TIMEOUT`); a `notifications/cancelled` aborts the request locally (no answer written).
 * - A line that is not JSON is `-32700`; JSON that is not one object, or a line over 1 MiB, is
 *   `-32600`; all with `id: null`, nothing sent, and the proxy keeps serving.
 * - The connection is resolved again for each request, so a session that ends answers
 *   `SESSION_ENDED`, then `AUTH_REQUIRED`, until `kelta auth login` signs the profile in again.
 * - At the end of stdin it waits for the answers in flight, then exits 0; `SIGINT` or `SIGTERM`
 *   stops it at once, exit 0. No token reaches stdout, stderr or an answer.
 */
import type { Connection } from '../../auth/session.ts';
import { type CommandDefinition, type Context, intOption, PRINTED } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError, type ErrorObject, errorObjectsOf } from '../../errors.ts';
import { type Exchange, LostAnswer } from '../../http/fetch.ts';
import { type McpAddress, mcpNameHeader, plainHeader, sendModule } from '../../http/module.ts';
import { addressOf, notInstalled } from './protocol.ts';

/** kn-mcp's `maxBodyBytes` (spec p5/14): a longer line is refused unread. */
export const MAX_LINE_BYTES = 1_048_576;
export const DEFAULT_MAX_IN_FLIGHT = 8;
export const DEFAULT_TIMEOUT_SECONDS = 130;
const PROTOCOL_VERSION = /^[0-9A-Za-z.-]{1,32}$/;
/** Where an MCP 2026-07-28 message declares its version (kn-dev spec p8/12 C1). */
const META_VERSION = 'io.modelcontextprotocol/protocolVersion';

/**
 * The MCP headers of one message (kn-dev spec p5/22 C7, as amended for MCP 2026-07-28). A message
 * whose `params._meta` names a version is a 2026 message: it gets that version, `Mcp-Method`, and
 * for `tools/call` and `resources/read` `Mcp-Name`. Any other message gets the `initialize`
 * answer's version, if any, and nothing else. A value that cannot be a header is left out, so
 * kn-mcp refuses the message (`-32020`) rather than the proxy guessing.
 */
export function mcpHeaders(
  message: Message,
  negotiated: string | undefined,
): { protocolVersion?: string; method?: string; name?: string } {
  const params = isObject(message.params) ? message.params : undefined;
  const meta = params !== undefined && isObject(params._meta) ? params._meta : undefined;
  const declared = meta?.[META_VERSION];
  if (typeof declared !== 'string') return negotiated === undefined ? {} : { protocolVersion: negotiated };
  const headers: { protocolVersion?: string; method?: string; name?: string } = {};
  if (PROTOCOL_VERSION.test(declared)) headers.protocolVersion = declared;
  const method = message.method;
  if (typeof method !== 'string') return headers;
  if (plainHeader(method)) headers.method = method;
  const name = method === 'tools/call' ? params?.name : method === 'resources/read' ? params?.uri : undefined;
  if (typeof name === 'string') headers.name = mcpNameHeader(name);
  return headers;
}

type Id = string | number | null;
type Message = Record<string, unknown>;

/** A JSON-RPC error answer. */
export function errorAnswer(id: Id, code: number, message: string, data?: unknown): Message {
  return { jsonrpc: '2.0', id, error: { code, message, ...(data === undefined ? {} : { data }) } };
}

function cliAnswer(id: Id, error: CliError, status: number | null): Message {
  return errorAnswer(id, -32000, `${error.code}: ${error.detail}`, { status, errors: [error.toObject()] });
}

/** Splits a byte stream into lines, at most `max` bytes each; a longer line comes back as `overflow`. */
export async function* lines(
  chunks: AsyncIterable<Uint8Array>,
  max = MAX_LINE_BYTES,
): AsyncGenerator<{ kind: 'line'; text: string } | { kind: 'overflow' }> {
  const decoder = new TextDecoder('utf-8');
  let parts: Uint8Array[] = [];
  let size = 0;
  let discarding = false;
  for await (const chunk of chunks) {
    let start = 0;
    for (;;) {
      const at = chunk.indexOf(0x0a, start);
      const end = at === -1 ? chunk.length : at;
      if (!discarding) {
        const piece = chunk.subarray(start, end);
        if (size + piece.length > max) {
          discarding = true;
          parts = [];
          size = 0;
        } else if (piece.length > 0) {
          parts.push(piece);
          size += piece.length;
        }
      }
      if (at === -1) break;
      if (discarding) {
        discarding = false;
        yield { kind: 'overflow' };
      } else {
        const bytes = new Uint8Array(size);
        let offset = 0;
        for (const part of parts) {
          bytes.set(part, offset);
          offset += part.length;
        }
        yield { kind: 'line', text: decoder.decode(bytes).replace(/\r$/, '') };
      }
      parts = [];
      size = 0;
      start = at + 1;
    }
  }
  if (discarding) yield { kind: 'overflow' };
  else if (size > 0) {
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const part of parts) {
      bytes.set(part, offset);
      offset += part.length;
    }
    yield { kind: 'line', text: decoder.decode(bytes).replace(/\r$/, '') };
  }
}

/** The `data` of each `message` event of an event stream; comments (`: keep-alive`) ignored. */
export function eventMessages(body: string): string[] {
  const out: string[] = [];
  for (const block of body.replace(/\r\n/g, '\n').split(/\n\n+/)) {
    let event = 'message';
    const data: string[] = [];
    for (const line of block.split('\n')) {
      if (line === '' || line.startsWith(':')) continue;
      const at = line.indexOf(':');
      const field = at === -1 ? line : line.slice(0, at);
      const value = at === -1 ? '' : line.slice(at + 1).replace(/^ /, '');
      if (field === 'event') event = value;
      else if (field === 'data') data.push(value);
    }
    if (event === 'message' && data.length > 0) out.push(data.join('\n'));
  }
  return out;
}

function isObject(value: unknown): value is Message {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function idOf(message: Message): Id | undefined {
  if (!('id' in message)) return undefined;
  const id = message.id;
  return typeof id === 'string' || typeof id === 'number' || id === null ? id : undefined;
}

function mediaType(headers: Headers): string {
  return (headers.get('content-type') ?? '').split(';')[0]?.trim().toLowerCase() ?? '';
}

interface Flight {
  controller: AbortController;
  cancelled: boolean;
}

export interface ServeOptions {
  address: McpAddress;
  maxInFlight: number;
  timeoutMs: number;
}

/** The proxy's state for one run; `serve` drives it. Exported for its tests. */
export class McpProxy {
  private protocolVersion: string | undefined;
  private first = true;
  private active = 0;
  private readonly waiting: Array<{ message: Message; id: Id }> = [];
  private readonly flights = new Map<string, Flight>();
  private readonly running = new Set<Promise<void>>();
  private stopped = false;

  constructor(
    private readonly ctx: Context,
    private readonly connect: () => Connection,
    private readonly options: ServeOptions,
  ) {}

  private write(message: unknown): void {
    if (this.stopped) return;
    this.ctx.rt.io.out(`${JSON.stringify(message)}\n`);
  }

  private warn(text: string): void {
    if (!this.stopped) this.ctx.rt.io.err(`kelta mcp serve: ${text}\n`);
  }

  /** One input line. Resolves when the proxy may read the next one. */
  async line(text: string): Promise<void> {
    if (text.trim() === '') return;
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      this.write(errorAnswer(null, -32700, 'Parse error'));
      return;
    }
    if (!isObject(parsed)) {
      this.write(errorAnswer(null, -32600, 'Invalid Request: one JSON object per line'));
      return;
    }
    const id = idOf(parsed);
    const method = typeof parsed.method === 'string' ? parsed.method : undefined;
    if (this.first) {
      // MCP's lifecycle starts with `initialize`, whose answer fixes the version header.
      this.first = false;
      await this.forward(parsed, id === undefined || method === undefined ? undefined : id);
      return;
    }
    if (method === 'notifications/cancelled') this.cancel(parsed);
    // Notifications, the client's responses and `ping` never wait behind the cap.
    if (id === undefined || method === undefined || method === 'ping') {
      this.track(this.forward(parsed, method === undefined ? undefined : id));
      return;
    }
    this.waiting.push({ message: parsed, id });
    this.pump();
  }

  /** The end of overflowing input. */
  overflow(): void {
    this.write(errorAnswer(null, -32600, `Invalid Request: a line over ${MAX_LINE_BYTES} bytes`));
  }

  private pump(): void {
    while (this.active < this.options.maxInFlight && this.waiting.length > 0) {
      const next = this.waiting.shift() as { message: Message; id: Id };
      this.active += 1;
      this.track(
        this.forward(next.message, next.id).finally(() => {
          this.active -= 1;
          this.pump();
        }),
      );
    }
  }

  private track(work: Promise<void>): void {
    this.running.add(work);
    void work.finally(() => this.running.delete(work));
  }

  private cancel(message: Message): void {
    const params = isObject(message.params) ? message.params : {};
    const requestId = params.requestId;
    if (typeof requestId !== 'string' && typeof requestId !== 'number') return;
    const key = JSON.stringify(requestId);
    const index = this.waiting.findIndex((entry) => JSON.stringify(entry.id) === key);
    if (index !== -1) this.waiting.splice(index, 1);
    const flight = this.flights.get(key);
    if (flight !== undefined) {
      flight.cancelled = true;
      flight.controller.abort();
    }
  }

  /** Waits for every answer in flight and every queued request. */
  async drain(): Promise<void> {
    while (this.running.size > 0 || this.waiting.length > 0) {
      await Promise.race([...this.running]);
    }
  }

  stop(): void {
    this.stopped = true;
    this.waiting.length = 0;
    for (const flight of this.flights.values()) flight.controller.abort();
  }

  /**
   * Sends one message; writes its answer. `id` is the request's id, or undefined for a
   * notification or a response of the client (whose answers are not written).
   */
  private async forward(message: Message, id: Id | undefined): Promise<void> {
    const controller = new AbortController();
    const flight: Flight = { controller, cancelled: false };
    const key = id === undefined ? null : JSON.stringify(id);
    if (key !== null) this.flights.set(key, flight);
    const method = typeof message.method === 'string' ? message.method : '(response)';
    try {
      let answer: Exchange;
      try {
        answer = await sendModule(this.ctx.rt, this.connect(), this.ctx.verbose, {
          address: this.options.address,
          body: JSON.stringify(message),
          timeoutMs: this.options.timeoutMs,
          signal: controller.signal,
          ...mcpHeaders(message, this.protocolVersion),
        });
      } catch (error) {
        if (flight.cancelled || this.stopped) return;
        this.failed(id, method, error);
        return;
      }
      if (flight.cancelled || this.stopped) return;
      this.answered(message, id, method, answer);
    } finally {
      if (key !== null && this.flights.get(key) === flight) this.flights.delete(key);
    }
  }

  private failed(id: Id | undefined, method: string, error: unknown): void {
    let cli: CliError;
    if (error instanceof LostAnswer) {
      cli = /abort/i.test(error.message)
        ? new CliError('MCP_TIMEOUT', `no answer to ${method} within ${this.options.timeoutMs / 1000} s`)
        : new CliError('NETWORK_ERROR', `kn-mcp: ${error.message}`);
    } else if (error instanceof CliError) cli = error;
    else cli = new CliError('INTERNAL_ERROR', error instanceof Error ? error.message : String(error));
    if (id === undefined) {
      this.warn(`${method} failed: ${cli.code}: ${cli.detail}`);
      return;
    }
    this.write(cliAnswer(id, cli, null));
  }

  private answered(message: Message, id: Id | undefined, method: string, answer: Exchange): void {
    if (answer.status === 202) return;
    if (answer.status === 200) {
      const type = mediaType(answer.headers);
      const texts = type === 'text/event-stream' ? eventMessages(answer.text()) : [answer.text()];
      for (const text of texts) {
        let parsed: unknown;
        try {
          parsed = JSON.parse(text);
        } catch {
          if (id !== undefined)
            this.write(
              cliAnswer(id, new CliError('INVALID_RESPONSE', 'kn-mcp answered a message that is not JSON'), 200),
            );
          continue;
        }
        if (id !== undefined && isObject(parsed) && parsed.id === null) parsed = { ...parsed, id };
        if (message.method === 'initialize' && isObject(parsed) && isObject(parsed.result)) {
          const version = parsed.result.protocolVersion;
          if (typeof version === 'string' && PROTOCOL_VERSION.test(version)) this.protocolVersion = version;
        }
        this.write(parsed);
      }
      return;
    }
    let body: unknown = null;
    try {
      body = JSON.parse(answer.text());
    } catch {
      // not JSON
    }
    if (id === undefined) {
      this.warn(`${method} failed: HTTP ${answer.status}`);
      return;
    }
    if (isObject(body) && body.jsonrpc === '2.0' && isObject(body.error)) {
      this.write({ jsonrpc: '2.0', id, error: body.error });
      return;
    }
    const errors: ErrorObject[] = errorObjectsOf(body);
    const code =
      answer.status === 401
        ? 'TOKEN_INVALID'
        : answer.status === 404
          ? 'MCP_NOT_INSTALLED'
          : (errors[0]?.code ?? `HTTP_${answer.status}`);
    const detail =
      answer.status === 401
        ? 'kn-mcp refused the session'
        : answer.status === 404
          ? notInstalled(this.options.address)
          : (errors[0]?.detail ?? errors[0]?.title ?? `HTTP ${answer.status}`);
    this.write(errorAnswer(id, -32000, `${code}: ${detail}`, { status: answer.status, errors }));
  }
}

export const mcpServe: CommandDefinition = {
  group: 'mcp',
  name: 'serve',
  summary: "A stdio MCP server that forwards each message to the tenant's kn-mcp with the profile's session",
  arguments: [],
  options: [
    { flags: '--admin', description: "use kn-mcp's admin address: the tools that change the workspace's setup" },
    { flags: '--max-in-flight <n>', description: `requests sent at once, 1-32 (default ${DEFAULT_MAX_IN_FLIGHT})` },
    {
      flags: '--timeout <seconds>',
      description: `each request's deadline, 10-600 (default ${DEFAULT_TIMEOUT_SECONDS})`,
    },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta mcp serve --profile <profile>',
      description: 'what an MCP client runs (kelta mcp install writes it)',
    },
    {
      command: 'kelta mcp serve --profile <profile> --admin',
      description: 'the same for the admin address (kelta mcp install --admin writes it)',
    },
  ],
  async run(ctx, _args, options) {
    const { rt } = ctx;
    const serveOptions: ServeOptions = {
      address: addressOf(options),
      maxInFlight: intOption(options, 'maxInFlight', '--max-in-flight', 1, 32, DEFAULT_MAX_IN_FLIGHT),
      timeoutMs: intOption(options, 'timeout', '--timeout', 10, 600, DEFAULT_TIMEOUT_SECONDS) * 1000,
    };
    // C6: no connection at all fails before stdin is read.
    const first = resolveConnection(rt, ctx.verbose, ctx.profile);
    const where = `${first.base.origin}/${first.base.slug}${serveOptions.address === 'admin' ? ' (admin)' : ''}`;
    rt.io.err(`kelta mcp serve: ${where} as ${first.profileName ?? 'environment'}\n`);
    const proxy = new McpProxy(ctx, () => resolveConnection(rt, ctx.verbose, ctx.profile), serveOptions);
    const iterator = rt.io.stdinChunks()[Symbol.asyncIterator]();
    const chunks: AsyncIterable<Uint8Array> = { [Symbol.asyncIterator]: () => iterator };
    let stop: () => void = () => {};
    const stopped = new Promise<'stopped'>((resolve) => {
      stop = () => resolve('stopped');
    });
    const undo = rt.process.onStop(() => stop());
    try {
      const reading = (async () => {
        for await (const item of lines(chunks)) {
          if (item.kind === 'overflow') proxy.overflow();
          else await proxy.line(item.text);
        }
        await proxy.drain();
        return 'ended' as const;
      })();
      const outcome = await Promise.race([reading, stopped]);
      if (outcome === 'stopped') {
        proxy.stop();
        void iterator.return?.();
        void reading.catch(() => {});
      }
    } finally {
      undo();
    }
    return PRINTED;
  },
};
