/**
 * Which values of a generated form name fields, and whose (kn-dev spec p8/40 R2, R4): a prop's
 * `x-kn-field`, or a config type's `x-kn-ref` to `fields` with `within`. Pure, for JsonSchemaForm.
 */
import type { FieldAria } from '@kn/ui';
import { type FieldRef, fieldRefOf, resolveScope, type Scope, type ScopeLevel } from '../field-binder/scope.ts';
import type { FormSchema } from '../JsonSchemaForm.tsx';

export interface FieldScopes {
  /** The collection of the enclosing record block or form, or the config item's own. */
  readonly record?: string | undefined;
  /** The view's data sources, by id. */
  readonly sources?: Readonly<Record<string, unknown>> | undefined;
  /** A config item's other attributes, which `within: {attribute}` names. */
  readonly attributes?: Readonly<Record<string, unknown>> | undefined;
  /** The objects around the value, innermost first. */
  readonly levels: readonly ScopeLevel[];
}

export interface FieldBinding {
  readonly scope: Scope;
  readonly hops: number;
  readonly types?: readonly string[] | undefined;
  readonly reference?: boolean | undefined;
  readonly takesValues: boolean;
}

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

/** The collection an attribute or member holds: its name, or the id of a relationship. */
function named(value: unknown, title: string): Scope {
  const collection = text(isObject(value) ? value.id : value);
  return collection === undefined ? { state: 'unresolved', prop: title } : { state: 'collection', collection };
}

function withinScope(within: unknown, scopes: FieldScopes): Scope | undefined {
  if (within === 'self') return resolveScope('record', [], { record: scopes.record });
  if (!isObject(within)) return undefined;
  const attribute = text(within.attribute);
  const name = attribute ?? text(within.member);
  if (name === undefined) return undefined;
  const level = scopes.levels.find((one) => Object.hasOwn(one.properties, name) || Object.hasOwn(one.values, name));
  const attributes = scopes.attributes ?? {};
  const value = attribute !== undefined && Object.hasOwn(attributes, name) ? attributes[name] : level?.values[name];
  return named(value, level?.properties[name]?.title ?? name);
}

/** The field a schema's value names, or undefined when it names none. */
export function bindingOf(schema: FormSchema | undefined, scopes: FieldScopes): FieldBinding | undefined {
  const own: FieldRef | undefined = fieldRefOf(schema);
  if (own !== undefined) {
    return {
      scope: resolveScope(own.of, scopes.levels, scopes),
      hops: own.hops ?? 0,
      types: own.types,
      reference: own.reference,
      takesValues: own.value === true,
    };
  }
  const ref = schema?.['x-kn-ref'];
  if (ref?.type !== 'fields' || ref.by === 'id') return undefined;
  const scope = withinScope(ref.within, scopes);
  return scope === undefined ? undefined : { scope, hops: 0, takesValues: false };
}

export type FilterShape =
  /** `[{field, op, value}]`. */
  | 'list'
  /** `{field: {op: value}}`; `lists` when an operand may be an array. */
  | 'map'
  | 'map-of-lists';

/** A filter over a collection's fields, told by its shape: the binding is its fields' (R31). */
export function filterOf(
  schema: FormSchema,
  scopes: FieldScopes,
): { readonly shape: FilterShape; readonly binding: FieldBinding } | undefined {
  const members = schema.items?.properties;
  if (members !== undefined && Object.hasOwn(members, 'op') && Object.hasOwn(members, 'value')) {
    const binding = bindingOf(members.field, scopes);
    return binding === undefined ? undefined : { shape: 'list', binding };
  }
  const operators = schema.additionalProperties;
  if (schema.properties === undefined && isObject(operators) && (operators as FormSchema).type === 'object') {
    const binding = bindingOf(schema.propertyNames, scopes);
    if (binding === undefined) return undefined;
    const operand = (operators as FormSchema).additionalProperties;
    const scalar = isObject(operand) && Array.isArray(operand.type) && !operand.type.includes('array');
    return { shape: scalar ? 'map' : 'map-of-lists', binding };
  }
  return undefined;
}

export interface StoredCondition {
  readonly field: string;
  readonly op: string;
  readonly value: unknown;
}

/** The conditions a stored filter holds, or null when it is something else (a binding, say). */
export function conditionsOf(value: unknown, shape: FilterShape): readonly StoredCondition[] | null {
  if (value === undefined || value === null) return [];
  if (shape === 'list') {
    const all =
      Array.isArray(value) &&
      value.every((item) => isObject(item) && typeof item.field === 'string' && typeof item.op === 'string');
    return all ? (value as readonly StoredCondition[]) : null;
  }
  if (!isObject(value) || !Object.entries(value).every(([name, ops]) => !name.startsWith('$') && isObject(ops))) {
    return null;
  }
  return Object.entries(value).flatMap(([field, ops]) =>
    Object.entries(ops as Readonly<Record<string, unknown>>).map(([op, operand]) => ({ field, op, value: operand })),
  );
}

/** What to store for `conditions`, or undefined for none. */
export function storedFilter(conditions: readonly StoredCondition[], shape: FilterShape): unknown {
  if (conditions.length === 0) return undefined;
  if (shape === 'list') return conditions;
  const stored: Record<string, Record<string, unknown>> = {};
  for (const { field, op, value } of conditions) {
    const operand = shape === 'map' && Array.isArray(value) ? value.join(',') : value;
    stored[field] = { ...stored[field], [op]: operand };
  }
  return stored;
}

/**
 * The branch of a `oneOf` a value is in: the one titled as the item's `kind` (a record action's
 * config), else the first whose required members it holds with their constants; null for none.
 */
export function branchOf(branches: readonly FormSchema[], value: unknown, kind: unknown): number | null {
  const titled = typeof kind === 'string' ? branches.findIndex((branch) => branch.title === kind) : -1;
  if (titled >= 0) return titled;
  const found = branches.findIndex((branch) => {
    if (branch.const !== undefined) return branch.const === value;
    if (branch.properties === undefined) return branch.type === typeof value;
    if (!isObject(value)) return false;
    return (
      (branch.required ?? []).every((name) => Object.hasOwn(value, name)) &&
      Object.entries(branch.properties).every(([name, member]) => {
        const held = value[name];
        return (
          held === undefined ||
          ((member.const === undefined || member.const === held) && (member.enum?.includes(held) ?? true))
        );
      })
    );
  });
  return found < 0 ? null : found;
}

/** What a chosen branch starts with: its constants. */
export function branchStart(branch: FormSchema): unknown {
  if (branch.const !== undefined) return branch.const;
  if (branch.properties === undefined) return branch.type === 'string' ? '' : undefined;
  return Object.fromEntries(
    Object.entries(branch.properties).flatMap(([name, member]) =>
      member.const === undefined ? [] : [[name, member.const]],
    ),
  );
}

/** A group of controls labelled by its `Field`'s label. */
export function groupAria(aria: FieldAria): Readonly<Record<string, string | true>> {
  return {
    id: aria.id,
    'aria-labelledby': `${aria.id}-label`,
    ...(aria['aria-describedby'] === undefined ? {} : { 'aria-describedby': aria['aria-describedby'] }),
    ...(aria['aria-invalid'] === undefined ? {} : { 'aria-invalid': true }),
  };
}
