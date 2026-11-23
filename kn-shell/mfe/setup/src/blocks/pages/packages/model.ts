// The packages page's plan logic (kn-dev spec p2/36 R23): a `config-plans` answer split into what a
// person must read apart, and whether an apply may be sent. Pure, so the rules are tested without a
// page.

import { isApiError, MAX_READ_RETRIES, retryWait } from '@kn/sdk';

type Json = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** One step as the page shows it. */
export interface PlanStep {
  readonly action: string;
  readonly type: string;
  readonly key: string;
  readonly destructive: boolean;
}

/** The plan's seed decision for a bundle. */
export interface PlanSeed {
  readonly create: number;
  readonly keep: number;
  readonly keepDeleted: number;
  readonly record: number;
}

/** One change to who may see or do what (spec p2/31 `AccessEntry`). */
export interface AccessChange {
  readonly change: string;
  readonly type: string;
  readonly key: string;
  /** Removes a hiding or restricting row: someone gains access. */
  readonly widens: boolean;
  readonly attributes: readonly string[];
}

/** A bundle plan, read for the page. */
export interface PackagePlan {
  readonly digest: string;
  readonly environment: string;
  readonly mode: string;
  readonly empty: boolean;
  readonly touchesAdministrators: boolean;
  readonly selfLockout: boolean;
  /** Steps that need the explicit tick (delete, reset, replace, an access change). */
  readonly destructive: readonly PlanStep[];
  /** The tenant's own changes the bundle keeps (`keep-modified`, `keep-deleted`) and rows it adopts. */
  readonly conflicts: readonly PlanStep[];
  /** Every other step. */
  readonly steps: readonly PlanStep[];
  /** Items no apply may write until they are unblocked; any one blocks the apply. */
  readonly blocked: readonly string[];
  /** Items this caller may not write. */
  readonly unwritable: readonly string[];
  /** The access changes the plan makes. */
  readonly access: readonly AccessChange[];
  readonly bundle: {
    readonly name: string;
    readonly version: string;
    readonly installedVersion: string | null;
    readonly seed: PlanSeed;
  } | null;
}

const CONFLICTS = new Set(['keep-modified', 'keep-deleted', 'adopt']);

const refOf = (value: unknown): string => (isObject(value) ? `${text(value.type)} ${text(value.key)}` : '');

const count = (value: unknown): number => (typeof value === 'number' && Number.isInteger(value) ? value : 0);

/** A plan resource's attributes, or null when they are not a plan. */
export function readPlan(attributes: unknown): PackagePlan | null {
  if (!isObject(attributes) || typeof attributes.digest !== 'string') {
    return null;
  }
  const steps = (Array.isArray(attributes.steps) ? attributes.steps : []).filter(isObject).map(
    (step): PlanStep => ({
      action: text(step.action),
      type: text(step.type),
      key: text(step.key),
      destructive: step.destructive === true,
    }),
  );
  const list = (name: string): string[] =>
    (Array.isArray(attributes[name]) ? (attributes[name] as unknown[]) : []).map(refOf).filter((ref) => ref !== '');
  const bundle = isObject(attributes.bundle) ? attributes.bundle : null;
  const seed = bundle !== null && isObject(bundle.seed) ? bundle.seed : {};
  return {
    digest: attributes.digest,
    environment: text(attributes.environment),
    mode: text(attributes.mode),
    empty: attributes.empty === true,
    touchesAdministrators: attributes.touchesAdministrators === true,
    selfLockout: attributes.selfLockout === true,
    destructive: steps.filter((step) => step.destructive),
    conflicts: steps.filter((step) => !step.destructive && CONFLICTS.has(step.action)),
    steps: steps.filter((step) => !step.destructive && !CONFLICTS.has(step.action)),
    blocked: list('blocked'),
    unwritable: list('unwritable'),
    access: (Array.isArray(attributes.access) ? attributes.access : []).filter(isObject).map(
      (entry): AccessChange => ({
        change: text(entry.change),
        type: text(entry.type),
        key: text(entry.key),
        widens: entry.widens === true,
        attributes: (Array.isArray(entry.attributes) ? entry.attributes : []).filter(
          (name): name is string => typeof name === 'string',
        ),
      }),
    ),
    bundle:
      bundle === null
        ? null
        : {
            name: text(bundle.name),
            version: text(bundle.version),
            installedVersion: typeof bundle.installedVersion === 'string' ? bundle.installedVersion : null,
            seed: {
              create: count(seed.create),
              keep: count(seed.keep),
              keepDeleted: count(seed.keepDeleted),
              record: count(seed.record),
            },
          },
  };
}

/** Why an apply cannot be sent now, or null when it can (R23: never while stale or blocked). */
export type ApplyBlock = 'no-plan' | 'stale' | 'blocked' | 'unwritable' | 'empty' | 'tick' | null;

export function applyBlock(plan: PackagePlan | null, stale: boolean, ticked: boolean): ApplyBlock {
  if (plan === null) {
    return 'no-plan';
  }
  if (stale) {
    return 'stale';
  }
  if (plan.blocked.length > 0) {
    return 'blocked';
  }
  if (plan.unwritable.length > 0) {
    return 'unwritable';
  }
  if (plan.empty) {
    return 'empty';
  }
  if (plan.destructive.length > 0 && !ticked) {
    return 'tick';
  }
  return null;
}

/** One `config-applies` row of the history. */
export interface ApplyRow {
  readonly id: string;
  readonly outcome: string;
  readonly errorCode: string | null;
  readonly startedAt: string;
  readonly actorId: string | null;
  readonly bundle: string | null;
}

export function readApply(resource: unknown): ApplyRow | null {
  if (!isObject(resource) || typeof resource.id !== 'string' || !isObject(resource.attributes)) {
    return null;
  }
  const a = resource.attributes;
  const bundle = isObject(a.bundle) ? `${text(a.bundle.name)} ${text(a.bundle.version)}` : null;
  return {
    id: resource.id,
    outcome: text(a.outcome),
    errorCode: typeof a.errorCode === 'string' ? a.errorCode : null,
    startedAt: text(a.startedAt),
    actorId: typeof a.actorId === 'string' ? a.actorId : null,
    bundle,
  };
}

/** Waits `ms`; a test passes its own. */
export type Sleep = (ms: number) => Promise<void>;

const sleepFor: Sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * A plan or apply answered `503` with `Retry-After` is sent again (kn-dev spec p2/36 R28, Craig
 * 2026-11-23): `SCHEMA_BUSY` and `DATABASE_BUSY` roll the apply back (spec p2/31 R41), and the plan
 * digest makes a repeat of an apply that did commit fail `PLAN_STALE`, never apply twice. The window
 * is the HTTP client's read retries: at most `MAX_READ_RETRIES` more sends, each wait the
 * `Retry-After`, capped at `MAX_RETRY_WAIT_MS`. A `503` without `Retry-After`, or the last busy
 * answer, is the error.
 */
export async function retryBusy<T>(send: () => Promise<T>, sleep: Sleep = sleepFor): Promise<T> {
  for (let attempt = 0; ; attempt += 1) {
    try {
      return await send();
    } catch (error) {
      const busy = isApiError(error) && error.kind === 'http' && error.status === 503 && error.retryAfterMs !== null;
      if (!busy || attempt >= MAX_READ_RETRIES) {
        throw error;
      }
      await sleep(retryWait(attempt, error.retryAfterMs, Math.random));
    }
  }
}
