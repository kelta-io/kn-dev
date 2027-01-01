/**
 * One HTTP exchange with a deadline and no redirect (spec p5/19 C18, C26). Security path: every
 * request the CLI sends goes through here, and no redirect is followed, so a token or a download
 * never moves to another URL.
 */
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';

export const DEFAULT_TIMEOUT_MS = 30_000;
/** The most a download may take, however steadily it arrives. */
export const DOWNLOAD_TIMEOUT_MS = 600_000;

/** The request was sent and its answer did not arrive (timeout, dropped connection). */
export class LostAnswer extends Error {
  override readonly name = 'LostAnswer';
}

export interface Exchange {
  status: number;
  headers: Headers;
  body: Uint8Array;
  text(): string;
}

export interface SendOptions {
  method: string;
  headers?: Record<string, string>;
  body?: string;
  timeoutMs?: number;
  /** Aborts the exchange early (a cancelled MCP request, kn-dev spec p5/22 C9): a `LostAnswer`. */
  signal?: AbortSignal;
}

function refuseRedirect(url: URL | string, status: number): void {
  if (status < 300 || status >= 400) return;
  throw new CliError(
    'REDIRECT_REFUSED',
    `${new URL(url.toString()).origin} answered a redirect (${status}); redirects are not followed`,
  );
}

/**
 * Sends one request and reads the whole answer before the deadline. A `3xx` is refused
 * (`REDIRECT_REFUSED`); a failure before or while reading is `LostAnswer`.
 */
export async function exchange(rt: Pick<Runtime, 'fetch'>, url: URL | string, options: SendOptions): Promise<Exchange> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), options.timeoutMs ?? DEFAULT_TIMEOUT_MS);
  const onAbort = (): void => controller.abort();
  if (options.signal?.aborted === true) controller.abort();
  options.signal?.addEventListener('abort', onAbort, { once: true });
  try {
    let response: Response;
    let body: Uint8Array;
    try {
      response = await rt.fetch(url.toString(), {
        method: options.method,
        headers: options.headers ?? {},
        ...(options.body === undefined ? {} : { body: options.body }),
        redirect: 'manual',
        signal: controller.signal,
      });
      body = new Uint8Array(await response.arrayBuffer());
    } catch (error) {
      throw new LostAnswer(error instanceof Error ? error.message : String(error));
    }
    refuseRedirect(url, response.status);
    const decoded = (): string => new TextDecoder().decode(body);
    return { status: response.status, headers: response.headers, body, text: decoded };
  } finally {
    clearTimeout(timer);
    options.signal?.removeEventListener('abort', onAbort);
  }
}

/**
 * Sends one request and hands a `2xx` body to `write` as it arrives, so a file is never held whole
 * (kn-dev spec p11/07 R21); the returned body is then empty. Any other answer is read whole, as
 * `exchange` does, and `write` is not called. `timeoutMs` bounds the wait for the answer and for
 * each next piece, `DOWNLOAD_TIMEOUT_MS` the whole. What `write` throws is thrown as it is.
 */
export async function download(
  rt: Pick<Runtime, 'fetch'>,
  url: URL | string,
  options: SendOptions,
  write: (chunk: Uint8Array) => void,
): Promise<Exchange> {
  const controller = new AbortController();
  // A body that has started to arrive need not notice the abort: every wait races it.
  const aborted = new Promise<never>((_, reject) => {
    controller.signal.addEventListener('abort', () => reject(controller.signal.reason), { once: true });
  });
  aborted.catch(() => {});
  const stop = (why: string) => (): void => controller.abort(new LostAnswer(why));
  const onAbort = stop('the download was stopped');
  const idleMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  const whole = setTimeout(stop('the download took too long'), DOWNLOAD_TIMEOUT_MS);
  const next = async <T>(wait: Promise<T>): Promise<T> => {
    const idle = setTimeout(stop('the answer stopped arriving'), idleMs);
    try {
      return await Promise.race([wait, aborted]);
    } catch (error) {
      if (error instanceof LostAnswer) throw error;
      throw new LostAnswer(error instanceof Error ? error.message : String(error));
    } finally {
      clearTimeout(idle);
    }
  };
  if (options.signal?.aborted === true) onAbort();
  options.signal?.addEventListener('abort', onAbort, { once: true });
  let reader: ReadableStreamDefaultReader<Uint8Array> | undefined;
  let done = false;
  try {
    const response = await next(
      rt.fetch(url.toString(), {
        method: options.method,
        headers: options.headers ?? {},
        ...(options.body === undefined ? {} : { body: options.body }),
        redirect: 'manual',
        signal: controller.signal,
      }),
    );
    refuseRedirect(url, response.status);
    let body: Uint8Array = new Uint8Array();
    if (!response.ok) body = new Uint8Array(await next(response.arrayBuffer()));
    else {
      reader = response.body?.getReader();
      while (reader !== undefined) {
        const piece = await next(reader.read());
        if (piece.done) break;
        write(piece.value);
      }
    }
    done = true;
    return { status: response.status, headers: response.headers, body, text: () => new TextDecoder().decode(body) };
  } finally {
    clearTimeout(whole);
    options.signal?.removeEventListener('abort', onAbort);
    if (!done) {
      // The connection is closed, not read to its end.
      reader?.cancel().catch(() => {});
      controller.abort();
    }
  }
}

/** `send`, with a lost answer reported as `NETWORK_ERROR`. */
export async function reported(url: URL | string, send: () => Promise<Exchange>): Promise<Exchange> {
  try {
    return await send();
  } catch (error) {
    if (error instanceof LostAnswer) {
      throw new CliError('NETWORK_ERROR', `${new URL(url.toString()).origin}: ${error.message}`);
    }
    throw error;
  }
}

/** `exchange`, with a lost answer reported as `NETWORK_ERROR`. */
export async function request(rt: Pick<Runtime, 'fetch'>, url: URL | string, options: SendOptions): Promise<Exchange> {
  return reported(url, () => exchange(rt, url, options));
}

/** Parses an answer as JSON, or fails `INVALID_RESPONSE`. */
export function jsonOf(answer: Exchange, what: string): unknown {
  try {
    return JSON.parse(answer.text());
  } catch {
    throw new CliError('INVALID_RESPONSE', `${what} is not JSON`);
  }
}
