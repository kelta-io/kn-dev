// The web host of the shared core (kn-dev spec p2/46 R16, R43): the core's `http` effects go
// through the workspace's `ApiClient`, which adds the origin, the slug and the credentials, keeps
// the session fresh and owns a `401`'s sign-out. `@kn/ui-core`'s `execute` has already re-checked
// the path. Every other capability is the caller's (navigation, toasts, the confirm dialog, the
// socket) and is passed in.
import { type ApiClient, ApiError, type ApiPath, JSON_API_ATOMIC } from '@kn/sdk';
import type { AnswerResult, Host, HttpEffect } from '@kn/ui-core';

type Answer = { status: number; headers: Record<string, string>; body?: unknown };

function errorAnswer(error: unknown, signal: AbortSignal): AnswerResult {
  if (error instanceof ApiError && error.kind === 'http' && error.status !== null) {
    const answer: Answer = { status: error.status, headers: {} };
    if (error.errors.length > 0) answer.body = { errors: error.errors };
    return answer as AnswerResult;
  }
  if (signal.aborted) return { failure: 'cancelled' } as AnswerResult;
  if (error instanceof ApiError && error.kind === 'timeout') return { failure: 'timeout' } as AnswerResult;
  return { failure: 'network' } as AnswerResult;
}

function apiAnswer(response: {
  status: number;
  data: unknown;
  etag: string | null;
  location: string | null;
}): AnswerResult {
  const headers: Record<string, string> = {};
  if (response.etag !== null) headers.ETag = response.etag;
  if (response.location !== null) headers.Location = response.location;
  const answer: Answer = { status: response.status, headers };
  if (response.data !== undefined) {
    // The client takes only JSON:API bodies: any body it answers is one.
    headers['Content-Type'] = 'application/vnd.api+json';
    answer.body = response.data;
  }
  return answer as AnswerResult;
}

async function moduleAnswer(client: ApiClient, effect: HttpEffect, signal: AbortSignal): Promise<AnswerResult> {
  const body = effect.body === undefined ? undefined : JSON.stringify(effect.body);
  const response = await client.moduleRoute({
    method: effect.method,
    path: `/${client.slug}${effect.path}`,
    query: effect.query as unknown as ReadonlyArray<readonly [string, string]>,
    headers: effect.headers as Readonly<Record<string, string>>,
    ...(body === undefined ? {} : { body }),
    signal,
  });
  const headers: Record<string, string> = {};
  for (const name of ['ETag', 'Location', 'Content-Type'] as const) {
    const value = response.headers.get(name);
    if (value !== null) headers[name] = value;
  }
  const answer: Answer = { status: response.status, headers };
  const text = new TextDecoder().decode(response.body);
  if (text !== '') {
    try {
      answer.body = JSON.parse(text);
    } catch {
      // Not JSON: the status and the type say enough.
    }
  }
  return answer as AnswerResult;
}

/** What a host learns from each read the core made: a `2xx` `GET`'s path, query and body. */
export type CoreRead = (path: string, query: ReadonlyArray<readonly [string, string]>, body: unknown) => void;

/**
 * The `http` member of a web `Host`, over the workspace's client. `onRead` sees every `2xx` `GET`
 * answer before the core does, so the page's React blocks can take what the core already read
 * (`primeCollectionSchemas`) instead of reading it again.
 */
export function clientHttp(client: ApiClient, onRead?: CoreRead): Host['http'] {
  return async (effect, signal) => {
    if (effect.path.startsWith('/modules/')) return moduleAnswer(client, effect, signal);
    const path = effect.path as ApiPath;
    const query = effect.query as unknown as ReadonlyArray<readonly [string, string]>;
    const ifMatch = effect.headers['If-Match'];
    // Kn-dev spec p8/32 R19: the atomic media type and the core's idempotency key go through; any
    // other `Content-Type` is the client's own.
    const atomic = effect.headers['Content-Type'] === JSON_API_ATOMIC;
    const idempotencyKey = effect.headers['Idempotency-Key'];
    const write = {
      query,
      signal,
      ...(ifMatch === undefined ? {} : { ifMatch }),
      ...(atomic ? { atomic } : {}),
      ...(idempotencyKey === undefined ? {} : { idempotencyKey }),
    };
    try {
      switch (effect.method) {
        case 'GET': {
          const response = await client.get(path, { query, signal });
          if (onRead !== undefined && response.status >= 200 && response.status < 300) {
            try {
              onRead(effect.path, query, response.data);
            } catch {
              // A host's cache is a convenience: the core's answer goes on regardless.
            }
          }
          return apiAnswer(response);
        }
        case 'POST':
          return apiAnswer(await client.post(path, effect.body, write));
        case 'PATCH':
          return apiAnswer(await client.patch(path, effect.body, write));
        case 'DELETE':
          return apiAnswer(await client.delete(path, write));
      }
    } catch (error) {
      return errorAnswer(error, signal);
    }
  };
}
