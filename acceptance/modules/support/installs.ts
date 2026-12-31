/**
 * Installs, plans and applies of spec p4/03 (kn-dev specs/p4/03-install-consent.md). Not a test file.
 *
 * The install API: `tenant-modules` (C1; `PATCH {enabled}` enables and disables), the plan
 * `POST /api/tenant-module-plans` (C2: `200`, never stored, its id is its digest) and the apply
 * `POST /api/tenant-module-applies` (C3: the consent to one digest, `201` with the consent record).
 * An install by URL is two requests: the fetch of spec p4/01, then the plan of the stored version.
 *
 * `installFixtureModule`, `setInstallEnabled` and `uninstallModule` serve spec p4/02's cases (its
 * §6, the cases marked †): a module served from a fixture space, whose base URL is that space, so
 * the lifecycle notices (spec p4/03 C22) reach `{space}/lifecycle` and the case's handler answers
 * them. `verifyingModule` is p4/02's: a module that checks every call with the reference verifier
 * (./module-call.ts) and answers `401` on any failed check (M1–M12), or `200 {}` otherwise. The
 * fixture records every request, the refused ones included. `baseUrlOf` is the `aud` a module
 * served from a space expects.
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, errorsOf, isRecord, resourceOf, show, sleep, until, whileBusy, type ApiResult, type Client, type Resource } from './api';
import { assertionOf, jwksUrl, moduleIssuer, verifyCall, type JsonWebKey } from './module-call';
import type { FixtureHandler, FixtureResponse, FixtureSpace, ModuleFixture, RecordedRequest } from './module-fixture.mjs';
import { fetchVersion, publishModule, storedOf, VERSIONS, type Json, type ModuleOptions, type Published, type TreeFile } from './modules';

export const INSTALLS = '/api/tenant-modules';
export const PLANS = '/api/tenant-module-plans';
export const APPLIES = '/api/tenant-module-applies';

export type Operation = 'install' | 'upgrade' | 'uninstall';

/** What a plan or an apply is about (spec C2, Annex A). */
export interface PlanRequest {
  readonly operation: Operation;
  /** The stored version to install or upgrade to. */
  readonly versionId?: string;
  /** The install to upgrade or uninstall. */
  readonly installId?: string;
  /** Uninstall only (spec C28). */
  readonly removeData?: boolean;
}

/** One blocker or warning of a plan (spec C5). */
export interface Finding {
  readonly code: string;
  readonly detail?: string;
  readonly pointer?: string;
  readonly meta?: Record<string, unknown>;
}

function body(type: string, planned: PlanRequest, extra: Record<string, unknown>): unknown {
  const relationships: Record<string, unknown> = {};
  if (planned.versionId !== undefined) {
    relationships.moduleVersion = { data: { type: 'module-versions', id: planned.versionId } };
  }
  if (planned.installId !== undefined) {
    relationships.tenantModule = { data: { type: 'tenant-modules', id: planned.installId } };
  }
  const attributes: Record<string, unknown> = { operation: planned.operation, ...extra };
  if (planned.removeData !== undefined) attributes.removeData = planned.removeData;
  return { data: { type, attributes, relationships } };
}

/** `POST /api/tenant-module-plans`; asserts nothing. */
export function planOf(request: APIRequestContext, client: Client, planned: PlanRequest): Promise<ApiResult> {
  return call(request, client, 'POST', PLANS, body('tenant-module-plans', planned, {}));
}

/** `POST /api/tenant-module-applies` with `digest`; asserts nothing. */
export function applyOf(
  request: APIRequestContext,
  client: Client,
  planned: PlanRequest,
  digest: string,
  allowDestructive = false,
): Promise<ApiResult> {
  return call(request, client, 'POST', APPLIES, body('tenant-module-applies', planned, { planDigest: digest, allowDestructive }));
}

/** The attributes of a `200` plan. */
export function planAttributes(result: ApiResult): Record<string, unknown> {
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result).attributes;
}

/** A plan's digest, which is also its id (spec C2). */
export function digestOf(result: ApiResult): string {
  const planned = resourceOf(result);
  expect(planned.attributes.digest, show(result)).toBe(planned.id);
  return planned.id;
}

function findings(value: unknown): Finding[] {
  if (!Array.isArray(value)) return [];
  return value.filter((entry): entry is Finding => isRecord(entry) && typeof entry.code === 'string');
}

/** A plan's blockers. */
export function blockersOf(result: ApiResult): Finding[] {
  return findings(planAttributes(result).blockers);
}

