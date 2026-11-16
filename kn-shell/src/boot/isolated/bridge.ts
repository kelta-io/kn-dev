// The bridge's host side (kn-dev spec p4/14 C13, C14, C16, Annex B; a security path). One bridge
// per frame element:
//
// - Handshake. From the element's insertion the host listens for window messages. It takes a
//   `hello` only when `event.source` is the element's `contentWindow`, `event.origin` is `"null"`,
//   the element has seen fewer than two `load` events, no port was posted yet, and the data is
//   exactly `{kn: "bridge", type: "hello", protocol: 1}`. It then posts `connect` with one
//   `MessageChannel` port to that window (target origin `"*"`, the only one an opaque document
//   accepts), sends `init` on the other, and stops reading window messages. A `hello` with another
//   protocol version, no `hello` by the handshake timeout (from the first `load`, when no `hello`
//   came yet), or a second `load` (a second document, with or without the port) ends the bridge.
//   The first document's own `load` may come after its `hello`, so it never ends the bridge.
// - Port messages. Each must be a plain structured-clone object of `ui-bridge.v1`'s frame messages,
//   within the limits; an invalid one with an `id` gets `BRIDGE_INVALID`, one without is dropped, and
//   either is counted once in the console without its content.
// - What the bridge offers: `init`, `props`, `context` to the frame; `resize` (clamped, rate
//   limited), `emit` (declared events only, rate limited), `navigate` (the module's own routes, with
//   the person's activation), `call` (`calls.ts`) and `cancel` from it. Nothing else: no message
//   carries a token, a cookie, the person's or the tenant's id, a setting or a URL of the page (C16).
import {
  BRIDGE_LIMITS,
  BRIDGE_PROTOCOL,
  type BridgeErrorCode,
  type BridgeTheme,
  CALL_METHODS,
  CALL_REQUEST_HEADERS,
  type Direction,
} from '@kn/shell-api/isolated';
import type { Messages } from '@kn/ui';
import type { CallReply, CallRequest, CallRunner } from './calls.ts';

/** Request ids are integers 1–2147483647. */
const MAX_REQUEST_ID = 2_147_483_647;
const ROUTE_NAME = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const EVENT_NAME = /^[a-z][a-zA-Z0-9]*$/;
const PARAM_NAME = /^[A-Za-z][A-Za-z0-9_]*$/;

/** What the frame gets in `init` and `context` besides its key and props. */
export interface BridgeContext {
  readonly theme: BridgeTheme;
  readonly locale: string;
  readonly direction: Direction;
  readonly messages: Messages;
}

/** The frame messages of `ui-bridge.v1`, checked. */
export type FrameMessage =
  | { readonly type: 'resize'; readonly height: number }
  | { readonly type: 'emit'; readonly event: string; readonly payload: unknown }
  | {
      readonly type: 'navigate';
      readonly id: number;
      readonly route: string;
      readonly params: Readonly<Record<string, string>>;
    }
  | ({ readonly type: 'call' } & CallRequest)
  | { readonly type: 'cancel'; readonly id: number };

const isPlainObject = (value: unknown): value is Readonly<Record<string, unknown>> => {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    return false;
  }
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
};

/** An `ArrayBuffer` of any realm: a structured clone arrives in the receiver's. */
export const isArrayBuffer = (value: unknown): value is ArrayBuffer =>
  value instanceof ArrayBuffer || Object.prototype.toString.call(value) === '[object ArrayBuffer]';

export const isRequestId = (value: unknown): value is number =>
  typeof value === 'number' && Number.isInteger(value) && value >= 1 && value <= MAX_REQUEST_ID;

/** The own keys are `required`, plus any of `optional`, and nothing else. */
function hasKeys(
  value: Readonly<Record<string, unknown>>,
  required: readonly string[],
  optional: readonly string[] = [],
) {
  const own = Object.keys(value);
  return (
    required.every((key) => Object.hasOwn(value, key)) &&
    own.every((key) => required.includes(key) || optional.includes(key))
  );
}

const encoder = new TextEncoder();
const bytes = (text: string): number => encoder.encode(text).byteLength;

/** A JSON value (what `emit.payload` may be): plain objects, arrays, strings, finite numbers, booleans, null. */
function isJson(value: unknown, depth = 0): boolean {
  if (depth > 64) {
    return false;
  }
  if (value === null || typeof value === 'string' || typeof value === 'boolean') {
    return true;
  }
  if (typeof value === 'number') {
    return Number.isFinite(value);
  }
  if (Array.isArray(value)) {
    return value.every((item) => isJson(item, depth + 1));
  }
  return isPlainObject(value) && Object.values(value).every((item) => isJson(item, depth + 1));
}

