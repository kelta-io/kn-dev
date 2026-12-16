import type { JsonApiResource } from '@kn/sdk';

/**
 * A record's `meta.transitions` (kn-dev spec p10/01 R19): for each lifecycle that binds a field
 * of the record's collection, the transitions the caller may fire now. A single-record read
 * always carries it; a list only with `?withTransitions=true`. It is advisory: a firing checks
 * the permission, the state, the guard and the record lock again.
 *
 * Hand-written from the spec until kn-protocol's `openapi/core/records.yaml` types `meta`.
 */
export interface AvailableTransition {
  readonly name: string;
  readonly displayName: string;
  /** The state the transition moves the record to. */
  readonly to: string;
  /** Whether the firing needs a `reason`. */
  readonly reason: 'none' | 'optional' | 'required';
  readonly effectiveDate: 'none' | 'optional' | 'required';
  /** Further inputs the firing takes, by name. */
  readonly inputs: readonly string[];
  /** Fired only by an approval outcome: listed for the page to show, never offered as a button. */
  readonly approvalOnly: boolean;
}

export interface TransitionSet {
  readonly lifecycle: string;
  /** The bound field. */
  readonly field: string;
  /** The state the record holds now. */
  readonly state: string;
  readonly available: readonly AvailableTransition[];
}

function isObject(value: unknown): value is Readonly<Record<string, unknown>> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

function need(value: unknown): 'none' | 'optional' | 'required' {
  return value === 'optional' || value === 'required' ? value : 'none';
}

function availableOf(value: unknown): AvailableTransition | null {
  if (!isObject(value) || typeof value.name !== 'string' || typeof value.to !== 'string') {
    return null;
  }
  return {
    name: value.name,
    displayName: typeof value.displayName === 'string' ? value.displayName : value.name,
    to: value.to,
    reason: need(value.reason),
    effectiveDate: need(value.effectiveDate),
    inputs: Array.isArray(value.inputs) ? value.inputs.filter((i): i is string => typeof i === 'string') : [],
    approvalOnly: value.approvalOnly === true,
  };
}

/**
 * The record's transition sets, one per lifecycle, or an empty list when the record carries none
 * (the collection has no lifecycle, a list read without `withTransitions`, or a malformed
 * member). A malformed set or transition is dropped, so the page never offers more than asked.
 */
export function transitionSets(record: Pick<JsonApiResource, 'meta'>): readonly TransitionSet[] {
  const value = record.meta?.transitions;
  if (!Array.isArray(value)) {
    return [];
  }
  const sets: TransitionSet[] = [];
  for (const entry of value) {
    if (
      !isObject(entry) ||
      typeof entry.lifecycle !== 'string' ||
      typeof entry.field !== 'string' ||
      typeof entry.state !== 'string' ||
      !Array.isArray(entry.available)
    ) {
      continue;
    }
    const available = entry.available.map(availableOf).filter((t): t is AvailableTransition => t !== null);
    sets.push({ lifecycle: entry.lifecycle, field: entry.field, state: entry.state, available });
  }
  return sets;
}

/**
 * The transitions the page offers as actions: those a person fires (not `approvalOnly`), in the
 * lifecycle's order.
 */
export function firableTransitions(set: TransitionSet): readonly AvailableTransition[] {
  return set.available.filter((t) => !t.approvalOnly);
}