/** A plan's warnings. */
export function warningsOf(result: ApiResult): Finding[] {
  return findings(planAttributes(result).warnings);
}

/** A record-valued member of a plan's attributes (`consent`, `package`). */
export function section(result: ApiResult, name: 'consent' | 'package'): Record<string, unknown> {
  const value = planAttributes(result)[name];
  expect(isRecord(value), show(result)).toBe(true);
  return value as Record<string, unknown>;
}

/** The steps of a plan's package section. */
export function stepsOf(result: ApiResult): Record<string, unknown>[] {
  const steps = section(result, 'package').steps;
  return Array.isArray(steps) ? steps.filter(isRecord) : [];
}

/**
 * Plans `planned`, expects no blocker, applies it; returns the apply's answer (`201`). A `503` with
 * `Retry-After` on either step is sent again (`whileBusy`): a setup step, not the case's assertion.
 */
export async function planAndApply(
  request: APIRequestContext,
  client: Client,
  planned: PlanRequest,
  allowDestructive = false,
): Promise<{ plan: ApiResult; applied: ApiResult }> {
  const plan = await whileBusy(() => planOf(request, client, planned));
  expect(blockersOf(plan), show(plan)).toEqual([]);
  const applied = await whileBusy(() => applyOf(request, client, planned, digestOf(plan), allowDestructive));
  expect(applied.status, show(applied)).toBe(201);
  return { plan, applied };
}

/** The install id of a committed apply (its `tenantModule` relationship, spec Annex A). */
export function installIdOf(applied: ApiResult): string {
  const id = relatedId(resourceOf(applied), 'tenantModule');
  expect(typeof id, show(applied)).toBe('string');
  return id as string;
}

/** Installs the stored version `versionId` with consent to its plan; returns the install's id. */
export async function installVersion(
  request: APIRequestContext,
  client: Client,
  versionId: string,
  allowDestructive = false,
): Promise<string> {
  const { applied } = await planAndApply(request, client, { operation: 'install', versionId }, allowDestructive);
  return installIdOf(applied);
}

/** `GET /api/tenant-modules/{id}`; asserts nothing. */
export function readInstall(request: APIRequestContext, client: Client, id: string): Promise<ApiResult> {
  return call(request, client, 'GET', `${INSTALLS}/${id}`);
}

/** Reads the install until `accept` holds its attributes (default 60 s); returns it. */
export async function awaitInstall(
  request: APIRequestContext,
  client: Client,
  id: string,
  accept: (attributes: Record<string, unknown>) => boolean,
  timeoutMs = 60_000,
): Promise<Resource> {
  const read = await until(
    () => readInstall(request, client, id),
    (result) => result.status === 200 && accept(resourceOf(result).attributes),
    timeoutMs,
  );
  expect(read.status, show(read)).toBe(200);
  const install = resourceOf(read);
  expect(accept(install.attributes), show(read)).toBe(true);
  return install;
}

/** Every notice the stack has sent so far has settled (spec C22). */
export function noticesSettled(attributes: Record<string, unknown>): boolean {
  return attributes.deliveredSequence === attributes.noticeSequence;
}

/** `PATCH {enabled}`; asserts nothing. */
export function patchEnabled(request: APIRequestContext, client: Client, id: string, enabled: boolean): Promise<ApiResult> {
  return call(request, client, 'PATCH', `${INSTALLS}/${id}`, {
    data: { type: 'tenant-modules', id, attributes: { enabled } },
  });
}

/** The id of a related resource of `resource`, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const related = resource.relationships?.[name];
  const data = isRecord(related) ? related.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

/**
 * Plans and applies an uninstall; any outcome is accepted (cleanup). A refusal other than a gone
 * install is written to stderr: a module left installed fails later suites (an entitlements writer
 * blocks the next one), and the run log is the only place its cause shows.
 */
export async function uninstallQuietly(
  request: APIRequestContext,
  client: Client,
  installId: string | null,
  removeData = true,
): Promise<void> {
  if (installId === null) return;
  const planned: PlanRequest = { operation: 'uninstall', installId, removeData };
  const plan = await planOf(request, client, planned);
  if (plan.status !== 200) {
    if (plan.status !== 404) console.warn(`cleanup: uninstall plan of ${installId}: ${show(plan)}`);
    return;
  }
  const applied = await applyOf(request, client, planned, resourceOf(plan).id, true);
  if (applied.status >= 300) console.warn(`cleanup: uninstall apply of ${installId}: ${show(applied)}`);
}

