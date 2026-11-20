/**
 * Entitlements and member quotas (kn-dev specs/p4/13-billing-entitlements.md): core's
 * `user-entitlements` and `member-quotas` collections, and kn-billing's passes and maintenance job.
 *
 * A member quota (spec C5) caps how many rows of one collection each owner may own, with the limit
 * read from the owner's `user-entitlements` row, else the default row, else the quota's `default`
 * (spec C6). The cases count rows of a scratch collection whose owner is `createdBy`; each quota
 * counts only its case's own `label` (`where`), so cases never share rows.
 */
import { randomUUID } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, resourcesOf, show, until, uniqueName, type ApiResult, type Client, type Resource } from './api';
import { BILLING_ID, PLANS } from './billing';
import type { Scratch } from './principals';
import { expect } from './test';

export const USER_ENTITLEMENTS = 'user-entitlements';
export const MEMBER_QUOTAS = 'member-quotas';
export const PASSES = 'kn_billing_passes';
export const ENTITLEMENTS_PORT = 'kn-billing.entitlements';
export const MAINTENANCE_JOB = 'kn-billing-maintenance';
export const MAINTENANCE_TYPE = `${BILLING_ID}.maintenance`;

/** The final statuses of a job run (spec p3/01). */
const FINAL_RUN_STATUSES = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'TIMED_OUT', 'CANCELLED'];

/** A fresh entitlement key (spec C4's pattern). */
export function entitlementKey(): string {
  return `acc-${randomUUID().replace(/-/g, '').slice(0, 12)}`;
}

export interface MemberQuota {
  readonly collection: string;
  readonly entitlement: string;
  readonly default: number | null;
  readonly appliesTo?: readonly ('PORTAL' | 'INTERNAL')[];
  readonly where?: Record<string, unknown>;
  readonly message?: string;
}

/** `POST /api/member-quotas` as `client`; asserts nothing. */
export function postMemberQuota(request: APIRequestContext, client: Client, quota: MemberQuota): Promise<ApiResult> {
  const name = uniqueName('acc-mq').replace(/_/g, '-').toLowerCase().slice(0, 60);
  return create(request, client, `/api/${MEMBER_QUOTAS}`, MEMBER_QUOTAS, {
    name,
    label: `Acceptance ${name}`,
    collection: quota.collection,
    entitlement: quota.entitlement,
    default: quota.default,
    appliesTo: quota.appliesTo ?? ['INTERNAL'],
    ...(quota.where === undefined ? {} : { where: quota.where }),
    ...(quota.message === undefined ? {} : { message: quota.message }),
  });
}

