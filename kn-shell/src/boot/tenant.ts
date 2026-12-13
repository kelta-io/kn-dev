// Where the browser is (spec p1/11 → Boot step 3, Shell-owned paths; R1): the workspace is the
// first path segment, and the shell's own pages under it are `login` and `auth/callback`.
// Every other page is a route row, so this module is the only place that spells shell paths:
// pages link by route name (Router → Links). On a custom host (kn-dev spec p9/10 R26) the
// workspace is the whole host: the same pages sit at the root, without the slug.
import { currentMount } from './mount.ts';

/** Spec p1/06 R2: 3 to 63 characters. */
export const SLUG_PATTERN = /^[a-z][a-z0-9-]{1,61}[a-z0-9]$/;

export type Where =
  | { kind: 'chooser' }
  | { kind: 'not-a-workspace' }
  | { kind: 'login'; slug: string }
  | { kind: 'callback'; slug: string }
  | { kind: 'page'; slug: string; path: string };

export function isSlug(value: string): boolean {
  return SLUG_PATTERN.test(value);
}

/** Reads the workspace and the shell page from a location's path (and keeps the query). */
export function parseLocation(pathname: string, search = ''): Where {
  const segments = pathname.split('/').filter((segment) => segment !== '');
  const mount = currentMount();
  if (mount.kind === 'host') {
    // Custom-host mode: no chooser; every path is the holder's workspace.
    const tail = segments.join('/');
    if (tail === 'login') {
      return { kind: 'login', slug: mount.slug };
    }
    if (tail === 'auth/callback') {
      return { kind: 'callback', slug: mount.slug };
    }
    return { kind: 'page', slug: mount.slug, path: `${pathname === '' ? '/' : pathname}${search}` };
  }
  const [first, ...rest] = segments;
  if (first === undefined) {
    return { kind: 'chooser' };
  }
  if (!isSlug(first)) {
    return { kind: 'not-a-workspace' };
  }
  const tail = rest.join('/');
  if (tail === 'login') {
    return { kind: 'login', slug: first };
  }
  if (tail === 'auth/callback') {
    return { kind: 'callback', slug: first };
  }
  return { kind: 'page', slug: first, path: `${pathname}${search}` };
}

/**
 * The workspace's root path: `/{slug}` on a platform host, `''` on a custom host (kn-dev spec
 * p9/10 R26). The router's basename is this, or `/` when it is empty.
 */
export const workspaceRoot = (slug: string): string =>
  currentMount().kind === 'host' ? '' : `/${encodeURIComponent(slug)}`;

/** The shell's fixed paths. Everything else is a route row's path. */
export const shellPaths = {
  /** The workspace chooser (no tenant). */
  chooser: (): string => '/',
  /** The login page; `error` is a sign-in error code, `loggedOut` marks the end-session return. */
  login: (slug: string, options: { error?: string; loggedOut?: boolean } = {}): string => {
    const query = new URLSearchParams();
    if (options.error !== undefined) {
      query.set('error', options.error);
    }
    if (options.loggedOut === true) {
      query.set('logged_out', 'true');
    }
    const suffix = query.size > 0 ? `?${query.toString()}` : '';
    return `${workspaceRoot(slug)}/login${suffix}`;
  },
  /** The SPA client's redirect URI path (spec p1/09a `origin-tenant-callback`). */
  callback: (slug: string): string => `${workspaceRoot(slug)}/auth/callback`,
  /**
   * The fallback after sign-in (kn-dev spec p5/10 C15): the router opens the manifest's `home`
   * route there, or the not-found page when it is null.
   */
  home: (slug: string): string => `${workspaceRoot(slug)}/auth/home`,
  /** The app: the seeded `core.app` route sends it to the app home (R2). */
  app: (slug: string): string => `${workspaceRoot(slug)}/app`,
} as const;
