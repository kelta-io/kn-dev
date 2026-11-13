// Module route calls through the bridge (kn-dev spec p4/14 C15, Annex B; a security path). The
// frame names a method, a path relative to its module's route prefix, a query, three request
// headers and a body. The host checks the path's grammar before any request, builds the path itself
// with the ref's module id (never one the frame names) and sends it through `@kn/sdk`'s
// `moduleRoute`, which accepts only `/{slug}/modules/<moduleId>` and below, sends `Authorization`
// only there and has no `401` handling: a module's `401` reaches the frame as a status, and nothing
// is refreshed after an answer, resent or signed out. The reply carries the status, four answer
// headers and the body as an `ArrayBuffer`. A cancelled call gets no reply, and neither does its
// `cancel`.
import { ApiError, type ModuleRouteRequest, type ModuleRouteResponse } from '@kn/sdk';
import { BRIDGE_LIMITS, type BridgeErrorCode, CALL_ANSWER_HEADERS, type CallMethod } from '@kn/shell-api/isolated';

/** A `call` port message, already checked against `ui-bridge.v1` (`bridge.ts`). */
export interface CallRequest {
  readonly id: number;
  readonly method: CallMethod;
  readonly path: string;
  readonly query: readonly (readonly [string, string])[];
  readonly headers: Readonly<Record<string, string>>;
  readonly body?: string | ArrayBuffer;
}

export type CallReply =
  | {
      readonly ok: true;
      readonly result: {
        readonly status: number;
        readonly headers: Readonly<Record<string, string>>;
        readonly body: ArrayBuffer;
      };
    }
  | { readonly ok: false; readonly error: { readonly code: BridgeErrorCode; readonly detail: string } };

/** The one call the host needs of the API client. */
export interface ModuleRouteClient {
  moduleRoute(request: ModuleRouteRequest): Promise<ModuleRouteResponse>;
}

/** One RFC 3986 `pchar` segment. */
const SEGMENT = /^(?:[A-Za-z0-9\-._~!$&'()*+,;=:@]|%[0-9A-Fa-f]{2})+$/;
/** A percent-encoded `/`, `\` or `.`. */
const ENCODED_SEPARATOR = /%(?:2f|5c|2e)/i;

/**
 * Annex B's path grammar: one `/`, or `/`-led `pchar` segments, none `.` or `..`, no encoded `/`,
 * `\` or `.`, at most 1024 characters. So no empty segment, `?`, `#` or `\`.
 */
export function isModulePath(path: unknown): path is string {
  if (typeof path !== 'string' || path.length === 0 || path.length > BRIDGE_LIMITS.pathChars) {
    return false;
  }
  if (path === '/') {
    return true;
  }
  if (!path.startsWith('/')) {
    return false;
  }
  return path
    .slice(1)
    .split('/')
    .every(
      (segment) => SEGMENT.test(segment) && segment !== '.' && segment !== '..' && !ENCODED_SEPARATOR.test(segment),
    );
}

/** The path the host sends: `/{slug}/modules/{moduleId}` for `/`, else that prefix and `path`. */
export function modulePath(slug: string, moduleId: string, path: string): string {
  const prefix = `/${slug}/modules/${moduleId}`;
  return path === '/' ? prefix : `${prefix}${path}`;
}

/** The four answer headers the frame gets, lower case. */
export function answerHeaders(headers: Headers): Readonly<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const name of CALL_ANSWER_HEADERS) {
    const value = headers.get(name);
    if (value !== null && value.length <= 1024) {
      out[name] = value;
    }
  }
  return out;
}

const failure = (code: BridgeErrorCode, detail: string): CallReply => ({ ok: false, error: { code, detail } });

/** An `ApiError` of `moduleRoute` as the frame's reply code. */
function replyOf(error: unknown): CallReply {
  if (error instanceof ApiError) {
    switch (error.kind) {
      case 'session-ended':
        return failure('SESSION_ENDED', 'There is no session to call with');
      case 'too-large':
        return failure('BRIDGE_TOO_LARGE', 'The answer body is over the limit');
      case 'unsupported':
        return failure('BRIDGE_UNSUPPORTED', 'A stream answer is not supported');
      case 'refused':
        return failure('BRIDGE_NOT_ALLOWED', "The path is outside the module's routes");
      default:
        return failure('NETWORK', 'The call failed');
    }
  }
  return failure('NETWORK', 'The call failed');
}

export interface CallRunner {
  /** Starts a call; `reply` runs once, unless the call is cancelled or the runner closed. */
  start(request: CallRequest, reply: (answer: CallReply) => void): void;
  /** Aborts the open call `id`; neither it nor the cancel gets a reply. Another id is ignored. */
  cancel(id: number): void;
  /** Whether `id` is an open call. */
  open(id: number): boolean;
  /** Aborts every open call, with no reply. */
  close(): void;
}

export function createCallRunner(client: ModuleRouteClient, slug: string, moduleId: string): CallRunner {
  const calls = new Map<number, AbortController>();
  let closed = false;
  return {
    start(request, reply) {
      if (closed) {
        return;
      }
      if (!isModulePath(request.path)) {
        reply(failure('BRIDGE_NOT_ALLOWED', "The path is outside the module's routes"));
        return;
      }
      if (calls.size >= BRIDGE_LIMITS.callsInFlight) {
        reply(failure('BRIDGE_BUSY', 'Too many calls are in flight'));
        return;
      }
      const controller = new AbortController();
      calls.set(request.id, controller);
      const settle = (answer: CallReply): void => {
        // A cancelled call, or one of a closed bridge, gets no reply.
        if (calls.get(request.id) !== controller || controller.signal.aborted) {
          return;
        }
        calls.delete(request.id);
        reply(answer);
      };
      client
        .moduleRoute({
          method: request.method,
          path: modulePath(slug, moduleId, request.path),
          query: request.query,
          headers: request.headers,
          ...(request.body === undefined ? {} : { body: request.body }),
          signal: controller.signal,
          maxBodyBytes: BRIDGE_LIMITS.answerBodyBytes,
        })
        .then(
          (answer) =>
            settle({
              ok: true,
              result: { status: answer.status, headers: answerHeaders(answer.headers), body: answer.body },
            }),
          (error: unknown) => settle(replyOf(error)),
        );
    },
    cancel(id) {
      const controller = calls.get(id);
      if (controller !== undefined) {
        calls.delete(id);
        controller.abort();
      }
    },
    open: (id) => calls.has(id),
    close() {
      closed = true;
      for (const controller of calls.values()) {
        controller.abort();
      }
      calls.clear();
    },
  };
}
