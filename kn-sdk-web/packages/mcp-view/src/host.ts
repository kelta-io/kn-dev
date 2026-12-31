/**
 * The View's `Host` (kn-dev spec p8/08 R11; a security path): which of the core's effects reaches
 * which host capability. Every member of `@kn/ui-core`'s `Host` is here or deliberately absent:
 *
 * - `http` is `tools/call view_request` (R13): a `GET`, or one of the two `POST`s that run a report
 *   and change no data (`COMPUTATIONS`, kn-dev spec p11/03 R8), by its exact path and with the
 *   members it may carry. Any other effect is answered here with `403 VIEW_REQUEST_REFUSED`
 *   (`write-tier`) and never sent.
 * - `openExternal` is `ui/open-link` with the URL the core and `execute` already checked.
 * - `navigate` opens the workspace (kn-dev spec p8/10 R18): an admin-written page's route, by
 *   name, as `{workspace.origin}/{workspace.slug}{path}` with each `:param` filled and encoded once,
 *   through `ui/open-link`, when the host offers `openLinks`. A route the result does not list, an
 *   unfilled param or a param that is not a string opens nothing. A model-written view has no
 *   routes (p8/08 R10), so nothing.
 * - `realtimeSend` does nothing: no socket (R12).
 * - `inert` (a read-only session's `submitForm`, `invoke` or record action, kn-dev spec p8/10 R14)
 *   is the View's own toast (R15).
 * - `upload`, `pickFiles` and `saveFile` answer no file and `network`, so `execute` never falls
 *   back to its own `fetch` upload.
 * - `renderInk`, `scan`, `locate`, `recordAction` and `focus` are absent: their blocks are excluded
 *   (R9), the context offers no capability, and a read-only session turns a record action inert.
 *
 * On its first open the View also calls `view_open` (kn-dev spec p8/37 R19a), whose answers its
 * relay gate hands to the reads equal to them, once each.
 *
 * The View sends no `ui/message`, no `ui/update-model-context` and no `tools/call` of another
 * tool: `guardBridge` refuses them, so no record data reaches the model's context through it.
 */
import type { AnswerResult, Host, HttpEffect } from '@kn/ui-core';
import { type Bridge, BridgeError } from './bridge.ts';
import type { ViewRoute } from './manifest.ts';

/** The tool every read of the View goes through but the first open's. */
export const RELAY_TOOL = 'view_request';
/** The first open's reads in one call (kn-dev spec p8/37 R16). */
export const OPEN_TOOL = 'view_open';
const VIEW_TOOLS: readonly unknown[] = [RELAY_TOOL, OPEN_TOOL];

/**
 * The two `POST`s the View sends (kn-dev spec p11/03 R8): a report's preview and its run. kn-mcp's
 * relay and the shared core's `read_only.rs` name the same two (kn-mcp's `computations_agree`).
 */
export const COMPUTATIONS: readonly string[] = ['/api/report-previews', '/api/report-runs'];
/** The attributes both may carry, `mode` only as `live`; never `summary` (R30). */
const COMPUTE_ATTRIBUTES: readonly string[] = ['parameters', 'timeZone', 'datasets', 'mode'];

/** Whether `value` is an object whose members are all in `names`. */
function holdsOnly(value: unknown, names: readonly string[]): value is Record<string, unknown> {
  return (
    typeof value === 'object' &&
    value !== null &&
    !Array.isArray(value) &&
    Object.keys(value).every((name) => names.includes(name))
  );
}

/** Whether `effect` is one of the two computations, with a document it may carry. */
export function computes(effect: HttpEffect): boolean {
  if (effect.method !== 'POST' || !COMPUTATIONS.includes(effect.path) || effect.query.length > 0) return false;
  const { body } = effect;
  if (!holdsOnly(body, ['data']) || !holdsOnly(body.data, ['type', 'attributes', 'relationships'])) return false;
  const { type, attributes = {}, relationships = {} } = body.data;
  // A run names its saved report, a preview holds its definition.
  const runs = effect.path === '/api/report-runs';
  return (
    type === (runs ? 'report-runs' : 'report-previews') &&
    holdsOnly(attributes, runs ? COMPUTE_ATTRIBUTES : [...COMPUTE_ATTRIBUTES, 'definition']) &&
    (attributes.mode === undefined || attributes.mode === 'live') &&
    holdsOnly(relationships, runs ? ['report'] : [])
  );
}

