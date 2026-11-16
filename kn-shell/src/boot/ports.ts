// What boot needs from the API client, structurally: `@kn/sdk`'s `createApiClient` satisfies it
// (kn-dev scratch interfaces.md), and `src/main.tsx` passes it in. Boot imports no `@kn/*`.
import type { ApiSession } from '../auth/session.ts';

export type { ApiSession };

export interface BootApiResponse<T> {
  readonly status: number;
  readonly data: T;
  readonly etag: string | null;
  readonly requestId: string | null;
}

export interface BootApi {
  get<T>(
    path: `/api/${string}`,
    options?: { signal?: AbortSignal; query?: Readonly<Record<string, string>> },
  ): Promise<BootApiResponse<T>>;
  getLink<T>(link: string, options?: { signal?: AbortSignal }): Promise<BootApiResponse<T>>;
  /** Only safe mode's entry posts during boot (kn-dev spec p2/41). */
  post<T>(path: `/api/${string}`, body: unknown, options?: { signal?: AbortSignal }): Promise<BootApiResponse<T>>;
}

/** The API client of a workspace; `session` absent before sign-in (no token, no 401 handler). */
export type ApiFactory = (slug: string, session?: ApiSession) => BootApi;

/** Structurally `@kn/sdk`'s `ApiError`. */
export interface ApiErrorLike {
  readonly kind: 'http' | 'timeout' | 'network' | 'refused';
  readonly status: number | null;
  readonly code: string | null;
  readonly requestId: string | null;
}

export function isApiErrorLike(error: unknown): error is ApiErrorLike {
  if (typeof error !== 'object' || error === null) {
    return false;
  }
  const kind = (error as { kind?: unknown }).kind;
  return kind === 'http' || kind === 'timeout' || kind === 'network' || kind === 'refused';
}

/** A JSON:API list page as boot reads it. */
export interface ResourcePage {
  readonly data?: ReadonlyArray<{ readonly id?: unknown; readonly attributes?: unknown }>;
  readonly links?: { readonly next?: unknown };
}
