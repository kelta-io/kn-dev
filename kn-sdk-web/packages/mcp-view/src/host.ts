/**
 * The View's `Host` (kn-dev spec p8/08 R11; a security path): which of the core's effects reaches
 * which host capability. Every member of `@kn/ui-core`'s `Host` is here or deliberately absent:
 *
 * - `http` is `tools/call view_request` (R13), `GET` only. A non-`GET` effect is answered here
 *   with `403 VIEW_REQUEST_REFUSED` (`write-tier`) and never sent.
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
 * The View sends no `ui/message`, no `ui/update-model-context` and no `tools/call` of another
 * tool: `guardBridge` refuses them, so no record data reaches the model's context through it.
 */
import type { AnswerResult, Host, HttpEffect } from '@kn/ui-core';
import type { Bridge } from './bridge.ts';
import type { ViewRoute } from './manifest.ts';

/** The one tool the View calls. */
export const RELAY_TOOL = 'view_request';

/** The requests the View sends to the host. */
export const VIEW_REQUESTS: readonly string[] = ['ui/initialize', 'tools/call', 'ui/open-link'];
/** The notifications the View sends to the host. */
export const VIEW_NOTIFICATIONS: readonly string[] = ['ui/notifications/initialized', 'ui/notifications/size-changed'];

/**
 * The bridge the View's parts get: a request other than `VIEW_REQUESTS`, a `tools/call` of a tool
 * other than `view_request`, or a notification other than `VIEW_NOTIFICATIONS` is never sent.
 */
export function guardBridge(bridge: Bridge): Bridge {
  return {
    request(method, params, signal) {
      const tool = (params as { name?: unknown } | null)?.name;
      if (!VIEW_REQUESTS.includes(method) || (method === 'tools/call' && tool !== RELAY_TOOL)) {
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
  return {
    method: 'GET',
    path: effect.path,
    ...(query.length === 0 ? {} : { query: query.map(([name, value]) => [name, value]) }),
  };
}

/** One `GET` through `view_request`, as the core's answer. */
async function relay(bridge: Bridge, effect: HttpEffect, signal: AbortSignal): Promise<AnswerResult> {
  let result: unknown;
  try {
    result = await bridge.request('tools/call', { name: RELAY_TOOL, arguments: relayArguments(effect) }, signal);
  } catch {
    return { failure: signal.aborted ? 'cancelled' : 'network' };
  }
  const { isError, structuredContent } = (result ?? {}) as { isError?: unknown; structuredContent?: unknown };
  return isError === true ? toolErrorAnswer(structuredContent) : relayAnswer(structuredContent);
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
export function relayFetch(bridge: Bridge, slug: string): typeof fetch {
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
    const answer = (await relay(bridge, effect, request.signal)) as unknown as {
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

/** The View's host over `bridge` (already guarded), its frame and its links (R18). */
export function createViewHost(bridge: Bridge, ui: ViewUi, links?: ViewLinks): Host {
  return {
    async http(effect, signal) {
      if (effect.method !== 'GET') {
        return { status: 403, headers: {}, body: refusedWrite() } as unknown as AnswerResult;
      }
      return relay(bridge, effect, signal);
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