/** The requests the View sends to the host. */
export const VIEW_REQUESTS: readonly string[] = ['ui/initialize', 'tools/call', 'ui/open-link'];
/** The notifications the View sends to the host. */
export const VIEW_NOTIFICATIONS: readonly string[] = ['ui/notifications/initialized', 'ui/notifications/size-changed'];

/**
 * The bridge the View's parts get: a request other than `VIEW_REQUESTS`, a `tools/call` of a tool
 * other than `VIEW_TOOLS`, or a notification other than `VIEW_NOTIFICATIONS` is never sent.
 */
export function guardBridge(bridge: Bridge): Bridge {
  return {
    request(method, params, signal) {
      const tool = (params as { name?: unknown } | null)?.name;
      if (!VIEW_REQUESTS.includes(method) || (method === 'tools/call' && !VIEW_TOOLS.includes(tool))) {
        return Promise.reject(new Error(`the View does not send ${method}`));
      }
      return bridge.request(method, params, signal);
    },
    notify(method, params) {
      if (VIEW_NOTIFICATIONS.includes(method)) bridge.notify(method, params);
    },
    on: (method, listener) => bridge.on(method, listener),
  };
}

/** What the View's own frame does for the host. */
export interface ViewUi {
  toast(severity: string, text: string): void;
  /** The View's own dialog with the core's prompt; resolves true for yes, false on an abort. */
  confirm(prompt: unknown, signal: AbortSignal): Promise<boolean>;
  /** Shows "Sign in to Kelta again in your client", with no retry. */
  signedOut(): void;
  /** Applies the resolved default theme. */
  applyTheme(resolved: unknown): void;
  /** A read-only session's action that did not run (kn-dev spec p8/10 R15). */
  inert?(session: string, action: string): void;
}

/** Where an admin-written page may link (kn-dev spec p8/10 R18). */
export interface ViewLinks {
  readonly workspace: { readonly origin: string; readonly slug: string };
  readonly routes: readonly ViewRoute[];
  /** The host offers `openLinks` (`hostCapabilities`); without it a link is text. */
  readonly openLinks: boolean;
}

/**
 * R18: the workspace URL of `route` with `params`, or null: a route `routes` does not list, an
 * unknown workspace, an unfilled `:param` or a param that is not a string. Each value is
 * percent-encoded once. `query`, a link's page query (kn-dev spec p2/34 R9: a related list's
 * "show all" filter), is added as the URL's search, each value encoded by `URLSearchParams`.
 */
export function workspaceUrl(
  links: Pick<ViewLinks, 'workspace' | 'routes'>,
  route: string,
  params: Readonly<Record<string, unknown>>,
  query?: Readonly<Record<string, string>>,
): string | null {
  const { origin, slug } = links.workspace;
  const found = links.routes.find((candidate) => candidate.name === route);
  if (found === undefined || origin === '' || slug === '') return null;
  let unfilled = false;
  const path = found.path
    .split('/')
    .map((segment) => {
      if (!segment.startsWith(':')) return segment;
      const value = params[segment.slice(1)];
      if (typeof value !== 'string' || value === '') {
        unfilled = true;
        return segment;
      }
      return encodeURIComponent(value);
    })
    .join('/');
  if (unfilled) return null;
  const search = new URLSearchParams(query ?? {}).toString();
  return `${origin}/${encodeURIComponent(slug)}${path}${search === '' ? '' : `?${search}`}`;
}

interface ToolError {
  readonly code?: unknown;
}

/** One error object: the View's own answer to a write. */
function refusedWrite(): unknown {
  return {
    errors: [
      {
        status: '403',
        code: 'VIEW_REQUEST_REFUSED',
        title: 'Views only read',
        meta: { reason: 'write-tier' },
      },
    ],
  };
}

const HEADER_NAMES = ['ETag', 'Location', 'Content-Type'] as const;

/** A `view_request` result (`view-result.v1` `$defs/relayResult`) as the core's answer. */
function relayAnswer(structured: unknown): AnswerResult {
  const { status, headers, body } = (structured ?? {}) as { status?: unknown; headers?: unknown; body?: unknown };
  if (typeof status !== 'number' || !Number.isInteger(status) || status < 100 || status > 599) {
    return { failure: 'network' };
  }
  const answered: Record<string, string> = {};
  for (const name of HEADER_NAMES) {
    const value = (headers as Record<string, unknown> | null | undefined)?.[name];
    if (typeof value === 'string') answered[name] = value;
  }
  return (body === null || body === undefined
    ? { status, headers: answered }
    : { status, headers: answered, body }) as unknown as AnswerResult;
}

