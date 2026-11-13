/**
 * P4.07 helpers: fixture modules that provide and require ports, port calls through core, and
 * kn-notify's email log and templates (spec kn-dev/specs/p4/07-ports-notify.md). Not a test file.
 * Tokens are never printed: every token a case sends is registered as a run secret.
 *
 * A port call reaches a provider at `{base URL}/ports/{port}/{op}` (spec C7), so a case serves that
 * path in the provider's space. The requirer calls `POST /api/port-calls` as its principal, with
 * the token its `installed` notice carried (spec C8).
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, resourcesOf, show, uniqueName, type ApiResult, type Client, type Resource } from './api';
import {
  ACKNOWLEDGE,
  awaitInstall,
  awaitNotice,
  installVersion,
  noticesSettled,
  permissionsOf,
  publishWithBaseUrl,
  relatedId,
  storeVersion,
  type FixtureInstall,
} from './installs';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from './module-fixture.mjs';
import { moduleId, type Json, type Published, type TreeFile } from './modules';
import { principalClient } from './principals';

export const PORT_CALLS = '/api/port-calls';
export const NOTIFY_SEND = 'kn-notify.send';
export const TEMPLATES = '/api/message-templates';
export const MESSAGES = '/api/notify/email-messages';
/** `notify.modules.max-sends-per-hour` (spec C22). */
export const MODULE_MAIL_CAP = 'notify.modules.max-sends-per-hour';

/** One operation of a provided port (spec C1). */
export interface PortOperation {
  readonly op: string;
  readonly timeoutMs?: number;
}

/** One `provides[]` entry (spec C1). */
export interface ProvidedPort {
  readonly port: string;
  readonly version: number;
  readonly description?: string;
  readonly operations: readonly PortOperation[];
}

/** One `requires[]` entry (spec C1). */
export interface RequiredPort {
  readonly port: string;
  readonly version: number;
  readonly optional?: boolean;
}

/** What a case's module declares. */
export interface PortModule {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** The module id (default: a fresh `acc-…`). */
  readonly id?: string;
  readonly version?: string;
  readonly provides?: readonly ProvidedPort[];
  readonly requires?: readonly RequiredPort[];
  /** Package files besides `package.json`. */
  readonly packageFiles?: readonly TreeFile[];
}

/** Publishes the module `declared` describes, its base URL at `declared.space`. */
export function publishPorts(fixture: ModuleFixture, declared: PortModule): Published {
  return publishWithBaseUrl(fixture, declared.space, {
    id: declared.id ?? moduleId(),
    version: declared.version,
    packageFiles: declared.packageFiles,
    manifest: (manifest) => ({
      ...manifest,
      permissions: permissionsOf([]),
      ...(declared.provides !== undefined ? { provides: declared.provides } : {}),
      ...(declared.requires !== undefined ? { requires: declared.requires } : {}),
    }),
  });
}

/** Installs the module `declared` describes by URL, with consent; waits until it is active. */
export async function installPorts(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  declared: PortModule,
): Promise<FixtureInstall> {
  declared.space.serve('lifecycle', ACKNOWLEDGE);
  const published = publishPorts(fixture, declared);
  const versionId = await storeVersion(request, client, published);
  const installId = await installVersion(request, client, versionId);
  const install = await awaitInstall(request, client, installId, (a) => a.status === 'active' && noticesSettled(a));
  const principalId = relatedId(install, 'principal');
  expect(principalId, `install ${installId} names no principal`).not.toBeNull();
  return { installId, moduleId: published.id, principalId: principalId as string, space: declared.space, versionId };
}

/** A port in `id`'s namespace (spec C1): `<id>.<name>`. */
export function portOf(id: string, name = 'lookup'): string {
  return `${id}.${name}`;
}

/** The principal of an install, from the token its `installed` notice carried. */
export async function principalFor(client: Client, space: FixtureSpace): Promise<Client> {
  const notice = await awaitNotice(space, (candidate) => candidate.event === 'installed');
  expect(notice.token, 'the installed notice carries Kn-Access-Token').not.toBeNull();
  return principalClient(client.base, notice.token as string);
}

/** The port calls of `port`/`op` that `space` received, oldest first. */
export function portCallsOf(space: FixtureSpace, port: string, op: string): RecordedRequest[] {
  const path = `${space.prefix}ports/${port}/${op}`;
  return space.requests().filter((received) => received.method === 'POST' && received.path === path);
}

/** Serves `port`/`op` in `space` with a JSON `body` and `status` (default 200). */
export function servePort(space: FixtureSpace, port: string, op: string, body: unknown, status = 200, delayMs?: number): void {
  space.serve(`ports/${port}/${op}`, {
    status,
    contentType: 'application/json',
    body: typeof body === 'string' ? body : JSON.stringify(body),
    ...(delayMs === undefined ? {} : { delayMs }),
  });
}

