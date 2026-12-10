/**
 * The View's side of the MCP Apps channel (SEP-1865, 2026-01-26): JSON-RPC 2.0 over `postMessage`
 * to the host's window, the View's parent. Only messages whose source is that window are read. A
 * request the host sends (`ui/resource-teardown`, `ping`) is answered with `{}`; a notification
 * goes to its listener.
 */

/** A JSON-RPC error the host answered, or a request it did not answer in time. */
export class BridgeError extends Error {
  constructor(
    readonly code: number,
    message: string,
    /** The error's `data`, as the host sent it (kn-dev spec p8/21 R5 reads its `code`). */
    readonly data?: unknown,
  ) {
    super(message);
    this.name = 'BridgeError';
  }
}

/** The channel as the View's parts use it; tests give a fake. */
export interface Bridge {
  /** Sends a request; resolves its `result`, rejects with a `BridgeError` on its `error`. */
  request(method: string, params: unknown, signal?: AbortSignal): Promise<unknown>;
  notify(method: string, params: unknown): void;
  /** Hears the host's notification `method`; the returned function stops it. */
  on(method: string, listener: (params: unknown) => void): () => void;
}

/** What a window bridge needs of the page: the host's window and the page's message events. */
export interface BridgeWindow {
  readonly parent: { postMessage(message: unknown, targetOrigin: string): void };
  addEventListener(type: 'message', listener: (event: MessageEvent) => void): void;
}

interface Message {
  readonly jsonrpc?: unknown;
  readonly id?: unknown;
  readonly method?: unknown;
  readonly params?: unknown;
  readonly result?: unknown;
  readonly error?: { readonly code?: unknown; readonly message?: unknown; readonly data?: unknown };
}

/** How long a request waits for the host's answer. */
export const REQUEST_TIMEOUT_MS = 30_000;

/** The bridge over `postMessage` to `page.parent`. */
export function windowBridge(page: BridgeWindow, timeoutMs = REQUEST_TIMEOUT_MS): Bridge {
  let next = 1;
  const pending = new Map<number, { resolve(value: unknown): void; reject(error: Error): void }>();
  const listeners = new Map<string, Set<(params: unknown) => void>>();
  // The host's origin is not known to a sandboxed View; the target is the parent window itself.
  const post = (message: unknown) => page.parent.postMessage(message, '*');

  page.addEventListener('message', (event) => {
    if (event.source !== page.parent) return;
    const message = event.data as Message | null;
    if (message === null || typeof message !== 'object' || message.jsonrpc !== '2.0') return;
    if (message.method === undefined) {
      const waiting = typeof message.id === 'number' ? pending.get(message.id) : undefined;
      if (waiting === undefined) return;
      pending.delete(message.id as number);
      if (message.error !== undefined) {
        const code = typeof message.error.code === 'number' ? message.error.code : -32603;
        waiting.reject(new BridgeError(code, String(message.error.message ?? 'error'), message.error.data));
      } else {
        waiting.resolve(message.result);
      }
      return;
    }
    if (typeof message.method !== 'string') return;
    if (message.id !== undefined) {
      post({ jsonrpc: '2.0', id: message.id, result: {} });
      return;
    }
    for (const listener of listeners.get(message.method) ?? []) listener(message.params);
  });

  return {
    request(method, params, signal) {
      const id = next++;
      return new Promise((resolve, reject) => {
        const done = () => {
          clearTimeout(timer);
          signal?.removeEventListener('abort', aborted);
          pending.delete(id);
        };
        const aborted = () => {
          done();
          reject(new BridgeError(-32800, 'cancelled'));
        };
        const timer = setTimeout(() => {
          done();
          reject(new BridgeError(-32001, 'timeout'));
        }, timeoutMs);
        if (signal?.aborted === true) {
          aborted();
          return;
        }
        signal?.addEventListener('abort', aborted);
        pending.set(id, {
          resolve: (value) => {
            done();
            resolve(value);
          },
          reject: (error) => {
            done();
            reject(error);
          },
        });
        post({ jsonrpc: '2.0', id, method, params });
      });
    },
    notify(method, params) {
      post({ jsonrpc: '2.0', method, params });
    },
    on(method, listener) {
      let set = listeners.get(method);
      if (set === undefined) {
        set = new Set();
        listeners.set(method, set);
      }
      set.add(listener);
      return () => set.delete(listener);
    },
  };
}
