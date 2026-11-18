/**
 * One JSON:API call to the tenant's API through the connection (kn-dev spec p5/21 C1, C2): the
 * `2xx` document, or the server's error objects unchanged (`ApiFailure`, its status mapped to the
 * exit code).
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { failureOf, sendApi } from '../../http/api.ts';

export interface Call {
  method: string;
  /** Under `/api/`, every variable segment passed through `segment()`. */
  path: string;
  query?: URLSearchParams | string;
  body?: unknown;
  headers?: Record<string, string>;
}

/** The answer's document, or null for an answer with no body (`204`). */
export async function call<T = unknown>(ctx: Context, connection: Connection, req: Call): Promise<T | null> {
  const query = req.query === undefined ? '' : req.query.toString();
  const answer = await sendApi(ctx.rt, connection, ctx.verbose, {
    method: req.method,
    path: req.path,
    query,
    ...(req.headers === undefined ? {} : { headers: req.headers }),
    ...(req.body === undefined ? {} : { body: JSON.stringify(req.body) }),
  });
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
  if (answer.body.byteLength === 0) return null;
  try {
    return JSON.parse(answer.text()) as T;
  } catch {
    throw new CliError('INVALID_RESPONSE', `${req.method} ${req.path} is not JSON`);
  }
}

export interface Resource {
  type: string;
  id: string;
  attributes?: Record<string, unknown>;
  relationships?: Record<string, { data?: unknown }>;
  meta?: Record<string, unknown>;
  links?: Record<string, unknown>;
}

export interface ResourceDocument {
  data: Resource;
  included?: Resource[];
  meta?: Record<string, unknown>;
}

export interface ListDocument {
  data: Resource[];
  included?: Resource[];
  links?: Record<string, unknown>;
  meta?: Record<string, unknown>;
}

/** A call whose answer must be one resource. */
export async function callOne(ctx: Context, connection: Connection, req: Call): Promise<ResourceDocument> {
  const doc = await call<ResourceDocument>(ctx, connection, req);
  const data = doc?.data as unknown;
  if (typeof data !== 'object' || data === null || Array.isArray(data) || typeof (data as Resource).id !== 'string') {
    throw new CliError('INVALID_RESPONSE', `${req.method} ${req.path} holds no resource`);
  }
  return doc as ResourceDocument;
}

/** A `GET` whose answer must be a list. */
export async function callList(ctx: Context, connection: Connection, req: Call): Promise<ListDocument> {
  const doc = await call<ListDocument>(ctx, connection, req);
  if (doc === null || !Array.isArray(doc.data)) throw new CliError('INVALID_RESPONSE', `GET ${req.path} holds no list`);
  return doc;
}

export function attributesOf(resource: Resource): Record<string, unknown> {
  return resource.attributes ?? {};
}
