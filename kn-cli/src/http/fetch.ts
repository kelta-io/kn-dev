/**
 * One HTTP exchange with a deadline and no redirect (spec p5/19 C18, C26). Security path: every
 * request the CLI sends goes through here, and no redirect is followed, so a token or a download
 * never moves to another URL.
 */
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';

export const DEFAULT_TIMEOUT_MS = 30_000;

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
    if (response.status >= 300 && response.status < 400) {
      throw new CliError(
        'REDIRECT_REFUSED',
        `${new URL(url.toString()).origin} answered a redirect (${response.status}); redirects are not followed`,
      );
    }
    const decoded = (): string => new TextDecoder().decode(body);
    return { status: response.status, headers: response.headers, body, text: decoded };
  } finally {
    clearTimeout(timer);
    options.signal?.removeEventListener('abort', onAbort);
  }
}

/** `exchange`, with a lost answer reported as `NETWORK_ERROR`. */
export async function request(rt: Pick<Runtime, 'fetch'>, url: URL | string, options: SendOptions): Promise<Exchange> {
  try {
    return await exchange(rt, url, options);
  } catch (error) {
    if (error instanceof LostAnswer) {
      throw new CliError('NETWORK_ERROR', `${new URL(url.toString()).origin}: ${error.message}`);
    }
    throw error;
  }
}

/** Parses an answer as JSON, or fails `INVALID_RESPONSE`. */
export function jsonOf(answer: Exchange, what: string): unknown {
  try {
    return JSON.parse(answer.text());
  } catch {
    throw new CliError('INVALID_RESPONSE', `${what} is not JSON`);
  }
}
