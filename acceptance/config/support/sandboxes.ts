/**
 * Sandboxes as a client sees them (kn-dev spec p6/03): create, wait, refresh plans and refreshes,
 * archive. Not a test file. Draft: the routes are the spec's §1 → Routes, and the implementer may
 * correct a helper in the slice's PR with its spec.
 */
import { expect, type APIRequestContext } from '@playwright/test';
import { admin, attributesOf, call, isRecord, resourceId, show, type ApiResult, type Client } from './api';
import { planOf, type Plan } from './tree';

export const SANDBOXES = '/api/admin/sandboxes';

/** A second tenant admin of API_BASE_URL's tenant, who holds MANAGE_SANDBOXES but owns no sandbox: SECOND_ADMIN_TOKEN. */
const secondToken = (process.env.SECOND_ADMIN_TOKEN ?? '').trim();
export const secondAdmin: Client | null = secondToken === '' ? null : { label: 'second tenant admin', base: admin.base, token: secondToken };

/** How long a provision or an archive run may take on a test stack (the job type's timeout is 900 s). */
export const SETTLE_MS = 180_000;

export interface Sandbox {
  readonly id: string;
  readonly name: string;
  readonly attributes: Record<string, unknown>;
}

/** A sandbox name no other run uses: a slug suffix of lower-case letters, digits and single hyphens. */
export function sandboxName(prefix = 'acc'): string {
  return `${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}`;
}

export function createRaw(
  request: APIRequestContext,
  attributes: Record<string, unknown>,
  client: Client = admin,
): Promise<ApiResult> {
  return call(request, 'POST', SANDBOXES, { data: { type: 'sandboxes', attributes } }, client);
}

/** Creates a sandbox and returns its row as the create answered it (`PROVISIONING`). */
export async function createSandbox(
  request: APIRequestContext,
  attributes: Record<string, unknown> = {},
  client: Client = admin,
): Promise<Sandbox> {
  const name = typeof attributes.name === 'string' ? attributes.name : sandboxName();
  const created = await createRaw(request, { name, ...attributes }, client);
  expect(created.status, show(created)).toBe(201);
  return { id: resourceId(created), name, attributes: attributesOf(created) };
}

export async function readSandbox(request: APIRequestContext, id: string, client: Client = admin): Promise<Sandbox> {
  const result = await call(request, 'GET', `${SANDBOXES}/${id}`, undefined, client);
  expect(result.status, show(result)).toBe(200);
  const attributes = attributesOf(result);
  return { id, name: String(attributes.name), attributes };
}

/** Reads the row until its status is one of `statuses`, or fails after SETTLE_MS. */
export async function until(
  request: APIRequestContext,
  id: string,
  statuses: readonly string[],
  client: Client = admin,
): Promise<Sandbox> {
  const deadline = Date.now() + SETTLE_MS;
  let last = await readSandbox(request, id, client);
  while (!statuses.includes(String(last.attributes.status)) && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    last = await readSandbox(request, id, client);
  }
  expect(statuses, `status ${String(last.attributes.status)}, failure ${JSON.stringify(last.attributes.failure)}`).toContain(
    String(last.attributes.status),
  );
  return last;
}

/** Creates a sandbox and waits until it is `ACTIVE`. */
export async function activeSandbox(
  request: APIRequestContext,
  attributes: Record<string, unknown> = {},
  client: Client = admin,
): Promise<Sandbox> {
  const created = await createSandbox(request, attributes, client);
  return until(request, created.id, ['ACTIVE'], client);
}

export function refreshPlanRaw(request: APIRequestContext, id: string, client: Client = admin): Promise<ApiResult> {
  return call(request, 'POST', `${SANDBOXES}/${id}/refresh-plans`, { data: { type: 'sandbox-refresh-plans', attributes: {} } }, client);
}

/** The plan of a refresh, with spec p2/31's attributes and the sandbox's own (`rebound`, `excludedTypes`, `excludedSettings`). */
export async function refreshPlan(request: APIRequestContext, id: string, client: Client = admin): Promise<Plan> {
  return planOf(await refreshPlanRaw(request, id, client));
}

export function refreshRaw(
  request: APIRequestContext,
  id: string,
  attributes: Record<string, unknown>,
  client: Client = admin,
): Promise<ApiResult> {
  return call(request, 'POST', `${SANDBOXES}/${id}/refreshes`, { data: { type: 'sandbox-refreshes', attributes } }, client);
}

/** What a refresh repeats of its plan. */
export function confirming(planned: Plan, allowDestructive = false): Record<string, unknown> {
  return {
    planDigest: planned.digest,
    touchesAdministrators: planned.attributes.touchesAdministrators === true,
    allowDestructive,
  };
}

export function archiveRaw(request: APIRequestContext, id: string, client: Client = admin): Promise<ApiResult> {
  return call(request, 'POST', `${SANDBOXES}/${id}/archives`, { data: { type: 'sandbox-archives', attributes: {} } }, client);
}

/** Archives a sandbox whatever state a case left it in, and waits until it is `ARCHIVED`. */
export async function archive(request: APIRequestContext, id: string): Promise<void> {
  const settled = await until(request, id, ['ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED']);
  if (settled.attributes.status === 'ACTIVE' || settled.attributes.status === 'FAILED') {
    const result = await archiveRaw(request, id);
    expect(result.status, show(result)).toBe(202);
  }
  await until(request, id, ['ARCHIVED']);
}

/** The `rebound` entries of a refresh plan. */
export function reboundOf(planned: Plan): { type: string; key: string; path: string }[] {
  const rebound = planned.attributes.rebound;
  return (Array.isArray(rebound) ? rebound.filter(isRecord) : []).map((entry) => ({
    type: String(entry.type),
    key: String(entry.key),
    path: String(entry.path),
  }));
}

/** The caller's own email, from `GET /api/me`. */
export async function ownEmail(request: APIRequestContext, client: Client = admin): Promise<string> {
  const me = await call(request, 'GET', '/api/me', undefined, client);
  expect(me.status, show(me)).toBe(200);
  return String(attributesOf(me).email);
}
