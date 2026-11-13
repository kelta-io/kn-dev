/**
 * The conformance stub (kn-dev specs/p4/10-module-sdk.md C33–C35): kn-sdk-rust's `kn-module-stub`,
 * a module on `kn-module` with one of every capability, installed by URL into the stack under test.
 *
 * The stack reaches the stub through the module fixture: `proxy('/conformance-stub', upstream)`
 * forwards every request below that prefix, byte for byte, to the stub's own address
 * `CONFORMANCE_STUB_URL` (spec C35), so core trusts no new name or CA. The stub is started with
 * `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/conformance-stub`.
 *
 * What the stub was called with is read back through the API: every handler that has a principal
 * token writes one `conformance_stub_calls` record (`kind`, `key`, `idempotencyKey`, `detail`)
 * before it answers (spec C33). No case reads or prints a token.
 */
import type { APIRequestContext } from '@playwright/test';

import { type Client, call, isRecord, resourcesOf, show, until, type Resource } from './api';
import { awaitInstall, installVersion, noticesSettled, relatedId, uninstallQuietly, dropVersionQuietly } from './installs';
import type { ModuleFixture } from './module-fixture.mjs';
import { fetchVersion, storedOf } from './modules';
import { expect } from './test';

export const STUB_ID = 'conformance-stub';
export const STUB_PREFIX = `/${STUB_ID}`;
export const CALLS = 'conformance_stub_calls';
export const ITEMS = 'conformance_stub_items';
export const HOOK_CREDENTIAL = 'hook-secret';
export const HOOK_CREDENTIAL_TYPE = 'conformance-stub-hmac';
export const ROUTE_PERMISSION = 'CONFORMANCE_STUB__CALL';
export const PINGED = 'conformance-stub.pinged';
export const SOCKET_PROTOCOL = 'conformance-stub.v1';

/** The stub's own address (plain HTTP), or `null`: every case skips without it. */
export const stubUrl: string | null = process.env.CONFORMANCE_STUB_URL?.trim() || null;

/** The fixture's proxy (spec C35), when this fixture build has it. */
interface ProxyingFixture {
  proxy(prefix: string, upstream: string): string;
}

function hasProxy(fixture: ModuleFixture): fixture is ModuleFixture & ProxyingFixture {
  return typeof (fixture as unknown as Partial<ProxyingFixture>).proxy === 'function';
}

/** Why the stub cases cannot run here, or `null` when they can. */
export function stubUnavailable(fixture: ModuleFixture): string | null {
  if (stubUrl === null) return 'CONFORMANCE_STUB_URL is not set (spec p4/10 C35)';
  if (!hasProxy(fixture)) return 'the module fixture has no proxy yet (spec p4/10 C35)';
  return null;
}

/** Routes the stub's prefix to the stub; returns the manifest URL the stack fetches. */
export function proxyStub(fixture: ModuleFixture): string {
  if (stubUrl === null || !hasProxy(fixture)) throw new Error('stub unavailable');
  const base = fixture.proxy(STUB_PREFIX, stubUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}

export interface StubInstall {
  readonly installId: string;
  readonly versionId: string;
  readonly principalId: string;
}

/** Fetches the stub's version by URL and installs it with consent; waits until it is active. */
export async function installStub(request: APIRequestContext, client: Client, manifestUrl: string): Promise<StubInstall> {
  const versionId = storedOf(await fetchVersion(request, client, manifestUrl)).id;
  const installId = await installVersion(request, client, versionId);
  const install = await awaitInstall(request, client, installId, (a) => a.status === 'active' && noticesSettled(a));
  const principalId = relatedId(install, 'principal');
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  return { installId, versionId, principalId: principalId as string };
}

export async function removeStub(request: APIRequestContext, client: Client, install: StubInstall | null): Promise<void> {
  if (install === null) return;
  await uninstallQuietly(request, client, install.installId);
  await dropVersionQuietly(request, client, install.versionId);
}

/** One call the stub recorded. */
export interface StubCall {
  readonly id: string;
  readonly kind: string;
  readonly key: string;
  readonly idempotencyKey: string | null;
  readonly detail: Record<string, unknown>;
}

function stubCallOf(resource: Resource): StubCall {
  const a = resource.attributes;
  return {
    id: resource.id,
    kind: String(a.kind),
    key: String(a.key),
    idempotencyKey: typeof a.idempotencyKey === 'string' ? a.idempotencyKey : null,
    detail: isRecord(a.detail) ? a.detail : {},
  };
}

/** The stub's recorded calls of `kind` and `key`, oldest first; asserts 200. */
export async function stubCalls(request: APIRequestContext, client: Client, kind: string, key: string): Promise<StubCall[]> {
  const listed = await call(
    request,
    client,
    'GET',
    `/api/${CALLS}?filter[kind][eq]=${encodeURIComponent(kind)}&filter[key][eq]=${encodeURIComponent(key)}&sort=createdAt&page[size]=100`,
  );
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).map(stubCallOf);
}

/** Reads the stub's calls of `kind` and `key` until `accept` holds (default: one more than `after`). */
export async function awaitStubCalls(
  request: APIRequestContext,
  client: Client,
  kind: string,
  key: string,
  accept: (calls: StubCall[]) => boolean = (calls) => calls.length > 0,
  timeoutMs = 90_000,
): Promise<StubCall[]> {
  const found = await until(() => stubCalls(request, client, kind, key), accept, timeoutMs);
  expect(accept(found), `stub calls ${kind}/${key}: ${JSON.stringify(found.map((c) => c.detail))}`).toBe(true);
  return found;
}
