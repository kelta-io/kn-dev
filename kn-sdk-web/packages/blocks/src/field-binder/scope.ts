/**
 * Whose fields a prop marked `x-kn-field` names (kn-dev spec p8/40 R2). Pure: it reads the prop's
 * annotation and the values around it, never a definition. A target scope answers the reference it
 * goes through; the binder reads that reference's collection to learn its target.
 */

/** kn-protocol `component.v1#/$defs/fieldRef`. */
export interface FieldRef {
  readonly of: 'record' | { readonly prop: string } | { readonly target: string };
  readonly hops?: number | undefined;
  readonly types?: readonly string[] | undefined;
  readonly reference?: boolean | undefined;
  readonly value?: boolean | undefined;
}

/** The part of a prop's schema a scope reads. */
export interface ScopeProperty {
  readonly title?: string | undefined;
  readonly 'x-kn-source'?: unknown;
  readonly 'x-kn-field'?: unknown;
}

/** One object of the value being edited: its members and their schemas. */
export interface ScopeLevel {
  readonly properties: Readonly<Record<string, ScopeProperty>>;
  readonly values: Readonly<Record<string, unknown>>;
}

export interface ScopeContext {
  /** The collection of the enclosing record block or form. */
  readonly record?: string | undefined;
  /** The view's data sources, by id. */
  readonly sources?: Readonly<Record<string, unknown>> | undefined;
}

export type Scope =
  | { readonly state: 'collection'; readonly collection: string }
  /** The one target of `field` of `collection`. */
  | { readonly state: 'target'; readonly collection: string; readonly field: string }
  /** `prop` is the prop to fill first; null: the place has no record. */
  | { readonly state: 'unresolved'; readonly prop: string | null };

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A stored annotation read leniently: undefined when it is not one. */
export function fieldRefOf(schema: unknown): FieldRef | undefined {
  const ref = isObject(schema) ? schema['x-kn-field'] : undefined;
  if (!isObject(ref)) return undefined;
  const { of } = ref;
  const known = of === 'record' || (isObject(of) && (typeof of.prop === 'string' || typeof of.target === 'string'));
  return known ? (ref as unknown as FieldRef) : undefined;
}

/** The nearest level that declares or holds `name`: a nested member's own first, then outwards. */
function nearest(levels: readonly ScopeLevel[], name: string): ScopeLevel | undefined {
  return levels.find((level) => Object.hasOwn(level.properties, name) || Object.hasOwn(level.values, name));
}

const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

/** `levels` start at the object that holds the prop. */
export function resolveScope(of: FieldRef['of'], levels: readonly ScopeLevel[], context: ScopeContext): Scope {
  if (of === 'record') {
    return context.record === undefined
      ? { state: 'unresolved', prop: null }
      : { state: 'collection', collection: context.record };
  }
  const name = 'prop' in of ? of.prop : of.target;
  const level = nearest(levels, name);
  const property = level?.properties[name];
  const unresolved: Scope = { state: 'unresolved', prop: property?.title ?? name };
  const value = text(level?.values[name]);
  if (level === undefined || value === undefined) return unresolved;
  if ('target' in of) {
    const own = fieldRefOf(property);
    // A reference of a reference has no fixed collection to start from.
    const base = own === undefined ? undefined : resolveScope(own.of, levels.slice(levels.indexOf(level)), context);
    return base?.state === 'collection'
      ? { state: 'target', collection: base.collection, field: value }
      : (base ?? unresolved);
  }
  if (property?.['x-kn-source'] !== undefined) {
    const source = context.sources?.[value];
    const collection = isObject(source) ? text(source.collection) : undefined;
    return collection === undefined ? unresolved : { state: 'collection', collection };
  }
  return { state: 'collection', collection: value };
}
