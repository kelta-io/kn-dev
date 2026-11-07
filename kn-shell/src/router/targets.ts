// A route row's `target` (JSON Schema `ui-route-target.v1`, spec p1/11 → Router → Targets) and
// its `{"$route": "<param>"}` bindings. A `view` target (spec p2/29) renders the page `shell.view`
// with `name` from `ref` and its literal `params`. `external` still renders the placeholder.

export type RouteTarget =
  | { readonly kind: 'component'; readonly ref: string; readonly params: Readonly<Record<string, unknown>> }
  | { readonly kind: 'redirect'; readonly ref: string }
  | { readonly kind: 'view'; readonly ref: string; readonly params: Readonly<Record<string, string | boolean>> }
  /** Anything else: the placeholder names `ref` (or the kind) and the route. */
  | { readonly kind: 'unsupported'; readonly ref: string };

/** A bundle's block keys, as a setup view reads them (the router's `BundleKeys`). */
export interface ViewBlockLoader {
  kindOf(key: string): string | undefined;
  load(key: string): Promise<unknown>;
}

/** The page key every view target renders. */
export const VIEW_PAGE = 'shell.view';

/** What a `view` target adds to `shell.view`'s `name`. */
export interface ViewTargetProps {
  readonly params: Readonly<Record<string, string | boolean>>;
  /** The row's area is `setup`: a hint the render's own `area` must confirm. */
  readonly setup: boolean;
  /** The setup bundle's blocks. Only a setup row has them, so any other row can load none. */
  readonly blocks?: ViewBlockLoader;
}

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A `view` target's params: literals only, so a binding never reaches `$route`. */
function literals(value: unknown): Readonly<Record<string, string | boolean>> {
  if (!isObject(value)) {
    return {};
  }
  return Object.fromEntries(
    Object.entries(value).filter(
      (entry): entry is [string, string | boolean] => typeof entry[1] === 'string' || typeof entry[1] === 'boolean',
    ),
  );
}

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
  if (value.kind === 'view' && ref !== '') {
    return { kind: 'view', ref, params: literals(value.params) };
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