/** The status a relay tool error answers with (R11); none is a failure. */
const TOOL_ERROR_STATUS: Readonly<Record<string, number>> = {
  VIEW_REQUEST_REFUSED: 403,
  RESULT_TOO_LARGE: 413,
  INVALID_ARGUMENT: 400,
};

/** A `view_request` tool error (`isError`, `{status, errors}`) as the core's answer. */
function toolErrorAnswer(structured: unknown): AnswerResult {
  const errors = (structured as { errors?: unknown } | null)?.errors;
  const list = Array.isArray(errors) ? errors : [];
  const code = (list[0] as ToolError | undefined)?.code;
  if (typeof code === 'string' && Object.hasOwn(TOOL_ERROR_STATUS, code)) {
    return {
      status: TOOL_ERROR_STATUS[code] as number,
      headers: {},
      body: { errors: list },
    } as unknown as AnswerResult;
  }
  // kn-mcp's own deadline (PLATFORM_TIMEOUT) is the core's timeout; anything else did not arrive.
  return { failure: code === 'PLATFORM_TIMEOUT' ? 'timeout' : 'network' };
}

/** The `view_request` arguments of an `http` effect (`view-result.v1` `$defs/relayInput`). */
export function relayArguments(effect: HttpEffect): Record<string, unknown> {
  const query = effect.query as unknown as readonly (readonly [string, string])[];
  if (effect.method === 'POST') return { method: 'POST', path: effect.path, body: effect.body };
  return {
    method: 'GET',
    path: effect.path,
    ...(query.length === 0 ? {} : { query: query.map(([name, value]) => [name, value]) }),
  };
}

/** A relay's answer and, when kn-mcp or the host refused it as busy, how long to hold (R5). */
interface Relayed {
  readonly answer: AnswerResult;
  /** Refused `429` or `503`: the `Retry-After` in ms, or null when it named none. */
  readonly busy?: number | null;
}

/** The `data.code`s of kn-mcp's busy refusals (kn-dev spec p8/21 R6, R7). */
const BUSY_CODES: readonly string[] = ['MCP_BUSY_CALLER', 'MCP_BUSY'];

/** A `Retry-After` of delta seconds, in ms; anything else is null. */
function retryAfterMs(value: unknown): number | null {
  if (typeof value === 'number' && Number.isFinite(value) && value >= 0) return value * 1000;
  if (typeof value === 'string' && /^\d+$/.test(value.trim())) return Number(value.trim()) * 1000;
  return null;
}

/** Whether a host's error for the `tools/call` is a busy refusal: kn-mcp's `429` or `503`. */
function busyError(error: unknown): number | null | undefined {
  if (!(error instanceof BridgeError)) return undefined;
  const data = (error.data ?? {}) as { code?: unknown; status?: unknown; retryAfter?: unknown };
  const busy =
    (typeof data.code === 'string' && BUSY_CODES.includes(data.code)) || data.status === 429 || data.status === 503;
  return busy ? retryAfterMs(data.retryAfter) : undefined;
}

/** One request through `view_request`, as the core's answer. */
async function relay(bridge: Bridge, effect: HttpEffect, signal: AbortSignal): Promise<Relayed> {
  let result: unknown;
  try {
    result = await bridge.request('tools/call', { name: RELAY_TOOL, arguments: relayArguments(effect) }, signal);
  } catch (error) {
    const answer: AnswerResult = { failure: signal.aborted ? 'cancelled' : 'network' };
    const busy = signal.aborted ? undefined : busyError(error);
    return busy === undefined ? { answer } : { answer, busy };
  }
  const { isError, structuredContent } = (result ?? {}) as { isError?: unknown; structuredContent?: unknown };
  if (isError === true) return { answer: toolErrorAnswer(structuredContent) };
  const { status, headers } = (structuredContent ?? {}) as { status?: unknown; headers?: Record<string, unknown> };
  const answer = relayAnswer(structuredContent);
  return status === 429 || status === 503 ? { answer, busy: retryAfterMs(headers?.['Retry-After']) } : { answer };
}