/** Deletes a stored version; any outcome is accepted (cleanup, after its uninstall). */
export async function dropVersionQuietly(request: APIRequestContext, client: Client, versionId: string | null): Promise<void> {
  if (versionId !== null) await call(request, client, 'DELETE', `${VERSIONS}/${versionId}`);
}

// ---------------------------------------------------------------------------------------------
// Lifecycle notices (spec C22, Annex C)
// ---------------------------------------------------------------------------------------------

/** One lifecycle notice the module received. */
export interface Notice {
  readonly event: string;
  readonly sequence: number;
  readonly installId: string;
  readonly version: string;
  readonly fromVersion: string | null;
  /** `Kn-Access-Token`, or null. */
  readonly token: string | null;
  readonly idempotencyKey: string | null;
  readonly request: RecordedRequest;
}

/** The notices `space` received, oldest first (the path `{space}/lifecycle`). */
export function noticesOf(space: FixtureSpace): Notice[] {
  const path = `${space.prefix}lifecycle`;
  const notices: Notice[] = [];
  for (const received of space.requests()) {
    if (received.method !== 'POST' || received.path !== path) continue;
    let parsed: unknown = null;
    try {
      parsed = JSON.parse(received.body.toString('utf8'));
    } catch {
      parsed = null;
    }
    if (!isRecord(parsed)) continue;
    notices.push({
      event: String(parsed.event),
      sequence: Number(parsed.sequence),
      installId: String(parsed.installId),
      version: String(parsed.version),
      fromVersion: typeof parsed.fromVersion === 'string' ? parsed.fromVersion : null,
      token: received.headers['kn-access-token'] ?? null,
      idempotencyKey: received.headers['idempotency-key'] ?? null,
      request: received,
    });
  }
  return notices;
}

/** Waits until `space` has received a notice that `accept` takes (default 60 s); returns it. */
export async function awaitNotice(space: FixtureSpace, accept: (notice: Notice) => boolean, timeoutMs = 60_000): Promise<Notice> {
  const found = await until(
    async () => noticesOf(space).find(accept) ?? null,
    (notice) => notice !== null,
    timeoutMs,
  );
  expect(found, `no matching notice at ${space.prefix}lifecycle`).not.toBeNull();
  return found as Notice;
}

/** A module that acknowledges every notice: `200 {}`. */
export const ACKNOWLEDGE: FixtureResponse = { status: 200, body: '{}', contentType: 'application/json' };

// ---------------------------------------------------------------------------------------------
// The fixture module (spec p4/02 §6)
// ---------------------------------------------------------------------------------------------

/** What a principal's service profile is granted on one collection (spec p4/02 C15a `objects`). */
export interface ObjectGrant {
  readonly collection: string;
  readonly actions: readonly ('read' | 'create' | 'edit' | 'delete')[];
}

export interface InstallOptions {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** The object grants the admin consents to. `API_ACCESS` is always granted (spec p4/02 C15). */
  readonly grants: readonly ObjectGrant[];
  /** Answers every notice the stack sends to the module (default: `200 {}`). */
  readonly onCall?: FixtureHandler;
  /** System permissions the admin consents to besides `API_ACCESS` (spec p4/02 C15a `system`). */
  readonly system?: readonly string[];
  /** Package files besides `package.json` (spec p4/06: `module-routes.json`). */
  readonly packageFiles?: readonly TreeFile[];
  /** The module id (default: a fresh `acc-…`). */
  readonly id?: string;
  /**
   * The manifest's `actions` (spec p4/01 Annex A). A package `flow-tools` row needs a matching
   * entry, else the plan refuses it as `MODULE_TOOL_UNDECLARED` (spec p4/04).
   */
  readonly actions?: readonly { readonly key: string }[];
}

export interface FixtureInstall {
  readonly installId: string;
  /** The module's id: its routes live under `/{slug}/modules/{moduleId}` (spec p4/06). */
  readonly moduleId: string;
  /** The install's `SERVICE` user (spec p4/02 C14). */
  readonly principalId: string;
  /** The fixture space the module is served from. */
  readonly space: FixtureSpace;
  /** The stored version it installed (deleted with the install). */
  readonly versionId: string;
}

/** The module's base URL as the platform stores it, normalized (spec p4/02 C9): the assertion's `aud`. */
export function baseUrlOf(space: FixtureSpace): string {
  return space.url('').replace(/\/+$/, '');
}

/** The manifest's `permissions` for `grants` (spec p4/02 C15a). */
export function permissionsOf(grants: readonly ObjectGrant[], system: readonly string[] = []): Json {
  return {
    ...(system.length === 0 ? {} : { system: [...system] }),
    objects: grants.map((grant) => ({ collection: grant.collection, actions: [...grant.actions] })),
  };
}