/** Creates a member quota; asserts 201. */
export async function createMemberQuota(request: APIRequestContext, client: Client, quota: MemberQuota): Promise<Resource> {
  const created = await postMemberQuota(request, client, quota);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** Patches a member quota's attributes; asserts 200. */
export async function patchMemberQuota(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<void> {
  const patched = await call(request, client, 'PATCH', `/api/${MEMBER_QUOTAS}/${id}`, {
    data: { type: MEMBER_QUOTAS, id, attributes },
  });
  expect(patched.status, show(patched)).toBe(200);
}

/** Deletes a row; any outcome is accepted (cleanup). */
export async function dropRow(request: APIRequestContext, client: Client, collection: string, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/${collection}/${id}`);
}

/** Creates one row of the scratch collection as `client`; asserts nothing. */
export function addRow(request: APIRequestContext, client: Client, scratch: Scratch, label = uniqueName('row')): Promise<ApiResult> {
  return create(request, client, `/api/${scratch.name}`, scratch.name, { label });
}

/** Creates `n` rows; asserts each is 201; returns their ids. */
export async function addRows(request: APIRequestContext, client: Client, scratch: Scratch, n: number): Promise<string[]> {
  const ids: string[] = [];
  for (let i = 0; i < n; i += 1) {
    const made = await addRow(request, client, scratch);
    expect(made.status, show(made)).toBe(201);
    ids.push(resourceOf(made).id);
  }
  return ids;
}

/** Asserts `result` is spec C6's member-quota refusal for `quota` with `limit` and `used`. */
export function expectMemberQuotaExceeded(result: ApiResult, quota: Resource, limit: number, used: number, message?: string): void {
  expect(result.status, show(result)).toBe(409);
  const errors = isRecord(result.body) && Array.isArray(result.body.errors) ? result.body.errors : [];
  const error = errors.find((candidate): candidate is Record<string, unknown> => isRecord(candidate) && candidate.code === 'QUOTA_EXCEEDED');
  expect(error, show(result)).toBeDefined();
  const meta = isRecord(error?.meta) ? error.meta : {};
  expect(meta).toMatchObject({
    quota: quota.attributes.name,
    kind: 'member',
    entitlement: quota.attributes.entitlement,
    limit,
    used,
  });
  expect(typeof meta.owner).toBe('string');
  if (message !== undefined) expect(error?.detail).toBe(message);
}

/** Writes a `user-entitlements` row as `principal` (the writer); `user` null is the default row. Asserts nothing. */
export function writeEntitlements(
  request: APIRequestContext,
  principal: Client,
  user: string | null,
  values: Record<string, unknown>,
): Promise<ApiResult> {
  // `user` is a LOOKUP to `users` (spec p4/13 C1), so it is written as a relationship (spec p2/40 A10).
  return create(
    request,
    principal,
    `/api/${USER_ENTITLEMENTS}`,
    USER_ENTITLEMENTS,
    {
      values,
      source: user === null ? 'default' : 'subscription',
      computedAt: new Date().toISOString(),
    },
    user === null ? undefined : { user: { data: { type: 'users', id: user } } },
  );
}

/** The id the row's `user` relationship links to, or `null` for the default row. */
function relatedUserOf(row: Resource): string | null {
  const linkage = row.relationships?.user?.data;
  return isRecord(linkage) && typeof linkage.id === 'string' ? linkage.id : null;
}

/** The entitlement row of `user` (or the default row when `user` is null), or `null`; asserts 200. */
export async function entitlementRowOf(request: APIRequestContext, client: Client, user: string | null): Promise<Resource | null> {
  const filter = user === null ? 'filter[source][eq]=default' : `filter[user][eq]=${encodeURIComponent(user)}`;
  const read = await call(request, client, 'GET', `/api/${USER_ENTITLEMENTS}?${filter}&page[size]=10`);
  expect(read.status, show(read)).toBe(200);
  const rows = resourcesOf(read).filter((row) => user !== null || relatedUserOf(row) === null);
  expect(rows.length, `entitlement rows of ${user ?? 'the default'}`).toBeLessThanOrEqual(1);
  return rows[0] ?? null;
}

/** Reads the entitlement row until `accept` holds; asserts it and returns the last read. */
export async function awaitEntitlements(
  request: APIRequestContext,
  client: Client,
  user: string | null,
  accept: (row: Resource | null) => boolean,
  timeoutMs = 30_000,
): Promise<Resource | null> {
  const row = await until(() => entitlementRowOf(request, client, user), accept, timeoutMs);
  expect(accept(row), `entitlements of ${user ?? 'the default'}: ${JSON.stringify(row?.attributes ?? null)}`).toBe(true);
  return row;
}

/** The `values` of an entitlement row. */
export function valuesOf(row: Resource | null): Record<string, unknown> {
  const values = row?.attributes.values;
  return isRecord(values) ? values : {};
}

// ---------------------------------------------------------------------------------------------
// kn-billing plans and passes
// ---------------------------------------------------------------------------------------------

export interface EntitledPlan {
  readonly kind: 'default' | 'subscription' | 'pass';
  readonly entitlements: Record<string, unknown>;
  readonly passDurationDays?: number;
  readonly sortOrder?: number;
  /** `null` creates the plan without a price (a default plan). */
  readonly stripePriceId?: string | null;
}

/** `POST` a plan with entitlements as `client`; asserts nothing. */
export function postEntitledPlan(request: APIRequestContext, client: Client, plan: EntitledPlan): Promise<ApiResult> {
  const code = uniqueName('acc-plan').replace(/_/g, '-').toLowerCase();
  const price = plan.stripePriceId === undefined ? `price_${randomUUID().replace(/-/g, '').slice(0, 24)}` : plan.stripePriceId;
  return create(request, client, `/api/${PLANS}`, PLANS, {
    code,
    name: `Plan ${code}`,
    kind: plan.kind,
    active: true,
    entitlements: plan.entitlements,
    ...(plan.sortOrder === undefined ? {} : { sortOrder: plan.sortOrder }),
    ...(plan.passDurationDays === undefined ? {} : { passDurationDays: plan.passDurationDays }),
    ...(price === null ? {} : { stripePriceId: price }),
  });
}

/** Creates a plan with entitlements as `client`; asserts 201. */
export async function createEntitledPlan(request: APIRequestContext, client: Client, plan: EntitledPlan): Promise<Resource> {
  const created = await postEntitledPlan(request, client, plan);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** Patches a plan; asserts 200. */
export async function patchPlan(request: APIRequestContext, client: Client, id: string, attributes: Record<string, unknown>): Promise<void> {
  const patched = await call(request, client, 'PATCH', `/api/${PLANS}/${id}`, { data: { type: PLANS, id, attributes } });
  expect(patched.status, show(patched)).toBe(200);
}

export interface PassSession {
  readonly user: string;
  /** The pass plan; the session names it by record id (`knPlanId`, spec C15, C16) and by code. */
  readonly plan: Resource;
  readonly customer?: string;
  readonly paymentStatus?: 'paid' | 'unpaid' | 'no_payment_required';
  /** The session id (default: fresh). */
  readonly id?: string;
}

/** A payment-mode Checkout Session for a pass (spec C16). */
export function passSession(session: PassSession): Record<string, unknown> {
  return {
    id: session.id ?? `cs_test_${randomUUID().replace(/-/g, '').slice(0, 24)}`,
    object: 'checkout.session',
    mode: 'payment',
    status: 'complete',
    payment_status: session.paymentStatus ?? 'paid',
    created: Math.floor(Date.now() / 1000),
    client_reference_id: session.user,
    customer: session.customer ?? `cus_${randomUUID().replace(/-/g, '').slice(0, 24)}`,
    payment_intent: `pi_${randomUUID().replace(/-/g, '').slice(0, 24)}`,
    metadata: { knUserId: session.user, knPlanId: session.plan.id, knPlanCode: String(session.plan.attributes.code) },
  };
}

/** The passes of `session` (by its Stripe id); asserts 200. */
export async function passesOf(request: APIRequestContext, client: Client, sessionId: string): Promise<Resource[]> {
  const read = await call(request, client, 'GET', `/api/${PASSES}?filter[stripeCheckoutSessionId][eq]=${encodeURIComponent(sessionId)}`);
  expect(read.status, show(read)).toBe(200);
  return resourcesOf(read);
}

// ---------------------------------------------------------------------------------------------
// The maintenance job (spec C17)
// ---------------------------------------------------------------------------------------------

/** The packaged maintenance schedule (spec C17); asserts it exists. */
async function maintenanceSchedule(request: APIRequestContext, client: Client): Promise<Resource> {
  const schedules = await call(request, client, 'GET', `/api/scheduled-jobs?filter[name][eq]=${MAINTENANCE_JOB}`);
  expect(schedules.status, show(schedules)).toBe(200);
  const schedule = resourcesOf(schedules)[0];
  expect(schedule, 'the packaged maintenance schedule').toBeDefined();
  return schedule;
}

/** Turns the packaged maintenance schedule on or off (the tenant may, spec p4/04 C16); asserts 200. */
export async function setMaintenanceActive(request: APIRequestContext, client: Client, active: boolean): Promise<void> {
  const schedule = await maintenanceSchedule(request, client);
  const patched = await call(request, client, 'PATCH', `/api/scheduled-jobs/${schedule.id}`, {
    data: { type: 'scheduled-jobs', id: schedule.id, attributes: { active } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

/** Runs kn-billing's maintenance schedule now and waits until the run is final; returns it. */
export async function runMaintenance(request: APIRequestContext, client: Client): Promise<Resource> {
  const schedule = await maintenanceSchedule(request, client);
  const queued = await create(request, client, '/api/job-runs', 'job-runs', {}, {
    scheduledJob: { data: { type: 'scheduled-jobs', id: schedule.id } },
  });
  expect(queued.status, show(queued)).toBe(201);
  const runId = resourceOf(queued).id;
  const last = await until(
    () => call(request, client, 'GET', `/api/job-runs/${runId}`),
    (result) => result.status === 200 && FINAL_RUN_STATUSES.includes(String(resourceOf(result).attributes.status)),
    120_000,
  );
  const run = resourceOf(last);
  expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
  return run;
}