/** The bound when the result names none (kn-dev spec p8/21 R3, R9). */
export const DEFAULT_RELAYS_IN_FLIGHT = 4;
/** The first hold after a busy refusal with no `Retry-After`, and the longest (R5). */
export const FIRST_HOLD_MS = 1_000;
export const LONGEST_HOLD_MS = 30_000;

/** What `view_open` is asked with (`view-open.v1` `$defs/input`). */
export interface ViewOpening {
  readonly definition: unknown;
  readonly params: unknown;
  readonly routes: unknown;
  readonly origin: string;
  readonly context: {
    readonly now: string;
    readonly timeZone: string;
    readonly locale: string;
    readonly sizeClass: string;
    readonly weekStart: number;
  };
}

/** The first reads' answers by [`readKey`]. */
export type Primed = Map<string, AnswerResult>;

/** What makes two `GET`s one read: the path and the ordered query. */
function readKey(path: unknown, query: unknown): string {
  return JSON.stringify([path, query]);
}

/** What makes two requests one: a computation's document too. */
function requestKey(effect: HttpEffect): string {
  return effect.method === 'POST'
    ? JSON.stringify(['POST', effect.path, effect.body])
    : readKey(effect.path, effect.query);
}

/** How much longer than `view-open-wait-ms` the View waits for its `view_open` (R19b). */
export const OPEN_GRACE_MS = 1_000;

/**
 * Kn-dev spec p8/37 R19a, R19b: calls `view_open` and gives its answers. An unknown tool, a
 * refusal, a failure, another contract version or no answer in `waitMs` plus 1 s gives none, so
 * every read goes through `view_request`; the person sees nothing of it.
 */
export async function openReads(
  bridge: Bridge,
  opening: ViewOpening,
  waitMs: number,
  clock: Clock = REAL_CLOCK,
): Promise<Primed> {
  const primed: Primed = new Map();
  const late = new AbortController();
  const timeout = new Promise<null>((resolve) => {
    clock.later(() => {
      resolve(null);
      late.abort();
    }, waitMs + OPEN_GRACE_MS);
  });
  const called = bridge
    .request('tools/call', { name: OPEN_TOOL, arguments: { ...opening } }, late.signal)
    .catch(() => null);
  const result = (await Promise.race([called, timeout])) as { isError?: unknown; structuredContent?: unknown } | null;
  const { contractVersion, answers } = (result?.structuredContent ?? {}) as {
    contractVersion?: unknown;
    answers?: unknown;
  };
  if (result === null || result?.isError === true || contractVersion !== 1 || !Array.isArray(answers)) return primed;
  for (const answer of answers as { path?: unknown; query?: unknown }[]) {
    const relayed = relayAnswer(answer);
    if ('status' in relayed) primed.set(readKey(answer.path, answer.query), relayed);
  }
  return primed;
}

/** What the relay gate needs of time; tests give a fake. */
export interface Clock {
  now(): number;
  later(run: () => void, ms: number): unknown;
}

const REAL_CLOCK: Clock = { now: () => Date.now(), later: (run, ms) => setTimeout(run, ms) };

interface Waiting {
  readonly effect: HttpEffect;
  readonly signal: AbortSignal;
  readonly key: string;
  resolve(answer: AnswerResult): void;
  aborted?: () => void;
}

/**
 * Kn-dev spec p8/21 R3–R5: the one gate every `view_request` of one View passes, across all of
 * its sessions. At most `limit` relays are pending; the rest wait first in, first out, and one
 * whose signal aborts while it waits (its runtime disposed) is dropped, never sent. A `GET` equal
 * to a pending one (path and ordered query) joins it. A busy refusal (`429` or `503`) holds every
 * new relay for its `Retry-After`, or 1 s doubling to 30 s when it names none; any answered relay
 * resets that. Nothing is re-sent: the core re-reads.
 *
 * Kn-dev spec p8/37 R19a: while the first open is primed ([`prime`]), its reads wait for the
 * `view_open` answers; a read equal to one takes it, once, and every other is relayed. Once those
 * reads have settled, what is left of the answers is dropped.
 */
export class RelayGate {
  private limit = DEFAULT_RELAYS_IN_FLIGHT;
  private inFlight = 0;
  private readonly queue: Waiting[] = [];
  private readonly pending = new Map<string, Promise<AnswerResult>>();
  private holdUntil = 0;
  private refusals = 0;
  private timer = false;
  /** The first open's answers, null until they arrive; no member once it settled. */
  private primed: { answers: Primed | null; used: boolean } | null = null;

