/**
 * Slice p9/11's helpers: node quotas, entitlement overrides, the usage read and the node rate
 * share (spec: kn-dev/specs/p9/11-node-quotas-and-metering.md). Built on p9/03's fixture
 * (support/reach.ts): root → A (reseller) → {A1, A2} (customer), and B; a person holding System
 * Administrator at A and at A1.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { admin, call, expectStatus, isRecord, resourceOf, resourcesOf, RUN, type ApiResult, type Client, type Resource } from './org-tree';
import type { Collection } from './reach';

export const NODE_QUOTAS = 'node-quotas';
export const NODE_ENTITLEMENTS = 'node-entitlements';
export const USAGE = 'org-node-usage';
export const NODE_SHARE = 'edge.rate-limit.node-share';
export const API_CALLS_PER_DAY = 'quota.api-calls-per-day';
export const VIEW_NODE_USAGE = 'VIEW_NODE_USAGE';

/** A per-run quota name: R1's pattern, unique across runs. */
export function quotaName(tag: string): string {
  return `q-${tag}-${RUN}`.toLowerCase();
}

export interface QuotaInput {
  readonly name: string;
  readonly meter: 'records' | 'seats' | 'portal-seats' | 'nodes';
  readonly nodeTypes: readonly string[];
  readonly entitlement: string;
  readonly default: number | null;
  readonly collection?: string;
  readonly where?: unknown;
  readonly message?: string;
  readonly active?: boolean;
}

export function quotaDocument(input: QuotaInput): unknown {
  const attributes: Record<string, unknown> = { label: `Quota ${input.name}`, ...input };
  return { data: { type: NODE_QUOTAS, attributes } };
}

export function postQuota(request: APIRequestContext, input: QuotaInput, client: Client = admin): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${NODE_QUOTAS}`, quotaDocument(input));
}

/** Creates a node quota as tenant A's admin; returns its id. */
export async function createQuota(request: APIRequestContext, input: QuotaInput): Promise<string> {
  const result = await postQuota(request, input);
  expect(result.status, `create node quota ${input.name}: ${JSON.stringify(result.body)}`).toBe(201);
  return resourceOf(result).id;
}

export function patchQuota(request: APIRequestContext, id: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, admin, 'PATCH', `/api/${NODE_QUOTAS}/${id}`, { data: { type: NODE_QUOTAS, id, attributes } });
}

export async function dropQuotas(request: APIRequestContext, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const result = await call(request, admin, 'DELETE', `/api/${NODE_QUOTAS}/${id}`);
    expect([204, 404], `clean up node quota ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

/** Sets (or clears, with `null`) `node`'s entitlement overrides as `client` (R13). */
export function setOverrides(request: APIRequestContext, client: Client, node: string, overrides: Record<string, unknown> | null): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/org-nodes/${node}`, {
    data: { type: 'org-nodes', id: node, attributes: { entitlementOverrides: overrides } },
  });
}

export async function clearOverrides(request: APIRequestContext, nodes: readonly string[]): Promise<void> {
  for (const node of nodes) {
    const result = await setOverrides(request, admin, node, null);
    expect([200, 404], `clear overrides of ${node}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}

/** A refusal's `meta` (R7). */
export function metaOf(result: ApiResult): Record<string, unknown> {
  const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
  const first = errors[0];
  return isRecord(first) && isRecord(first.meta) ? first.meta : {};
}

export interface Meter {
  readonly meter: string;
  readonly label?: string;
  readonly used: number;
  readonly direct: number;
  readonly limit?: number | null;
  readonly limitSource?: string;
  readonly periodStart?: string;
  readonly periodEnd?: string;
}

export function readUsage(request: APIRequestContext, client: Client, query: string): Promise<ApiResult> {
  return call(request, client, 'GET', `/api/${USAGE}${query}`);
}

export function metersOf(resource: Resource): Meter[] {
  const meters = resource.attributes.meters;
  return Array.isArray(meters) ? (meters as Meter[]) : [];
}

/** The one node's usage resource (R23, R24), as `client` reads it. */
export async function usageOf(request: APIRequestContext, client: Client, node: string): Promise<Resource> {
  const result = await readUsage(request, client, `?filter[orgNode][eq]=${node}`);
  expectStatus(result, 200);
  const rows = resourcesOf(result);
  expect(rows.map((row) => row.id), 'one resource, the node').toEqual([node]);
  return rows[0];
}

export function meterOf(resource: Resource, meter: string): Meter {
  const found = metersOf(resource).find((entry) => entry.meter === meter);
  expect(found, `meter ${meter} on ${resource.id}`).toBeDefined();
  return found as Meter;
}

/** Creates `count` records named `<prefix> n` at `node` as tenant A's admin. */
export async function fill(request: APIRequestContext, collection: Collection, prefix: string, node: string, count: number): Promise<string[]> {
  const ids: string[] = [];
  for (let n = 0; n < count; n += 1) {
    const result = await call(request, admin, 'POST', `/api/${collection.name}`, {
      data: {
        type: collection.name,
        attributes: { name: `${prefix} ${n}` },
        relationships: { orgNode: { data: { type: 'org-nodes', id: node } } },
      },
    });
    expect(result.status, `fill ${prefix} ${n}: ${JSON.stringify(result.body)}`).toBe(201);
    ids.push(resourceOf(result).id);
  }
  return ids;
}

export async function dropRecords(request: APIRequestContext, collection: Collection, ids: readonly string[]): Promise<void> {
  for (const id of ids) {
    const result = await call(request, admin, 'DELETE', `/api/${collection.name}/${id}`);
    expect([204, 404], `clean up record ${id}: ${JSON.stringify(result.body)}`).toContain(result.status);
  }
}
