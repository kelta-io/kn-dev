// The pure rules of the generated admin blocks (spec p2/19): what an audit page asks for, which
// state a quota is in, and what a setting row shows. The blocks only render these.

/** The filters of the setup audit (spec p2/19 R7). Empty strings are unset. */
export interface AuditFilters {
  readonly configType: string;
  readonly recordId: string;
  readonly actorId: string;
  readonly since: string;
  readonly until: string;
}

export const NO_AUDIT_FILTERS: AuditFilters = { configType: '', recordId: '', actorId: '', since: '', until: '' };

/**
 * The query of one audit page: the filters, the page size and, after the first page, the opaque
 * position the server's `next` link carried (`filter[before]`). The client never builds a position.
 */
export function auditQuery(filters: AuditFilters, size: number, before: string | null): Record<string, string> {
  const query: Record<string, string> = { 'page[size]': String(size) };
  const set = (name: string, value: string) => {
    if (value.trim() !== '') {
      query[name] = value.trim();
    }
  };
  set('filter[configType][eq]', filters.configType);
  set('filter[recordUUID][eq]', filters.recordId);
  set('filter[actorUUID][eq]', filters.actorId);
  set('filter[since]', filters.since);
  set('filter[until]', filters.until);
  if (before !== null) {
    query['filter[before]'] = before;
  }
  return query;
}

/** The position in a `next` link, or `null` on the last page. */
export function nextPosition(next: string | null | undefined): string | null {
  if (typeof next !== 'string' || next === '') {
    return null;
  }
  const query = next.includes('?') ? next.slice(next.indexOf('?') + 1) : '';
  return new URLSearchParams(query).get('filter[before]');
}

/** The resolved range of a `next` link, so the following page keeps the same bounds. */
export function nextRange(next: string | null | undefined): { since: string; until: string } | null {
  if (typeof next !== 'string' || !next.includes('?')) {
    return null;
  }
  const params = new URLSearchParams(next.slice(next.indexOf('?') + 1));
  const since = params.get('filter[since]');
  const until = params.get('filter[until]');
  return since === null || until === null ? null : { since, until };
}

/**
 * A quota's state (spec p2/19 R10): unlimited (no limit), unknown (usage unavailable: never
 * zero), over, at (used equals a limit, zero included), or within. A percentage exists only when
 * both numbers are known and the limit is positive.
 */
export type QuotaState = 'unlimited' | 'unknown' | 'over' | 'at' | 'within';

export interface QuotaReading {
  readonly state: QuotaState;
  readonly percent: number | null;
}

export function quotaReading(limit: unknown, used: unknown): QuotaReading {
  if (limit === null || limit === undefined) {
    return { state: 'unlimited', percent: null };
  }
  if (typeof limit !== 'number' || typeof used !== 'number') {
    return { state: 'unknown', percent: null };
  }
  const state: QuotaState = used > limit ? 'over' : used === limit ? 'at' : 'within';
  return { state, percent: limit > 0 ? Math.round((used / limit) * 100) : null };
}

/** A setting's source as a label key's argument: `default`, `platform`, `tier` or `tenant`. */
export function sourceScope(source: unknown): string {
  if (typeof source === 'object' && source !== null && 'scope' in source) {
    const scope = (source as { scope: unknown }).scope;
    return typeof scope === 'string' ? scope : 'default';
  }
  return 'default';
}

/** Whether this tenant may override the setting here (its definition allows the tenant scope). */
export function tenantWritable(definition: Readonly<Record<string, unknown>> | undefined): boolean {
  const scopes = definition?.allowedScopes;
  return Array.isArray(scopes) && scopes.includes('tenant') && definition?.protected !== true;
}

/** The statuses a tenant can be moved to: every other one; the server decides what is allowed. */
export const TENANT_STATUSES = ['ACTIVE', 'SUSPENDED', 'DECOMMISSIONED'] as const;

/** Whether moving to `status` interrupts the tenant's users, so it is confirmed first. */
export const disruptive = (status: string): boolean => status !== 'ACTIVE';