  constructor(
    private readonly bridge: Bridge,
    private readonly clock: Clock = REAL_CLOCK,
  ) {}

  /** Sets the bound from `show_view`'s `limits.maxRelaysInFlight`; anything else is 4 (R9). */
  setLimit(value: unknown): void {
    this.limit =
      typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= 16
        ? value
        : DEFAULT_RELAYS_IN_FLIGHT;
    this.pump();
  }

  /** The first open's reads wait for `answers`, which never rejects. */
  prime(answers: Promise<Primed>): void {
    const primed: { answers: Primed | null; used: boolean } = { answers: null, used: false };
    this.primed = primed;
    void answers.then((arrived) => {
      primed.answers = arrived;
      if (this.primed === primed) this.pump();
    });
  }

  /** Ends the first open: every read from now on is relayed. */
  unprime(): void {
    if (this.primed === null) return;
    this.primed = null;
    this.pump();
  }

  /** Whether the first open has not settled. */
  get opening(): boolean {
    return this.primed !== null;
  }

  /** Hands each waiting read its primed answer; false while the answers are awaited. */
  private takePrimed(): boolean {
    const primed = this.primed;
    if (primed === null) return true;
    if (primed.answers === null) return false;
    for (const waiting of [...this.queue]) {
      primed.used = true;
      const answer = primed.answers.get(waiting.key);
      if (answer === undefined) continue;
      primed.answers.delete(waiting.key);
      this.queue.splice(this.queue.indexOf(waiting), 1);
      if (waiting.aborted !== undefined) waiting.signal.removeEventListener('abort', waiting.aborted);
      waiting.resolve(answer);
    }
    return true;
  }

  /** The first open has settled once it has read and nothing it asked for is still out. */
  private settleOpen(): void {
    const primed = this.primed;
    if (primed === null || !primed.used || this.inFlight > 0 || this.queue.length > 0) return;
    // An answer's follow-up reads are asked for before the next task.
    this.clock.later(() => {
      if (this.primed === primed && this.inFlight === 0 && this.queue.length === 0) this.primed = null;
    }, 0);
  }

  /** Relays pending now (sent and not yet answered). */
  get sending(): number {
    return this.inFlight;
  }

  /** One `GET` or computation through the gate, as the core's answer. */
  relay(effect: HttpEffect, signal: AbortSignal): Promise<AnswerResult> {
    if (signal.aborted) return Promise.resolve({ failure: 'cancelled' });
    const key = requestKey(effect);
    const joined = this.pending.get(key);
    if (joined !== undefined) return cancellable(joined, signal);
    return new Promise((resolve) => {
      const waiting: Waiting = { effect, signal, key, resolve };
      waiting.aborted = () => {
        const at = this.queue.indexOf(waiting);
        if (at >= 0) this.queue.splice(at, 1);
        resolve({ failure: 'cancelled' });
      };
      signal.addEventListener('abort', waiting.aborted, { once: true });
      this.queue.push(waiting);
      this.pump();
    });
  }

  private pump(): void {
    if (!this.takePrimed()) return;
    this.send();
    this.settleOpen();
  }

  private send(): void {
    const now = this.clock.now();
    if (now < this.holdUntil) {
      if (!this.timer) {
        this.timer = true;
        this.clock.later(() => {
          this.timer = false;
          this.pump();
        }, this.holdUntil - now);
      }
      return;
    }
    while (this.inFlight < this.limit && this.queue.length > 0) {
      const next = this.queue.shift() as Waiting;
      if (next.aborted !== undefined) next.signal.removeEventListener('abort', next.aborted);
      if (next.signal.aborted) {
        next.resolve({ failure: 'cancelled' });
        continue;
      }
      // A GET that became equal to one sent meanwhile joins it.
      const joined = this.pending.get(next.key);
      if (joined !== undefined) {
        void cancellable(joined, next.signal).then(next.resolve);
        continue;
      }
      this.inFlight += 1;
      const sent = relay(this.bridge, next.effect, next.signal).then((relayed) => this.settled(next.key, relayed));
      this.pending.set(next.key, sent);
      void sent.then(next.resolve);
    }
  }

