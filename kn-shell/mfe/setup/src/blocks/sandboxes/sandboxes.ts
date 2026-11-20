// The sandboxes page's rules (kn-dev spec p6/03 → The setup page), kept apart from `kn.sandboxes`'
// rendering: a row as the page reads it, who may refresh or archive it, the create body and its
// refusals at their pointers, a refresh plan (spec p2/31's plan plus `rebound`, `excludedTypes`
// and `excludedSettings`) and the codes that have their own copy.
import { isApiError } from '@kn/sdk';
import { SANDBOX_REFRESHES, SANDBOXES } from '../../api.ts';
import { type PackagePlan, readPlan } from '../pages/packages/model.ts';

type Json = Readonly<Record<string, unknown>>;

const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const textOrNull = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

export const SANDBOX_STATUSES = ['PROVISIONING', 'ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED'] as const;
export type SandboxStatus = (typeof SANDBOX_STATUSES)[number];

const isStatus = (value: unknown): value is SandboxStatus => (SANDBOX_STATUSES as readonly unknown[]).includes(value);

/** Read every `POLL_MS` while a row is `PROVISIONING` or `ARCHIVING`. */
export const POLL_MS = 5000;

/** One `sandboxes` row as the page shows it. */
export interface Sandbox {
  readonly id: string;
  readonly name: string;
  readonly slug: string;
  readonly description: string | null;
  readonly status: SandboxStatus;
  readonly failure: { readonly code: string; readonly detail: string } | null;
  readonly lastAppliedAt: string | null;
  /** The owner's parent user (`relationships.requestedBy`). */
  readonly requestedBy: string | null;
}

export function readSandbox(resource: unknown): Sandbox | null {
  if (!isObject(resource) || resource.type !== SANDBOXES || typeof resource.id !== 'string') {
    return null;
  }
  const a = isObject(resource.attributes) ? resource.attributes : {};
  if (typeof a.name !== 'string' || typeof a.slug !== 'string' || !isStatus(a.status)) {
    return null;
  }
  const failure = isObject(a.failure) && typeof a.failure.code === 'string' ? a.failure : null;
  const relationships = isObject(resource.relationships) ? resource.relationships : {};
  const requested = isObject(relationships.requestedBy) ? relationships.requestedBy.data : null;
  return {
    id: resource.id,
    name: a.name,
    slug: a.slug,
    description: textOrNull(a.description),
    status: a.status,
    failure:
      failure === null
        ? null
        : { code: failure.code as string, detail: typeof failure.detail === 'string' ? failure.detail : '' },
    lastAppliedAt: textOrNull(a.lastAppliedAt),
    requestedBy: isObject(requested) && typeof requested.id === 'string' ? requested.id : null,
  };
}

/** A row the page keeps polling: its run is still working. */
export const isLive = (row: Sandbox): boolean => row.status === 'PROVISIONING' || row.status === 'ARCHIVING';

export const pollDelay = (rows: readonly Sandbox[] | undefined): number | false =>
  rows?.some(isLive) === true ? POLL_MS : false;

/** Refresh and archive need the row `ACTIVE` or `FAILED` (→ Refresh, → Archive). */
const settled = (row: Sandbox): boolean => row.status === 'ACTIVE' || row.status === 'FAILED';

/** Refresh is the owner's alone (C6): the signed-in user is the row's `requestedBy`. */
export const mayRefresh = (row: Sandbox, userId: string | null): boolean =>
  userId !== null && row.requestedBy === userId && settled(row);

export const mayArchive = settled;

/**
 * The codes of `errors.yaml` the page words itself (kn-dev spec p6/03 §7): a failure's code or a
 * refusal's. Any other code shows the server's detail.
 */
export const SANDBOX_CODES = [
  'SANDBOX_OF_SANDBOX',
  'SANDBOX_BUSY',
  'SANDBOX_ARCHIVED',
  'SANDBOX_NOT_PROVISIONED',
  'SANDBOX_OWNER_REQUIRED',
  'SANDBOX_OWNER_INACTIVE',
  'SANDBOX_NEEDS_SESSION',
  'SANDBOX_REQUESTER_REVOKED',
  'SANDBOX_CHANGED_BEFORE_COPY',
  'EXCLUDED_ITEM_IN_CASCADE',
  'EXPORT_INCOMPLETE_VISIBILITY',
  'PLAN_BLOCKED',
  'PLAN_STALE',
  'ITEM_NOT_WRITABLE',
  'APPLY_NOT_CONVERGED',
  'DESTRUCTIVE_NOT_ALLOWED',
  'QUOTA_EXCEEDED',
  'INTERNAL_ERROR',
  'unique',
  'reserved',
] as const;

export type SandboxCode = (typeof SANDBOX_CODES)[number];

export const isSandboxCode = (value: unknown): value is SandboxCode =>
  (SANDBOX_CODES as readonly unknown[]).includes(value);