/** Publishes a module version served from `space` with `space` as its base URL. */
export function publishWithBaseUrl(fixture: ModuleFixture, space: FixtureSpace, options: ModuleOptions = {}): Published {
  const transform = options.manifest;
  return publishModule(fixture, {
    ...options,
    space: options.space ?? fixture.space(options.label ?? 'module-files'),
    manifest: (manifest) => {
      const based = { ...manifest, baseUrl: baseUrlOf(space) };
      return transform === undefined ? based : transform(based);
    },
  });
}

/** Fetches `published` into tenant A's store (spec p4/01 C16); returns the stored version's id. */
export async function storeVersion(request: APIRequestContext, client: Client, published: Published): Promise<string> {
  // The content-addressed fetch is idempotent (p4/01 R10). Edge may refuse admission
  // while the principal snapshot converges, including a 503 without Retry-After.
  // Retry that refusal only during fixture setup and still require a fresh 201.
  const deadline = Date.now() + 30_000;
  let result = await fetchVersion(request, client, published.url);
  while (result.status === 503 && Date.now() < deadline) {
    const errors = errorsOf(result);
    if (errors.length !== 1 || errors[0].code !== 'SERVICE_UNAVAILABLE') break;
    const seconds = Number(result.headers['retry-after']);
    await sleep(Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 250);
    result = await fetchVersion(request, client, published.url);
  }
  return storedOf(result).id;
}

/** Installs a module whose base URL is `options.space`, by URL, with consent to `options.grants`; waits until it is active. */
export async function installFixtureModule(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  options: InstallOptions,
): Promise<FixtureInstall> {
  options.space.serve('lifecycle', options.onCall ?? ACKNOWLEDGE);
  const published = publishWithBaseUrl(fixture, options.space, {
    id: options.id,
    packageFiles: options.packageFiles,
    manifest: (manifest) => ({
      ...manifest,
      permissions: permissionsOf(options.grants, options.system),
      ...(options.actions === undefined ? {} : { actions: options.actions }),
    }),
  });
  const versionId = await storeVersion(request, client, published);
  const installId = await installVersion(request, client, versionId);
  const install = await awaitInstall(request, client, installId, (a) => a.status === 'active' && noticesSettled(a));
  const principalId = relatedId(install, 'principal');
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  return { installId, moduleId: published.id, principalId: principalId as string, space: options.space, versionId };
}

/** Enables or disables an install, and waits until the API reports it and its notice settled. */
export async function setInstallEnabled(
  request: APIRequestContext,
  client: Client,
  install: FixtureInstall,
  enabled: boolean,
): Promise<void> {
  const changed = await patchEnabled(request, client, install.installId, enabled);
  expect(changed.status, show(changed)).toBe(200);
  await awaitInstall(
    request,
    client,
    install.installId,
    (a) => a.status === (enabled ? 'active' : 'disabled') && noticesSettled(a),
  );
}

/** Uninstalls and deletes the stored version; any outcome is accepted (cleanup). */
export async function uninstallModule(
  request: APIRequestContext,
  client: Client,
  install: FixtureInstall | null,
): Promise<void> {
  if (install === null) return;
  await uninstallQuietly(request, client, install.installId);
  await dropVersionQuietly(request, client, install.versionId);
}

/**
 * A module that runs M1–M12 on every call to `space`: `401` on a failed check, `200 {}` otherwise.
 * One instance per install: it keeps the `jti`s it admitted (M12) and refetches the JWKS on an
 * unknown `kid` (M3).
 */
export function verifyingModule(fixture: ModuleFixture, space: FixtureSpace): FixtureHandler {
  const seen = new Set<string>();
  let keys: JsonWebKey[] = [];
  async function refresh(): Promise<void> {
    const response = await fetch(jwksUrl());
    if (response.ok) {
      const body = (await response.json()) as { keys?: JsonWebKey[] };
      keys = Array.isArray(body.keys) ? body.keys : [];
    }
  }
  return async (received): Promise<FixtureResponse> => {
    if (assertionOf(received) === null) return { status: 401 };
    const context = () => ({ issuer: moduleIssuer(), audience: baseUrlOf(space), origin: fixture.origin, keys, seen });
    let verdict = verifyCall(received, context());
    if (!verdict.ok && verdict.check === 'M3') {
      await refresh();
      verdict = verifyCall(received, context());
    }
    return verdict.ok ? ACKNOWLEDGE : { status: 401 };
  };
}