  private settled(key: string, { answer, busy }: Relayed): AnswerResult {
    this.inFlight -= 1;
    this.pending.delete(key);
    if (busy !== undefined) {
      this.refusals += 1;
      const hold = busy ?? Math.min(LONGEST_HOLD_MS, FIRST_HOLD_MS * 2 ** (this.refusals - 1));
      this.holdUntil = Math.max(this.holdUntil, this.clock.now() + Math.min(hold, LONGEST_HOLD_MS));
    } else if ((answer as { status?: unknown }).status !== undefined) {
      this.refusals = 0;
    }
    this.pump();
    return answer;
  }
}

/** `answer`, or `cancelled` as soon as `signal` aborts. */
function cancellable(answer: Promise<AnswerResult>, signal: AbortSignal): Promise<AnswerResult> {
  return new Promise((resolve) => {
    const aborted = () => resolve({ failure: 'cancelled' });
    signal.addEventListener('abort', aborted, { once: true });
    void answer.then((value) => {
      signal.removeEventListener('abort', aborted);
      resolve(value);
    });
  });
}

/** Opens `url` in the person's browser through the host, which may ask them first. */
function openLink(bridge: Bridge, url: string): void {
  bridge.request('ui/open-link', { url }).catch(() => {
    // The host may refuse or ask the user; the View has nothing more to do.
  });
}

/**
 * Kn-dev spec p8/10 R17: a `fetch` for `@kn/sdk`'s client, so the record page's own reads
 * (history, activity, reference labels) go through `view_request` too, as the caller. Only a `GET`
 * of the workspace's `/{slug}/api/…` is sent; anything else answers `403 VIEW_REQUEST_REFUSED`
 * here, and a relay failure is a network error.
 */
export function relayFetch(gate: RelayGate, slug: string): typeof fetch {
  return async (input, init) => {
    const request = new Request(input, init);
    const url = new URL(request.url);
    const prefix = `/${slug}/api/`;
    const json = (status: number, body: unknown, headers: Record<string, string> = {}) =>
      new Response(status === 204 || body === undefined ? null : JSON.stringify(body), {
        status,
        headers: { 'Content-Type': 'application/vnd.api+json', ...headers },
      });
    if (request.method !== 'GET' || !url.pathname.startsWith(prefix)) {
      return json(403, refusedWrite());
    }
    const effect = {
      method: 'GET',
      path: `/api/${url.pathname.slice(prefix.length)}`,
      query: [...url.searchParams.entries()],
    } as unknown as HttpEffect;
    const answer = (await gate.relay(effect, request.signal)) as unknown as {
      failure?: string;
      status?: number;
      headers?: Record<string, string>;
      body?: unknown;
    };
    if (answer.failure !== undefined || answer.status === undefined) {
      throw new TypeError('the view request did not arrive');
    }
    return json(answer.status, answer.body, answer.headers ?? {});
  };
}

/**
 * The View's host over `bridge` (already guarded), its frame and its links (R18). Its reads pass
 * `gate`, the View's one relay gate (kn-dev spec p8/21 R3); without one, a gate of its own.
 */
export function createViewHost(bridge: Bridge, ui: ViewUi, links?: ViewLinks, gate?: RelayGate): Host {
  const relays = gate ?? new RelayGate(bridge);
  return {
    async http(effect, signal) {
      if (effect.method !== 'GET' && !computes(effect)) {
        return { status: 403, headers: {}, body: refusedWrite() } as unknown as AnswerResult;
      }
      return relays.relay(effect, signal);
    },
    navigate(route, params) {
      // Kn-dev spec p8/10 R18: only an admin-written page's listed routes; a model-written view
      // has none, so the core emits no navigate (p2/46 R44).
      if (links === undefined || !links.openLinks) return;
      const url = workspaceUrl(links, route, params);
      if (url !== null) openLink(bridge, url);
    },
    inert(session, action) {
      ui.inert?.(session, action);
    },
    openExternal(url) {
      openLink(bridge, url);
    },
    toast: (severity, text) => ui.toast(severity, text),
    confirm: (prompt, signal) => ui.confirm(prompt, signal),
    realtimeSend() {
      // No socket: the View refreshes, it never watches (R12).
    },
    signedOut: () => ui.signedOut(),
    upload: () => Promise.resolve({ failure: 'network' }),
    pickFiles: () => Promise.resolve([]),
    saveFile: () => Promise.resolve({ failure: 'network' }),
    applyTheme: (resolved) => ui.applyTheme(resolved),
  };
}