/** A code as a message key segment: `ui-messages` keys take no `_` (`SANDBOX_BUSY` → `sandbox-busy`). */
export const codeSegment = (code: SandboxCode): string => code.toLowerCase().replaceAll('_', '-');

/** A refusal's own code, when the page words it. */
export function refusalCode(error: unknown): SandboxCode | null {
  const code = isApiError(error) ? error.code : null;
  return isSandboxCode(code) ? code : null;
}

/** The New sandbox form. */
export interface CreateDraft {
  readonly name: string;
  readonly description: string;
  readonly copyConfig: boolean;
}

export const EMPTY_DRAFT: CreateDraft = { name: '', description: '', copyConfig: true };

export function createBody(draft: CreateDraft): unknown {
  const description = draft.description.trim();
  return {
    data: {
      type: SANDBOXES,
      attributes: {
        name: draft.name.trim(),
        ...(description === '' ? {} : { description }),
        copyConfig: draft.copyConfig,
      },
    },
  };
}

/** Where a create refusal shows: at its field (by pointer) or as the form's error. */
export interface CreateFailure {
  readonly field: 'name' | 'description' | null;
  /** The message key, or null to show `detail`. */
  readonly key: string | null;
  readonly detail: string | null;
  /** The message's values, such as the conflicting row's name and status. */
  readonly values: Readonly<Record<string, string>>;
  readonly requestId: string | null;
}

export function createFailure(error: unknown): CreateFailure {
  if (!isApiError(error)) {
    return { field: null, key: 'setup.sandboxes.createFailed', detail: null, values: {}, requestId: null };
  }
  const first = error.errors[0];
  const pointer = first?.source?.pointer;
  const field =
    pointer === '/data/attributes/name' ? 'name' : pointer === '/data/attributes/description' ? 'description' : null;
  const base = { field, detail: error.detail, values: {}, requestId: error.requestId } as const;
  if (error.code === 'unique') {
    const meta = (first?.meta ?? {}) as Readonly<Record<string, unknown>>;
    const conflicting = isObject(meta.conflicting) ? meta.conflicting : null;
    if (conflicting !== null && typeof conflicting.name === 'string') {
      return {
        ...base,
        field: 'name',
        key: 'setup.sandboxes.nameTaken',
        values: { name: conflicting.name, status: typeof conflicting.status === 'string' ? conflicting.status : '' },
      };
    }
    return { ...base, field: 'name', key: 'setup.sandboxes.slugTaken' };
  }
  if (error.code === 'reserved') {
    return { ...base, field: 'name', key: 'setup.sandboxes.nameReserved' };
  }
  if (field === 'name') {
    return { ...base, key: 'setup.sandboxes.nameRefused' };
  }
  if (field === 'description') {
    return { ...base, key: 'setup.sandboxes.descriptionRefused' };
  }
  const code = refusalCode(error);
  return { ...base, key: code === null ? null : `setup.sandboxes.code.${codeSegment(code)}` };
}

/** One rebound principal value (C11): an item and the pointer into it; never the value. */
export interface Rebound {
  readonly type: string;
  readonly key: string;
  readonly path: string;
}

/** A `sandbox-refresh-plans` answer, read for the page. */
export interface RefreshPlan {
  readonly plan: PackagePlan;
  readonly rebound: readonly Rebound[];
  readonly excludedTypes: readonly string[];
  readonly excludedSettings: readonly string[];
}

const strings = (value: unknown): string[] =>
  (Array.isArray(value) ? value : []).filter((item): item is string => typeof item === 'string');

export function readRefreshPlan(attributes: unknown): RefreshPlan | null {
  const plan = readPlan(attributes);
  if (plan === null || !isObject(attributes)) {
    return null;
  }
  return {
    plan,
    rebound: (Array.isArray(attributes.rebound) ? attributes.rebound : []).filter(isObject).map(
      (entry): Rebound => ({
        type: typeof entry.type === 'string' ? entry.type : '',
        key: typeof entry.key === 'string' ? entry.key : '',
        path: typeof entry.path === 'string' ? entry.path : '',
      }),
    ),
    excludedTypes: strings(attributes.excludedTypes),
    excludedSettings: strings(attributes.excludedSettings),
  };
}

/** The apply of a plan the owner saw (spec p2/31 R29). */
export function refreshBody(plan: PackagePlan, allowDestructive: boolean): unknown {
  return {
    data: {
      type: SANDBOX_REFRESHES,
      attributes: {
        planDigest: plan.digest,
        touchesAdministrators: plan.touchesAdministrators,
        allowDestructive,
      },
    },
  };
}

/** `409 PLAN_STALE`: the parent, the exclusions or the sandbox changed since the plan. */
export const isStale = (error: unknown): boolean =>
  isApiError(error) && error.status === 409 && error.code === 'PLAN_STALE';
