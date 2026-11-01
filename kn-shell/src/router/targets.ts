// A route row's `target` (JSON Schema `ui-route-target.v1`, spec p1/11 → Router → Targets) and
// its `{"$route": "<param>"}` bindings. Phase 2 adds the `view` and `external` kinds; until then
// they render the placeholder like an unknown key.

export type RouteTarget =
  | { readonly kind: 'component'; readonly ref: string; readonly params: Readonly<Record<string, unknown>> }
  | { readonly kind: 'redirect'; readonly ref: string }
  /** Anything else: the placeholder names `ref` (or the kind) and the route. */
  | { readonly kind: 'unsupported'; readonly ref: string };

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

export function parseTarget(value: unknown): RouteTarget {
  if (!isObject(value)) {
    return { kind: 'unsupported', ref: '' };
  }
  const ref = typeof value.ref === 'string' ? value.ref : '';
  if (value.kind === 'component' && ref !== '') {
    return { kind: 'component', ref, params: isObject(value.params) ? value.params : {} };
  }
  if (value.kind === 'redirect' && ref !== '') {
    return { kind: 'redirect', ref };
  }
  return { kind: 'unsupported', ref: ref !== '' ? ref : typeof value.kind === 'string' ? value.kind : '' };
}

/** `{"$route": "<name>"}`: exactly one key, a string. */
function bindingName(value: Readonly<Record<string, unknown>>): string | null {
  const keys = Object.keys(value);
  return keys.length === 1 && keys[0] === '$route' && typeof value.$route === 'string' ? value.$route : null;
}

/**
 * Replaces every `{"$route": p}` at any depth with the matched route's path parameter `p`; every
 * other value is passed as is. A parameter the path lacks resolves to `undefined`.
 */
export function resolveBindings(value: unknown, params: Readonly<Record<string, string | undefined>>): unknown {
  if (Array.isArray(value)) {
    return value.map((item) => resolveBindings(item, params));
  }
  if (!isObject(value)) {
    return value;
  }
  const name = bindingName(value);
  if (name !== null) {
    return params[name];
  }
  const resolved: Record<string, unknown> = {};
  for (const [key, item] of Object.entries(value)) {
    resolved[key] = resolveBindings(item, params);
  }
  return resolved;
}