/** What a port call asks (spec C8). */
export interface PortCall {
  readonly port: string;
  readonly op: string;
  readonly input: unknown;
  readonly idempotencyKey?: string;
  readonly timeoutMs?: number;
}

/** `POST /api/port-calls` as `principal`; asserts nothing. */
export function callPort(request: APIRequestContext, principal: Client, asked: PortCall): Promise<ApiResult> {
  const attributes: Record<string, unknown> = { port: asked.port, op: asked.op, input: asked.input };
  if (asked.idempotencyKey !== undefined) attributes.idempotencyKey = asked.idempotencyKey;
  if (asked.timeoutMs !== undefined) attributes.timeoutMs = asked.timeoutMs;
  return create(request, principal, PORT_CALLS, 'port-calls', attributes);
}

/** The attributes of a `201` port call (asserts the status). */
export function outcomeOf(result: ApiResult): Record<string, unknown> {
  expect(result.status, show(result)).toBe(201);
  return resourceOf(result).attributes;
}

/** A received call's JSON body, or `{}`. */
export function bodyOf(received: RecordedRequest): Json {
  try {
    const parsed: unknown = JSON.parse(received.body.toString('utf8'));
    return isRecord(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

// ---------------------------------------------------------------------------------------------
// kn-notify: templates and the email log (specs p2/07, p3/10)
// ---------------------------------------------------------------------------------------------

/** A recipient no other case and no other run uses. */
export function freshRecipient(): string {
  return `${uniqueName('acc-p407').replace(/_/g, '-')}@example.com`;
}

/** A template key in `namespace` that no other case uses (spec p2/07's key grammar). */
export function freshKey(namespace = 'acc'): string {
  return `${namespace}.${uniqueName('p407').replace(/-/g, '_').toLowerCase()}`;
}

/** Creates a tenant template `key` with one required string variable `name`; returns its id. */
export async function createTemplate(request: APIRequestContext, client: Client, key: string): Promise<string> {
  const created = await create(request, client, TEMPLATES, 'message-templates', {
    key,
    locale: 'en',
    name: `Acceptance ${key}`,
    subject: 'Hello {{ name }}',
    html: '<p>Hello {{ name }}</p>',
    variables: { type: 'object', properties: { name: { type: 'string' } }, required: ['name'] },
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** Deletes a template; any status is accepted (cleanup). */
export async function deleteTemplate(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `${TEMPLATES}/${id}`);
}

/** One `email-messages` resource (asserts 200). */
export async function message(request: APIRequestContext, client: Client, id: string): Promise<Resource> {
  const result = await call(request, client, 'GET', `${MESSAGES}/${id}`);
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result);
}

/** The messages of the log `query` selects (asserts 200). */
export async function messages(request: APIRequestContext, client: Client, query: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `${MESSAGES}?${query}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/**
 * The tenant's module mail created in the last hour (spec C22's cap counts every non-system caller
 * together): every page of `filter[source]=module`, newest first, until a message is older.
 */
export async function moduleMailInLastHour(request: APIRequestContext, client: Client): Promise<number> {
  const since = Date.now() - 3_600_000;
  let counted = 0;
  for (let page = 1; ; page += 1) {
    const listed = await messages(request, client, `filter[source]=module&sort=-createdAt&page[size]=100&page[number]=${page}`);
    for (const item of listed) {
      if (Date.parse(String(item.attributes.createdAt)) < since) return counted;
      counted += 1;
    }
    if (listed.length < 100) return counted;
  }
}

/** The `send` input of `kn-notify.send` v1 (spec C22). */
export function sendInput(to: string, templateKey: string, variables: Json = { name: 'Ada' }): Json {
  return { to, templateKey, variables };
}

/** The tenant-scope value stored for `key`: its id, or null. */
async function storedTenantValue(request: APIRequestContext, client: Client, key: string): Promise<string | null> {
  const result = await call(request, client, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  const row = resourcesOf(result).find((item) => item.attributes.key === key && item.attributes.scope === 'tenant');
  return row === undefined ? null : row.id;
}

/** Stores `value` for `key` at tenant scope; returns the stored row's id. */
export async function writeTenantSetting(request: APIRequestContext, client: Client, key: string, value: unknown): Promise<string> {
  const id = await storedTenantValue(request, client, key);
  const result =
    id === null
      ? await call(request, client, 'POST', '/api/admin/setting-values', {
          data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } },
        })
      : await call(request, client, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(id)}`, {
          data: { type: 'setting-values', id, attributes: { value } },
        });
  expect([200, 201], show(result)).toContain(result.status);
  return resourceOf(result).id;
}

/** Deletes a tenant setting value; any status is accepted (cleanup). */
export async function deleteTenantSetting(request: APIRequestContext, client: Client, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(id)}`);
}
