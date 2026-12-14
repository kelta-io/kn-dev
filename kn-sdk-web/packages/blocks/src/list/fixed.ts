/**
 * A list's fixed filters (route `params.fixedFilters`): the route and user tokens filled, then
 * the query criteria they send (spec p1/11 → Record list, kn-dev spec p3/12 C11, p4/09 C13).
 * Pure: kn-protocol `ui/conformance/query/list.json` runs on it (kn-dev spec p2/46 R47).
 */
import { type CollectionQuery, type CollectionSchema, type CollectionSchemaField, isFilterOperator } from '@kn/sdk';
import { isQueryable } from '../fields.ts';
import { type BindingMoment, bind, fieldKindOf, isTagged, parse, type RelativeValue } from '../relative.ts';
import { isUserToken, withUser } from '../userToken.ts';

type Criteria = NonNullable<CollectionQuery['filter']>;

/** The token `{"$route": "<param>"}`: a fixed filter's value read from the current route's parameters. */
export interface RouteToken {
  readonly $route: string;
}

/** Exactly `{"$route": "<name>"}`: one own member, a non-empty string. */
export function isRouteToken(value: unknown): value is RouteToken {
  return (
    value !== null &&
    typeof value === 'object' &&
    !Array.isArray(value) &&
    Object.keys(value).length === 1 &&
    Object.hasOwn(value, '$route') &&
    typeof (value as { readonly $route: unknown }).$route === 'string' &&
    (value as { readonly $route: string }).$route !== ''
  );
}

/** A filter always sent and never shown (route `params.fixedFilters`). */
export interface FixedFilter {
  readonly field: string;
  /** A spec p1/08 operator the field's type accepts. */
  readonly op: string;
  /**
   * A list for `in`, `containsAny`, `containsAll` and a string-array operand; else a scalar, a
   * relative value (`{"$user": "id"}`, the signed-in user's id, kn-dev spec p3/12 C11;
   * `{"$user": "orgNode"}`, the caller's binding node, kn-dev spec p9/13 R5;
   * `{"$today": …}` or `{"$now": …}`, kn-dev spec p8/18 R14), or `{"$route": "<param>"}`, the
   * current route's parameter (kn-dev spec p4/09 C13). A view resolves the route token before
   * the list sees it, and one without its parameter arrives as no value at all.
   */
  readonly value: string | number | boolean | readonly string[] | RelativeValue | RouteToken | undefined;
}

/**
 * The fixed filters with each route token replaced by the current route's parameter. One whose
 * parameter the route does not have keeps no value, so the list shows `list-misconfigured`.
 */
export function routeFilters(
  filters: readonly FixedFilter[],
  params: Readonly<Record<string, unknown>> | undefined,
): readonly FixedFilter[] {
  if (!filters.some((filter) => isRouteToken(filter.value))) {
    return filters;
  }
  return filters.map((filter) => {
    if (!isRouteToken(filter.value)) {
      return filter;
    }
    const param =
      params !== undefined && Object.hasOwn(params, filter.value.$route) ? params[filter.value.$route] : undefined;
    return { ...filter, value: typeof param === 'string' && param !== '' ? param : undefined };
  });
}

/** Exactly `{"$user": "orgNode"}`: the caller's binding node (kn-dev spec p9/13 R5). */
function isOrgNodeToken(value: unknown): boolean {
  return parse(value)?.kind === 'orgNode';
}

/**
 * The fixed filters with each user token replaced by `userId` and each `{"$user": "orgNode"}` by
 * `orgNodeId` (kn-dev spec p9/13 R5); null when one needs a user or a node and there is none.
 */
export function userFilters(
  filters: readonly FixedFilter[],
  userId: string | null,
  orgNodeId: string | null = null,
): readonly FixedFilter[] | null {
  if (!filters.some((filter) => isUserToken(filter.value) || isOrgNodeToken(filter.value))) {
    return filters;
  }
  const filled: FixedFilter[] = [];
  for (const filter of filters) {
    const value = isOrgNodeToken(filter.value)
      ? orgNodeId !== null && orgNodeId !== ''
        ? orgNodeId
        : undefined
      : withUser(filter.value, userId);
    if (value === undefined) {
      return null;
    }
    filled.push({ ...filter, value });
  }
  return filled;
}

/**
 * The fixed filters with each `$today` and `$now` value bound by its field's kind (R15). A token
 * that cannot be bound (malformed, or on a field R11 refuses it) keeps no value, so the list
 * shows `list-misconfigured`; null when one needs a user (or a binding node) and there is none.
 */
export function relativeFilters(
  filters: readonly FixedFilter[],
  schema: CollectionSchema,
  moment: BindingMoment,
): readonly FixedFilter[] | null {
  if (!filters.some((filter) => isTagged(filter.value))) {
    return filters;
  }
  const bound: FixedFilter[] = [];
  for (const filter of filters) {
    if (!isTagged(filter.value)) {
      bound.push(filter);
      continue;
    }
    const field = schema.fields.find((candidate) => candidate.name === filter.field);
    const kind = fieldKindOf(schema.name, filter.field, field);
    const value = bind(filter.value, kind, moment.now, moment.timeZone, moment.userId, moment.orgNodeId);
    if ('nothing' in value) {
      return null;
    }
    bound.push({ ...filter, value: 'value' in value ? value.value : undefined });
  }
  return bound;
}

/** A value meant as a relative value, bound or not: never sent as it stands. */
function isRelative(value: FixedFilter['value']): value is RelativeValue {
  return isTagged(value);
}

/** The operand a fixed filter sends, or null when the operator cannot take its value. */
function fixedOperand(
  filter: FixedFilter,
  field: CollectionSchemaField | undefined,
): Exclude<FixedFilter['value'], RelativeValue | RouteToken | undefined> | null {
  if (filter.value === undefined || isRelative(filter.value) || isRouteToken(filter.value)) {
    return null;
  }
  const operand = field?.operators?.find((operator) => operator.name === filter.op)?.operand;
  const list = ['in', 'containsAny', 'containsAll'].includes(filter.op) || operand === 'string-array';
  if (typeof filter.value === 'string' || typeof filter.value === 'number' || typeof filter.value === 'boolean') {
    return list ? null : filter.value;
  }
  const usable =
    list && filter.value.length > 0 && (filter.op !== 'in' || filter.value.every((item) => !item.includes(',')));
  return usable ? filter.value : null;
}

/** The query pairs of the fixed filters; null when one cannot be sent as the route wrote it. */
export function fixedCriteria(filters: readonly FixedFilter[], schema: CollectionSchema): Criteria | null {
  const found: Criteria = {};
  for (const filter of filters) {
    const field = schema.fields.find((candidate) => candidate.name === filter.field);
    const operand = isFilterOperator(filter.op) && isQueryable(field, filter.op) ? fixedOperand(filter, field) : null;
    if (operand === null) {
      console.warn(`@kn/blocks: fixed filter on '${filter.field}' cannot be sent; the list stays empty`);
      return null;
    }
    found[filter.field] = { ...found[filter.field], [filter.op]: operand };
  }
  return found;
}
