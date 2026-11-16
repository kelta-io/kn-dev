// Safe mode (kn-dev spec p2/41 → Recovery → Safe mode; a security path): the shell renders the
// embedded package's admin rows instead of the tenant's, so a broken admin screen can be fixed
// without SQL. It grants nothing: every API call is authorized as usual.
//
// Entry is `?safe-mode=1` on any URL, or the "Open safe mode" link, which loads such a URL. Boot
// `POST`s `/api/ui/safe/entries` first (the server audits it); if that fails, the shell does not
// enter. The mode lives in this tab's `sessionStorage` as `<slug>:<user id>`, so another tenant or
// principal in the tab clears it. While it is on, every shell re-read goes to the safe routes.
import { readKey, removeKey, writeKey } from '../auth/keys.ts';
import type { BootApi } from './ports.ts';

/** The query parameter that asks for safe mode. */
export const SAFE_MODE_PARAM = 'safe-mode';

/** `sessionStorage`: `<slug>:<user id>` while this tab is in safe mode. */
export const SAFE_MODE_KEY = 'kelta_safe_mode';

/** The shell's re-reads: the tenant's rows, or the package's while safe mode is on. */
export interface UiPaths {
  readonly manifest: `/api/${string}`;
  readonly messages: `/api/${string}`;
  view(name: string): `/api/${string}`;
}

const TENANT_PATHS: UiPaths = {
  manifest: '/api/ui/manifest',
  messages: '/api/ui/messages',
  view: (name) => `/api/ui-views/${name}/render`,
};

const SAFE_PATHS: UiPaths = {
  manifest: '/api/ui/safe/manifest',
  messages: '/api/ui/safe/messages',
  view: (name) => `/api/ui/safe/views/${name}`,
};

export function uiPaths(safeMode: boolean): UiPaths {
  return safeMode ? SAFE_PATHS : TENANT_PATHS;
}

/** The URL asks for safe mode. */
export function safeModeRequested(search: string): boolean {
  return new URLSearchParams(search).get(SAFE_MODE_PARAM) === '1';
}

/** `search` with the safe-mode parameter set (`on`) or removed. */
export function withSafeModeParam(search: string, on: boolean): string {
  const params = new URLSearchParams(search);
  if (on) {
    params.set(SAFE_MODE_PARAM, '1');
  } else {
    params.delete(SAFE_MODE_PARAM);
  }
  const text = params.toString();
  return text === '' ? '' : `?${text}`;
}

const owner = (slug: string, userId: string): string => `${slug}:${userId}`;

/** The tab may be in safe mode for this workspace: a stored mode of another workspace is cleared. */
export function storedSafeModeFor(storage: Storage, slug: string): boolean {
  const stored = readKey(storage, SAFE_MODE_KEY);
  if (stored === null) {
    return false;
  }
  if (stored.startsWith(`${slug}:`)) {
    return true;
  }
  removeKey(storage, SAFE_MODE_KEY);
  return false;
}

/**
 * Whether this tab stays in safe mode for this principal. A mode stored for another tenant or
 * principal is cleared, and the shell boots normally.
 */
export function keepSafeMode(storage: Storage, slug: string, userId: string | null): boolean {
  const stored = readKey(storage, SAFE_MODE_KEY);
  if (stored !== null && userId !== null && stored === owner(slug, userId)) {
    return true;
  }
  if (stored !== null) {
    removeKey(storage, SAFE_MODE_KEY);
  }
  return false;
}

/** Marks this tab as in safe mode for this principal. */
export function rememberSafeMode(storage: Storage, slug: string, userId: string): void {
  writeKey(storage, SAFE_MODE_KEY, owner(slug, userId));
}

export function forgetSafeMode(storage: Storage): void {
  removeKey(storage, SAFE_MODE_KEY);
}

/** `POST /api/ui/safe/entries` (the server writes the audit event); false when it is refused. */
export async function enterSafeMode(api: BootApi, signal?: AbortSignal): Promise<boolean> {
  try {
    await api.post<unknown>(
      '/api/ui/safe/entries',
      { data: { type: 'ui-safe-entries', attributes: {} } },
      signal === undefined ? {} : { signal },
    );
    return true;
  } catch {
    return false;
  }
}