/** A port message as JSON, its `body` excluded, in bytes; null when it is not JSON. */
function messageBytes(value: Readonly<Record<string, unknown>>): number | null {
  const { body: _body, ...rest } = value;
  if (!isJson(rest)) {
    return null;
  }
  return bytes(JSON.stringify(rest));
}

function isCall(value: Readonly<Record<string, unknown>>): boolean {
  const { method, path, query, headers, body } = value;
  if (
    !hasKeys(value, ['type', 'id', 'method', 'path', 'query', 'headers'], ['body']) ||
    !isRequestId(value.id) ||
    !(CALL_METHODS as readonly unknown[]).includes(method) ||
    typeof path !== 'string' ||
    path.length < 1 ||
    path.length > BRIDGE_LIMITS.pathChars
  ) {
    return false;
  }
  if (
    !Array.isArray(query) ||
    query.length > BRIDGE_LIMITS.queryPairs ||
    !query.every(
      (pair: unknown) =>
        Array.isArray(pair) && pair.length === 2 && typeof pair[0] === 'string' && typeof pair[1] === 'string',
    ) ||
    (query as readonly (readonly [string, string])[]).reduce(
      (sum, [name, item]) => sum + bytes(name) + bytes(item),
      0,
    ) > BRIDGE_LIMITS.queryBytes
  ) {
    return false;
  }
  if (
    !isPlainObject(headers) ||
    !Object.entries(headers).every(
      ([name, item]) =>
        (CALL_REQUEST_HEADERS as readonly string[]).includes(name) && typeof item === 'string' && item.length <= 1024,
    )
  ) {
    return false;
  }
  if (Object.hasOwn(value, 'body')) {
    if (method === 'GET' || method === 'HEAD') {
      return false;
    }
    const size = typeof body === 'string' ? bytes(body) : isArrayBuffer(body) ? body.byteLength : null;
    if (size === null || size > BRIDGE_LIMITS.callBodyBytes) {
      return false;
    }
  }
  return true;
}

function isNavigate(value: Readonly<Record<string, unknown>>): boolean {
  const { route, params } = value;
  return (
    hasKeys(value, ['type', 'id', 'route', 'params']) &&
    isRequestId(value.id) &&
    typeof route === 'string' &&
    route.length <= 100 &&
    ROUTE_NAME.test(route) &&
    isPlainObject(params) &&
    Object.keys(params).length <= BRIDGE_LIMITS.navigateParams &&
    Object.entries(params).every(
      ([name, item]) =>
        name.length <= 100 &&
        PARAM_NAME.test(name) &&
        typeof item === 'string' &&
        item.length <= BRIDGE_LIMITS.navigateParamChars,
    )
  );
}

/**
 * A frame message of `ui-bridge.v1` within the limits, or null. An unknown `type` is null: a
 * capability exists only when a message for it does (C16).
 */
export function frameMessage(value: unknown): FrameMessage | null {
  if (!isPlainObject(value) || typeof value.type !== 'string') {
    return null;
  }
  const size = messageBytes(value);
  if (size === null || size > BRIDGE_LIMITS.messageBytes) {
    return null;
  }
  switch (value.type) {
    case 'resize':
      return hasKeys(value, ['type', 'height']) && typeof value.height === 'number' && Number.isInteger(value.height)
        ? (value as unknown as FrameMessage)
        : null;
    case 'emit':
      return hasKeys(value, ['type', 'event', 'payload']) &&
        typeof value.event === 'string' &&
        value.event.length <= 100 &&
        EVENT_NAME.test(value.event) &&
        bytes(JSON.stringify(value.payload)) <= BRIDGE_LIMITS.emitPayloadBytes
        ? (value as unknown as FrameMessage)
        : null;
    case 'navigate':
      return isNavigate(value) ? (value as unknown as FrameMessage) : null;
    case 'call':
      return isCall(value) ? (value as unknown as FrameMessage) : null;
    case 'cancel':
      return hasKeys(value, ['type', 'id']) && isRequestId(value.id) ? (value as unknown as FrameMessage) : null;
    default:
      return null;
  }
}

