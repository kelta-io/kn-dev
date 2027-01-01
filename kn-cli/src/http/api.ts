/**
 * Requests to the tenant's API with the connection's credential (spec p5/19 C1, C18). Security
 * path: the only code that attaches `Authorization`.
 *
 * - The URL is `<origin>/<slug><path>` for a path under `/api/` (`@kn/sdk`'s `apiUrl`, spec p2/10):
 *   the token never reaches the shell's pages, the realtime socket or another origin.
 * - No redirect is followed (`fetch.ts`).
 * - A `401` refreshes once and resends once (spec p2/10 R3).
 */
import { apiUrl } from '@kn/sdk';

import type { Connection } from '../auth/session.ts';
import { ApiFailure, CliError, errorObjectsOf } from '../errors.ts';
import type { Runtime } from '../runtime.ts';
import { download, type Exchange, reported, request, type SendOptions } from './fetch.ts';
import type { Verbose } from './verbose.ts';

export const JSON_API = 'application/vnd.api+json';

export interface ApiRequest {
  method: string;
  /** Under `/api/`, already checked by the caller; no query. */
  path: string;
  /** The raw query, without `?`, or empty. */
  query?: string;
  headers?: Record<string, string>;
  body?: string;
}

export function urlOf(connection: Connection, path: string, query = ''): URL {
  let url: URL;
  try {
    url = apiUrl({ origin: connection.base.origin, slug: connection.base.slug }, path as `/api/${string}`);
  } catch (error) {
    throw new CliError('INVALID_ARGUMENTS', error instanceof Error ? error.message : String(error));
  }
  if (query !== '') url.search = `?${query}`;
  return url;
}

/** Sends `req` with the connection's token through `send`; a `401` refreshes once and resends once. */
async function authorized(
  connection: Connection,
  log: Verbose,
  req: ApiRequest,
  send: (url: URL, options: SendOptions) => Promise<Exchange>,
): Promise<Exchange> {
  const url = urlOf(connection, req.path, req.query);
  const once = async (): Promise<Exchange> => {
    const headers: Record<string, string> = { Accept: JSON_API, ...(req.headers ?? {}) };
    if (req.body !== undefined && !Object.keys(headers).some((name) => name.toLowerCase() === 'content-type')) {
      headers['Content-Type'] = JSON_API;
    }
    headers.Authorization = `Bearer ${await connection.token()}`;
    log.request(req.method, url.toString(), headers);
    const answer = await send(url, {
      method: req.method,
      headers,
      ...(req.body === undefined ? {} : { body: req.body }),
    });
    log.answer(answer.status, answer.headers);
    return answer;
  };
  const first = await once();
  if (first.status !== 401) return first;
  if (!(await connection.refreshAfterUnauthorized())) return first;
  return once();
}

/** Sends `req` and reads the whole answer. */
export async function sendApi(
  rt: Pick<Runtime, 'fetch'>,
  connection: Connection,
  log: Verbose,
  req: ApiRequest,
): Promise<Exchange> {
  return authorized(connection, log, req, (url, options) => request(rt, url, options));
}

/**
 * A `GET` whose `2xx` body goes to `write` as it arrives (kn-dev spec p11/07 R21); any other answer
 * throws as its error document. `signal` stops it.
 */
export async function downloadApi(
  rt: Pick<Runtime, 'fetch'>,
  connection: Connection,
  log: Verbose,
  req: { path: string; accept: string; signal?: AbortSignal },
  write: (chunk: Uint8Array) => void,
): Promise<void> {
  const signal = req.signal === undefined ? {} : { signal: req.signal };
  const answer = await authorized(
    connection,
    log,
    { method: 'GET', path: req.path, headers: { Accept: req.accept } },
    (url, options) => reported(url, () => download(rt, url, { ...options, ...signal }, write)),
  );
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
}

/** The error document of a failed answer. */
export function failureOf(answer: Exchange): ApiFailure {
  let body: unknown = null;
  try {
    body = JSON.parse(answer.text());
  } catch {
    // not JSON
  }
  const errors = errorObjectsOf(body).map((item) =>
    item.status === undefined ? { ...item, status: String(answer.status) } : item,
  );
  return new ApiFailure(answer.status, errors);
}

/** A `GET` whose `2xx` JSON:API document is returned; anything else throws. */
export async function getJson<T>(
  rt: Pick<Runtime, 'fetch'>,
  connection: Connection,
  log: Verbose,
  path: string,
  query = '',
): Promise<T> {
  const answer = await sendApi(rt, connection, log, { method: 'GET', path, query });
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
  try {
    return JSON.parse(answer.text()) as T;
  } catch {
    throw new CliError('INVALID_RESPONSE', `GET ${path} is not JSON`);
  }
}
