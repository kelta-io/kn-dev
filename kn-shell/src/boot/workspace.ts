// Boot step 4 (spec p1/11): the anonymous tenant view `GET /{slug}/api/tenants` gives the
// workspace name, before any session exists. The chooser's slug check reads it too.
import { type BootApi, isApiErrorLike, type ResourcePage } from './ports.ts';

export type WorkspaceLookup =
  | { kind: 'found'; name: string }
  /** 404 `TENANT_NOT_FOUND`: "Workspace not available"; no retry, no sign-in. */
  | { kind: 'not-found' }
  /** 503, a timeout or a network failure (after the client's retries): Retry. */
  | { kind: 'unavailable'; reason: 'busy' | 'network'; requestId: string | null }
  /** A 401 before any session: bootstrap-error, never sign-in (finding 9). */
  | { kind: 'refused'; status: number | null; requestId: string | null };

export async function lookupWorkspace(api: BootApi, signal?: AbortSignal): Promise<WorkspaceLookup> {
  try {
    const response = await api.get<ResourcePage>('/api/tenants', signal === undefined ? {} : { signal });
    const attributes = response.data.data?.[0]?.attributes as { name?: unknown } | undefined;
    if (typeof attributes?.name !== 'string') {
      return { kind: 'refused', status: response.status, requestId: response.requestId };
    }
    return { kind: 'found', name: attributes.name };
  } catch (error) {
    if (!isApiErrorLike(error)) {
      throw error;
    }
    if (error.status === 404 && error.code === 'TENANT_NOT_FOUND') {
      return { kind: 'not-found' };
    }
    if (error.kind === 'network' || error.kind === 'timeout') {
      return { kind: 'unavailable', reason: 'network', requestId: error.requestId };
    }
    if (error.status !== null && error.status >= 500) {
      return { kind: 'unavailable', reason: 'busy', requestId: error.requestId };
    }
    return { kind: 'refused', status: error.status, requestId: error.requestId };
  }
}
