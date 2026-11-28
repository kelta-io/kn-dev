/**
 * What a block needs to call a module route as the user (kn-dev spec p4/16 G2, G7): the route of
 * the UI manifest that takes a method, its path with each `*` filled, and the answer's document.
 */
import type { ModuleRouteRef } from './redirect.ts';

export const JSON_API = 'application/vnd.api+json';

/** The route of `module` with `key` that takes `method`, from the UI manifest, or null. */
export function routeFor(
  routes: readonly ModuleRouteRef[],
  module: string,
  key: string,
  method: string,
): ModuleRouteRef | null {
  return routes.find((route) => route.module === module && route.key === key && route.methods.includes(method)) ?? null;
}

/**
 * `/{slug}/modules/<module>` and the route's path, each `*` segment the next value, encoded. A
 * count that differs from the path's `*` segments, or a value that is empty or holds a `/`, is
 * null: no call.
 */
export function routePath(slug: string, route: ModuleRouteRef, values: readonly unknown[]): string | null {
  const segments = route.path === '/' ? [] : route.path.split('/').slice(1);
  if (segments.filter((segment) => segment === '*').length !== values.length) {
    return null;
  }
  let index = 0;
  const filled: string[] = [];
  for (const segment of segments) {
    if (segment !== '*') {
      filled.push(segment);
      continue;
    }
    const value = values[index++];
    const text = typeof value === 'number' && Number.isFinite(value) ? String(value) : value;
    if (typeof text !== 'string' || text === '' || text.includes('/')) {
      return null;
    }
    filled.push(encodeURIComponent(text));
  }
  return `/${slug}/modules/${route.module}${filled.length === 0 ? '' : `/${filled.join('/')}`}`;
}

/** The answer's JSON document, or null. */
export function parseAnswer(body: ArrayBuffer): unknown {
  try {
    return body.byteLength === 0 ? null : JSON.parse(new TextDecoder().decode(body));
  } catch {
    return null;
  }
}
