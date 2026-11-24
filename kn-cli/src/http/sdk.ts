/**
 * `@kn/sdk`'s `ApiClient` over the CLI's session (kn-dev spec p5/22 C15), for `kelta sdk types`'
 * `schemasFromApi`. Security path: every request goes through `api.ts`'s `sendApi`, so
 * `Authorization` is still attached only in `src/http/`, to the tenant's API only. Reads only:
 * `get`, and `getLink` for a `links.next` kept under the tenant's API (`NEXT_LINK_REFUSED`).
 */
import type { ApiClient, ApiPath, ApiResponse, QueryParams, RequestOptions } from '@kn/sdk';

import type { Connection } from '../auth/session.ts';
import { checkApiPath } from '../commands/api.ts';
import { nextRequest } from '../commands/shared/lists.ts';
import { CliError } from '../errors.ts';
import type { Runtime } from '../runtime.ts';
import { failureOf, sendApi } from './api.ts';
import type { Verbose } from './verbose.ts';

function queryOf(query: QueryParams | undefined): string {
  if (query === undefined) return '';
  const params = new URLSearchParams();
  const entries = Array.isArray(query)
    ? (query as ReadonlyArray<readonly [string, string]>)
    : Object.entries(query as Readonly<Record<string, string | number | boolean>>).map(
        ([key, value]) => [key, String(value)] as const,
      );
  for (const [key, value] of entries) params.append(key, value);
  return params.toString();
}

function unsupported(): never {
  throw new CliError('INTERNAL_ERROR', 'the CLI adapter of @kn/sdk only reads');
}

export function sdkClient(rt: Pick<Runtime, 'fetch'>, connection: Connection, log: Verbose): ApiClient {
  const read = async <T>(path: string, query: string): Promise<ApiResponse<T>> => {
    const answer = await sendApi(rt, connection, log, { method: 'GET', path, query });
    if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
    let data: T;
    try {
      data = JSON.parse(answer.text()) as T;
    } catch {
      throw new CliError('INVALID_RESPONSE', `GET ${path} is not JSON`);
    }
    return {
      status: answer.status,
      data,
      etag: answer.headers.get('etag'),
      location: answer.headers.get('location'),
      requestId: answer.headers.get('x-request-id'),
    };
  };
  return {
    slug: connection.base.slug,
    get<T>(path: ApiPath, options?: RequestOptions) {
      const checked = checkApiPath(path);
      const extra = queryOf(options?.query);
      const query = [checked.query, extra].filter((q) => q !== '').join('&');
      return read<T>(checked.path, query);
    },
    getLink<T>(link: string) {
      const { path, query } = nextRequest(connection, link);
      return read<T>(path, query);
    },
    post: unsupported,
    patch: unsupported,
    delete: unsupported,
    moduleRoute: unsupported,
    download: unsupported,
  };
}