/** Exactly `{kn: "bridge", type: "hello", protocol}`: `protocol` is the version it names, or null. */
function helloProtocol(value: unknown): number | null {
  if (
    !isPlainObject(value) ||
    !hasKeys(value, ['kn', 'type', 'protocol']) ||
    value.kn !== 'bridge' ||
    value.type !== 'hello' ||
    typeof value.protocol !== 'number'
  ) {
    return null;
  }
  return value.protocol;
}

/** A sliding one-second window: `take()` is false past `perSecond`. */
function rate(perSecond: number, now: () => number): { take(): boolean } {
  const times: number[] = [];
  return {
    take() {
      const at = now();
      while (times.length > 0 && at - (times[0] ?? 0) >= 1000) {
        times.shift();
      }
      if (times.length >= perSecond) {
        return false;
      }
      times.push(at);
      return true;
    },
  };
}

/** The port the host keeps (`MessageChannel.port1`), as far as the bridge uses it. */
export interface HostPort {
  postMessage(message: unknown): void;
  onmessage: ((event: MessageEvent) => void) | null;
  close(): void;
}

export interface BridgeDeps {
  readonly window: Window;
  readonly document: Document;
  readonly createChannel: () => { readonly port1: HostPort; readonly port2: Transferable };
  readonly now: () => number;
  readonly setTimeout: (run: () => void, ms: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
  /** Counts a dropped or invalid message, once per kind per bridge, without its content. */
  readonly log: (message: string) => void;
}

export const browserBridgeDeps = (): BridgeDeps => ({
  window,
  document,
  createChannel: () => new MessageChannel(),
  now: () => performance.now(),
  setTimeout: (run, ms) => globalThis.setTimeout(run, ms),
  clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
  log: (message) => console.warn(message),
});

/** What the bridge asks of its node. */
export interface BridgeHandlers {
  readonly resize: (height: number) => void;
  /** A declared event, with its payload, for the node's `on` handler. */
  readonly emit: (event: string, payload: unknown) => void;
  /** Whether the tenant's route table has `route`. */
  readonly routeExists: (route: string) => boolean;
  readonly navigate: (route: string, params: Readonly<Record<string, string>>) => void;
  /** The bridge ended: the frame must go (`unavailable`, with Retry). */
  readonly ended: (reason: 'timeout' | 'reloaded' | 'protocol') => void;
}

export interface BridgeOptions {
  readonly frame: HTMLIFrameElement;
  readonly moduleId: string;
  readonly key: string;
  readonly testId: string;
  /** The events the component's contract declares. */
  readonly events: readonly string[];
  readonly props: () => Readonly<Record<string, unknown>>;
  readonly context: () => BridgeContext;
  readonly calls: CallRunner;
  readonly handlers: BridgeHandlers;
}

export interface HostBridge {
  /** The node's props changed: `props`, once connected. */
  props(props: Readonly<Record<string, unknown>>): void;
  /** The theme, locale or messages changed: `context`, once connected. */
  context(context: BridgeContext): void;
  /** Closes the port, aborts every call and stops listening. */
  close(): void;
}

/** Opens the host side of one frame element's bridge; call it right after the element is inserted. */
export function openBridge(options: BridgeOptions, deps: BridgeDeps): HostBridge {
  const { frame, handlers } = options;
  let loads = 0;
  let port: HostPort | null = null;
  let closed = false;
  let timer: unknown = null;
  let navigatedThisFocus = false;
  const resizes = rate(BRIDGE_LIMITS.resizePerSecond, deps.now);
  const emits = rate(BRIDGE_LIMITS.emitPerSecond, deps.now);
  const counted = new Set<string>();
  const count = (what: string): void => {
    if (!counted.has(what)) {
      counted.add(what);
      deps.log(`kn-shell: an isolated frame's bridge ${what}`);
    }
  };

  const post = (message: unknown): void => {
    if (!closed) {
      port?.postMessage(message);
    }
  };
  const reply = (id: number, answer: CallReply | { readonly ok: true; readonly result: Record<string, never> }) =>
    post({ type: 'reply', id, ...answer });
  const refuse = (id: number, code: BridgeErrorCode, detail: string) =>
    post({ type: 'reply', id, ok: false, error: { code, detail } });

  const end = (reason: 'timeout' | 'reloaded' | 'protocol'): void => {
    if (!closed) {
      close();
      handlers.ended(reason);
    }
  };

  const onPortMessage = (event: MessageEvent): void => {
    const data: unknown = event.data;
    const message = frameMessage(data);
    if (message === null) {
      const id = isPlainObject(data) ? data.id : undefined;
      count('sent an invalid message');
      if (isRequestId(id)) {
        refuse(id, 'BRIDGE_INVALID', 'The message is not a ui-bridge.v1 frame message');
      }
      return;
    }
    switch (message.type) {
      case 'resize':
        if (resizes.take()) {
          handlers.resize(Math.min(Math.max(message.height, 0), BRIDGE_LIMITS.maxHeight));
        } else {
          count('dropped a resize past the rate');
        }
        return;
      case 'emit':
        if (!options.events.includes(message.event)) {
          count('emitted an event its contract does not declare');
        } else if (emits.take()) {
          handlers.emit(message.event, message.payload);
        } else {
          count('dropped an emit past the rate');
        }
        return;
      case 'navigate':
        navigate(message.id, message.route, message.params);
        return;
      case 'call':
        if (options.calls.open(message.id)) {
          refuse(message.id, 'BRIDGE_INVALID', 'The id names an open request');
          return;
        }
        options.calls.start(message, (answer) => reply(message.id, answer));
        return;
      case 'cancel':
        options.calls.cancel(message.id);
        return;
    }
  };

  const navigate = (id: number, route: string, params: Readonly<Record<string, string>>): void => {
    if (!route.startsWith(`${options.moduleId}.`)) {
      refuse(id, 'BRIDGE_NOT_ALLOWED', "The route is not one of the module's own");
      return;
    }
    if (!handlers.routeExists(route)) {
      refuse(id, 'ROUTE_UNKNOWN', 'No route has that name');
      return;
    }
    if (deps.document.activeElement !== frame) {
      navigatedThisFocus = false;
      refuse(id, 'BRIDGE_NOT_ALLOWED', 'A navigation needs the person to be in the frame');
      return;
    }
    if (navigatedThisFocus) {
      refuse(id, 'BRIDGE_NOT_ALLOWED', 'One navigation per focus of the frame');
      return;
    }
    navigatedThisFocus = true;
    reply(id, { ok: true, result: {} });
    handlers.navigate(route, params);
  };

  const connect = (): void => {
    const target = frame.contentWindow;
    if (target === null) {
      return;
    }
    const channel = deps.createChannel();
    port = channel.port1;
    port.onmessage = onPortMessage;
    deps.window.removeEventListener('message', onWindowMessage);
    if (timer !== null) {
      deps.clearTimeout(timer);
      timer = null;
    }
    target.postMessage({ kn: 'bridge', type: 'connect', protocol: BRIDGE_PROTOCOL }, '*', [channel.port2]);
    const context = options.context();
    post({
      type: 'init',
      key: options.key,
      testId: options.testId,
      props: options.props(),
      theme: context.theme,
      locale: context.locale,
      direction: context.direction,
      messages: context.messages,
    });
  };

  const onWindowMessage = (event: MessageEvent): void => {
    if (port !== null || closed || loads >= 2) {
      return;
    }
    if (event.source === null || event.source !== frame.contentWindow || event.origin !== 'null') {
      return;
    }
    const protocol = helloProtocol(event.data);
    if (protocol === null) {
      return;
    }
    if (protocol !== BRIDGE_PROTOCOL) {
      end('protocol');
      return;
    }
    connect();
  };

  const onLoad = (): void => {
    loads += 1;
    if (loads >= 2) {
      // A second document: the frame navigated itself or reloaded, and never gets this port; or
      // the first document never said hello.
      end(port !== null ? 'reloaded' : 'timeout');
    } else if (port === null && timer === null) {
      timer = deps.setTimeout(() => end('timeout'), BRIDGE_LIMITS.handshakeTimeoutMs);
    }
  };
  const onFocus = (): void => {
    navigatedThisFocus = false;
  };

  function close(): void {
    if (closed) {
      return;
    }
    closed = true;
    deps.window.removeEventListener('message', onWindowMessage);
    frame.removeEventListener('load', onLoad);
    frame.removeEventListener('focus', onFocus);
    frame.removeEventListener('blur', onFocus);
    if (timer !== null) {
      deps.clearTimeout(timer);
    }
    options.calls.close();
    if (port !== null) {
      port.onmessage = null;
      port.close();
    }
  }

  deps.window.addEventListener('message', onWindowMessage);
  frame.addEventListener('load', onLoad);
  frame.addEventListener('focus', onFocus);
  frame.addEventListener('blur', onFocus);

  return {
    props(props) {
      post({ type: 'props', props });
    },
    context(context) {
      post({ type: 'context', ...context });
    },
    close,
  };
}
