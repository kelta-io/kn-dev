/**
 * The View's `Host` (kn-dev spec p8/08 R11; a security path): which of the core's effects reaches
 * which host capability. Every member of `@kn/ui-core`'s `Host` is here or deliberately absent:
 *
 * - `http` is `tools/call view_request` (R13), `GET` only. A non-`GET` effect is answered here
 *   with `403 VIEW_REQUEST_REFUSED` (`write-tier`) and never sent.
 * - `openExternal` is `ui/open-link` with the URL the core and `execute` already checked.
 * - `navigate` and `realtimeSend` do nothing: no routes (R10), no socket (R12).
 * - `upload`, `pickFiles` and `saveFile` answer no file and `network`, so `execute` never falls
 *   back to its own `fetch` upload.
 * - `renderInk`, `scan`, `locate`, `recordAction`, `focus` and `inert` are absent: their blocks
 *   are excluded (R9) and the context offers no capability.
 *
 * The View sends no `ui/message`, no `ui/update-model-context` and no `tools/call` of another
 * tool: `guardBridge` refuses them, so no record data reaches the model's context through it.
 */
import type { AnswerResult, Host, HttpEffect } from '@kn/ui-core';
import type { Bridge } from './bridge.ts';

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

/** The View's host over `bridge` (already guarded) and its frame. */
export function createViewHost(bridge: Bridge, ui: ViewUi): Host {
  return {
    async http(effect, signal) {
      if (effect.method !== 'GET') {
        return { status: 403, headers: {}, body: refusedWrite() } as unknown as AnswerResult;
      }
      let result: unknown;
      try {
        result = await bridge.request('tools/call', { name: RELAY_TOOL, arguments: relayArguments(effect) }, signal);
      } catch {
        return { failure: signal.aborted ? 'cancelled' : 'network' };
      }
      const { isError, structuredContent } = (result ?? {}) as { isError?: unknown; structuredContent?: unknown };
      return isError === true ? toolErrorAnswer(structuredContent) : relayAnswer(structuredContent);
    },
    navigate() {
      // The manifest has no routes, so the core emits no navigate (p2/46 R44).
    },
    openExternal(url) {
      bridge.request('ui/open-link', { url }).catch(() => {
        // The host may refuse or ask the user; the View has nothing more to do.
      });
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
