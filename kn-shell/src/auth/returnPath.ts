// The return path after sign-in (spec p1/11 → Sign-in, Return path; R5).
import { shellPaths, workspaceRoot } from '../boot/tenant.ts';

/**
 * Keeps `candidate` only when it resolves on `origin`, stays under `/{slug}/` (under `/` on a
 * custom host, kn-dev spec p9/10 R26), and is not the
 * login page or the callback; anything else becomes the home (`shellPaths.home`: the manifest's
 * `home` route, kn-dev spec p5/10 C15). Returns path, query and hash.
 */
export function resolveReturnPath(candidate: string | null | undefined, origin: string, slug: string): string {
  const fallback = shellPaths.home(slug);
  if (candidate === null || candidate === undefined || candidate === '') {
    return fallback;
  }
  let url: URL;
  try {
    url = new URL(candidate, origin);
  } catch {
    return fallback;
  }
  if (url.origin !== origin) {
    return fallback;
  }
  const prefix = `${workspaceRoot(slug)}/`;
  if (!url.pathname.startsWith(prefix)) {
    return fallback;
  }
  const own = [shellPaths.login(slug), shellPaths.callback(slug)];
  const trimmed = url.pathname.replace(/\/+$/, '');
  if (own.includes(trimmed)) {
    return fallback;
  }
  return `${url.pathname}${url.search}${url.hash}`;
}
