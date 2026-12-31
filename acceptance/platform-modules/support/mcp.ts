/**
 * kn-mcp's endpoint and its install (kn-dev specs/p5/14-mcp.md). Not a test file.
 *
 * The endpoint is the module route `{base}/modules/kn-mcp` (spec C6), and `/admin` below it for the
 * tools that change the workspace's setup (spec p8/41 R14; `onAdmin`): MCP Streamable HTTP,
 * stateless, in the 2025 revisions and 2026-07-28 (spec p8/12; `modernSend`). A `POST` of a JSON-RPC request answers `200 text/event-stream` with one
 * `message` event holding the response (C8); `post` parses it. Every bearer token sent is in the
 * run's secret inventory (support/run-secrets.ts).
 *
 * `ensureInstalled` installs kn-mcp in the client's tenant through the install API (spec p4/03:
 * plan, then apply with the plan's digest) when the gate's fixture did not (spec C22).
 */
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, resourceOf, resourcesOf, show, type ApiResult, type Client } from './api';
import { registerSecret } from './run-secrets';

export const MODULE_ID = 'kn-mcp';
export const PROTOCOL = '2025-11-25';
/** The 2026 revision (spec p8/12): no handshake, the version on every request. */
export const MODERN = '2026-07-28';
export const META_VERSION = 'io.modelcontextprotocol/protocolVersion';
export const META_CAPABILITIES = 'io.modelcontextprotocol/clientCapabilities';
export const META_SERVER_INFO = 'io.modelcontextprotocol/serverInfo';
export const ACCEPT = 'application/json, text/event-stream';

/** A client whose calls go to one of kn-mcp's two addresses (spec p8/41 R14). */
export interface McpClient extends Client {
  /** `admin`: the workspace's setup. Default: the user address, for everyday work. */
  readonly address?: 'user' | 'admin';
}

/** `client` at the admin address: config, checks, admin and module-setup tools (spec p8/41 R15). */
export function onAdmin(client: Client): McpClient {
  return { ...client, address: 'admin' };
}

/** The endpoint's URL for `client`'s tenant and address. */
export function endpoint(client: McpClient): string {
  return `${client.base}/modules/${MODULE_ID}${client.address === 'admin' ? '/admin' : ''}`;
}

export interface McpAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  /** The raw body text. */
  readonly text: string;
  /** The JSON-RPC message: the one SSE event's data, or the JSON body of an HTTP refusal; null when the body is empty. */
  readonly message: Record<string, unknown> | null;
}

/** The `data` of every event of an SSE body, parsed, in order. */
export function sseMessages(text: string): Record<string, unknown>[] {
  return text
    .split(/\r?\n\r?\n/)
    .filter((block) => block.split(/\r?\n/).some((line) => line.startsWith('data:')))
    .map((block) => {
      const data = block
        .split(/\r?\n/)
        .filter((line) => line.startsWith('data:'))
        .map((line) => line.slice(5).replace(/^ /, ''))
        .join('\n');
      const parsed: unknown = JSON.parse(data);
      return isRecord(parsed) ? parsed : {};
    });
}

/** The `data` of the one `message` event of an SSE body, parsed; null when there is none. */
function sseMessage(text: string): Record<string, unknown> | null {
  const events = sseMessages(text);
  expect(events.length, `one SSE event in: ${text}`).toBeLessThanOrEqual(1);
  return events[0] ?? null;
}

export interface SendOptions {
  readonly method?: 'GET' | 'POST' | 'DELETE';
  /** The bearer token; `null` sends none. Default: the client's. */
  readonly token?: string | null;
  readonly accept?: string;
  readonly contentType?: string;
  /** `MCP-Protocol-Version`; `null` sends none. Default: PROTOCOL. */
  readonly protocolVersion?: string | null;
  readonly endpointOf?: McpClient;
  /** More request headers (the 2026 `Mcp-Method` and `Mcp-Name`). */
  readonly headers?: Record<string, string>;
  /**
   * An event stream may carry more than one event (a 2026 `subscriptions/listen`, spec p8/12 C12):
   * the message is then the last one. Default: exactly one is asserted.
   */
  readonly manyEvents?: boolean;
}

/** One HTTP call to the endpoint with `body` as text; asserts nothing. */
export async function send(request: APIRequestContext, client: McpClient, body: string | undefined, options: SendOptions = {}): Promise<McpAnswer> {
  const headers: Record<string, string> = { Accept: options.accept ?? ACCEPT };
  const token = options.token === undefined ? client.token : options.token;
  if (token !== null && token !== '') headers.Authorization = `Bearer ${registerSecret(token)}`;
  if (body !== undefined) headers['Content-Type'] = options.contentType ?? 'application/json';
  const version = options.protocolVersion === undefined ? PROTOCOL : options.protocolVersion;
  if (version !== null) headers['MCP-Protocol-Version'] = version;
  Object.assign(headers, options.headers ?? {});
  const response = await request.fetch(endpoint(options.endpointOf ?? client), {
    method: options.method ?? 'POST',
    headers,
    // A Buffer goes as is: Playwright JSON-encodes a string `data` that does not parse under a
    // JSON content type, which would turn a malformed or empty body into a valid JSON string.
    data: body === undefined ? undefined : Buffer.from(body, 'utf8'),
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  const text = await response.text();
  const responseHeaders = response.headers();
  let message: Record<string, unknown> | null = null;
  if (text.trim() !== '') {
    if ((responseHeaders['content-type'] ?? '').startsWith('text/event-stream')) {
      message = options.manyEvents === true ? (sseMessages(text).at(-1) ?? null) : sseMessage(text);
    } else {
      try {
        const parsed: unknown = JSON.parse(text);
        message = isRecord(parsed) ? parsed : null;
      } catch {
        message = null;
      }
    }
  }
  return { status: response.status(), headers: responseHeaders, text, message };
}

let nextId = 1;

/** One JSON-RPC request; asserts the `200` event stream and returns the response message. */
export async function rpc(
  request: APIRequestContext,
  client: McpClient,
  method: string,
  params?: Record<string, unknown>,
  options: SendOptions = {},
): Promise<Record<string, unknown>> {
  const id = nextId++;
  const message: Record<string, unknown> = { jsonrpc: '2.0', id, method };
  if (params !== undefined) message.params = params;
  const answer = await send(request, client, JSON.stringify(message), options);
  expect(answer.status, `${method}: ${answer.status} ${answer.text}`).toBe(200);
  expect(answer.headers['content-type'] ?? '', answer.text).toMatch(/^text\/event-stream/);
  expect(answer.message, answer.text).not.toBeNull();
  const response = answer.message as Record<string, unknown>;
  expect(response.jsonrpc).toBe('2.0');
  expect(response.id).toBe(id);
  return response;
}

/** The `result` of a successful JSON-RPC response. */
export function resultOf(response: Record<string, unknown>): Record<string, unknown> {
  expect(response.error, JSON.stringify(response)).toBeUndefined();
  expect(isRecord(response.result), JSON.stringify(response)).toBe(true);
  return response.result as Record<string, unknown>;
}

/** The `error` of a failed JSON-RPC response. */
export function rpcErrorOf(response: Record<string, unknown> | null): { code: number; message: string } {
  expect(response).not.toBeNull();
  const error = (response as Record<string, unknown>).error;
  expect(isRecord(error), JSON.stringify(response)).toBe(true);
  return error as { code: number; message: string };
}

export function initializeParams(protocolVersion = PROTOCOL): Record<string, unknown> {
  return { protocolVersion, capabilities: {}, clientInfo: { name: 'kn-acceptance', version: '1.0.0' } };
}

/** A 2026 request's `_meta` (spec p8/12 C3): the version and the client's capabilities. */
export function modernMeta(capabilities: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    [META_VERSION]: MODERN,
    [META_CAPABILITIES]: capabilities,
    'io.modelcontextprotocol/clientInfo': { name: 'kn-acceptance', version: '1.0.0' },
  };
}

export interface ModernOptions extends SendOptions {
  /** The `_meta` to send instead of `modernMeta()`; `null` sends none. */
  readonly meta?: Record<string, unknown> | null;
  /** `Mcp-Method` instead of the method; `null` sends none. */
  readonly mcpMethod?: string | null;
  /** `Mcp-Name` instead of `params.name` / `params.uri`; `null` sends none. */
  readonly mcpName?: string | null;
}

/**
 * One 2026-07-28 request (spec p8/12): the header, `params._meta` and the routing headers derived
 * from the body unless `options` overrides them; asserts nothing. The message is the answer's last
 * event, or the JSON body of a refusal; `messages` every event.
 */
export async function modernSend(
  request: APIRequestContext,
  client: McpClient,
  method: string,
  params: Record<string, unknown> = {},
  options: ModernOptions = {},
): Promise<McpAnswer & { readonly id: number; readonly messages: Record<string, unknown>[] }> {
  const id = nextId++;
  const meta = options.meta === undefined ? modernMeta() : options.meta;
  const body: Record<string, unknown> = { jsonrpc: '2.0', id, method, params: meta === null ? params : { ...params, _meta: meta } };
  const headers: Record<string, string> = { ...(options.headers ?? {}) };
  const mcpMethod = options.mcpMethod === undefined ? method : options.mcpMethod;
  if (mcpMethod !== null) headers['Mcp-Method'] = mcpMethod;
  const named = method === 'tools/call' ? params.name : method === 'resources/read' ? params.uri : undefined;
  const mcpName = options.mcpName === undefined ? (typeof named === 'string' ? named : null) : options.mcpName;
  if (mcpName !== null) headers['Mcp-Name'] = mcpName;
  const protocolVersion = options.protocolVersion === undefined ? MODERN : options.protocolVersion;
  const sent = await send(request, client, JSON.stringify(body), { ...options, protocolVersion, headers, manyEvents: true });
  const streamed = (sent.headers['content-type'] ?? '').startsWith('text/event-stream');
  const messages = streamed ? sseMessages(sent.text) : sent.message === null ? [] : [sent.message];
  return { ...sent, id, messages, message: messages.at(-1) ?? sent.message };
}

/** A 2026 request answered `200` on the event stream; returns its last message, the response. */
export async function modernRpc(
  request: APIRequestContext,
  client: McpClient,
  method: string,
  params: Record<string, unknown> = {},
  options: ModernOptions = {},
): Promise<Record<string, unknown>> {
  const answer = await modernSend(request, client, method, params, options);
  expect(answer.status, `${method}: ${answer.status} ${answer.text}`).toBe(200);
  expect(answer.headers['content-type'] ?? '', answer.text).toMatch(/^text\/event-stream/);
  const response = answer.message as Record<string, unknown>;
  expect(response?.id, answer.text).toBe(answer.id);
  return response;
}

export interface Tool {
  readonly name: string;
  readonly title?: string;
  readonly description?: string;
  readonly inputSchema: Record<string, unknown>;
  readonly annotations?: Record<string, unknown>;
}

/** `tools/list`'s tools. */
export async function toolsOf(request: APIRequestContext, client: McpClient): Promise<Tool[]> {
  const result = resultOf(await rpc(request, client, 'tools/list'));
  expect(Array.isArray(result.tools)).toBe(true);
  return result.tools as Tool[];
}

/** The `collection` enum of `tool`, or [] when the tool is absent. */
export function collectionEnum(tools: readonly Tool[], name: string): string[] {
  const tool = tools.find((entry) => entry.name === name);
  if (tool === undefined) return [];
  const properties = tool.inputSchema.properties;
  if (!isRecord(properties) || !isRecord(properties.collection)) return [];
  const values = properties.collection.enum;
  return Array.isArray(values) ? values.map(String) : [];
}

export interface ToolResult {
  readonly isError: boolean;
  readonly structuredContent: Record<string, unknown>;
  readonly content: unknown[];
}

/** `tools/call` of `name`; returns the tool result (which may be a tool error). */
export async function callTool(
  request: APIRequestContext,
  client: McpClient,
  name: string,
  args: Record<string, unknown>,
): Promise<ToolResult> {
  const result = resultOf(await rpc(request, client, 'tools/call', { name, arguments: args }));
  return {
    isError: result.isError === true,
    structuredContent: isRecord(result.structuredContent) ? result.structuredContent : {},
    content: Array.isArray(result.content) ? result.content : [],
  };
}

/** Asserts a successful tool result; returns its JSON:API document. */
export function documentOf(result: ToolResult): Record<string, unknown> {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
  return result.structuredContent;
}

/** Asserts a tool error with `status` and an error of `code`. */
export function expectToolError(result: ToolResult, status: number, code?: string): Record<string, unknown> {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(true);
  expect(result.structuredContent.status, JSON.stringify(result.structuredContent)).toBe(status);
  const errors = Array.isArray(result.structuredContent.errors) ? result.structuredContent.errors.filter(isRecord) : [];
  expect(errors.length, JSON.stringify(result.structuredContent)).toBeGreaterThan(0);
  const match = code === undefined ? errors[0] : errors.find((error) => error.code === code);
  expect(match, `${code} in ${JSON.stringify(result.structuredContent)}`).toBeDefined();
  return match as Record<string, unknown>;
}

// ---------------------------------------------------------------------------------------------
// The install (spec C1, C22; spec p4/03's API)
// ---------------------------------------------------------------------------------------------

/** kn-mcp's distribution version as the tenant lists it (`source: platform`): the newest one. */
export function mcpVersionId(request: APIRequestContext, client: Client): Promise<string> {
  return latestVersionId(request, client);
}

/** kn-mcp's install in the tenant, or null. */
export async function mcpInstallId(request: APIRequestContext, client: Client): Promise<string | null> {
  const listed = await call(request, client, 'GET', `/api/tenant-modules?filter%5BmoduleId%5D=${MODULE_ID}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).find((install) => install.attributes.moduleId === MODULE_ID)?.id ?? null;
}

function planBody(type: string, versionId: string, extra: Record<string, unknown>): unknown {
  return {
    data: {
      type,
      attributes: { operation: 'install', ...extra },
      relationships: { moduleVersion: { data: { type: 'module-versions', id: versionId } } },
    },
  };
}

/** The install plan of kn-mcp; asserts nothing beyond the call. */
export function planInstall(request: APIRequestContext, client: Client, versionId: string): Promise<ApiResult> {
  return call(request, client, 'POST', '/api/tenant-module-plans', planBody('tenant-module-plans', versionId, {}));
}

/** Installs kn-mcp in the client's tenant unless it is installed; returns the install's id and leaves it enabled. */
export async function ensureInstalled(request: APIRequestContext, client: Client): Promise<string> {
  const existing = await mcpInstallId(request, client);
  if (existing !== null) {
    await setEnabled(request, client, existing, true);
    await listEveryName(request, client, existing);
    return existing;
  }
  const versionId = await mcpVersionId(request, client);
  const plan = await planInstall(request, client, versionId);
  expect(plan.status, show(plan)).toBe(200);
  const planned = resourceOf(plan);
  const applied = await call(
    request,
    client,
    'POST',
    '/api/tenant-module-applies',
    planBody('tenant-module-applies', versionId, { planDigest: planned.id, allowDestructive: false }),
  );
  expect(applied.status, show(applied)).toBe(201);
  const installId = await mcpInstallId(request, client);
  expect(installId, 'kn-mcp is installed').not.toBeNull();
  await listEveryName(request, client, installId as string);
  return installId as string;
}

/** The first kn-mcp version with the compact collection schema setting (spec p8/37 R23, C5). */
const COMPACT_COLLECTIONS_VERSION = '1.32.0';

/** The first kn-mcp version that lists large arguments short (spec p8/41 R1). */
const SHORT_ARGUMENTS_VERSION = '1.34.0';

/**
 * Kn-dev specs p8/37 R23 and p8/41 R1: suites that inspect the enums of `tools/list` ask for all
 * names and long arguments, even when an earlier cumulative gate is testing a later distribution.
 * Check the installed version because older versions do not support these settings.
 * `mcp-tool-list.spec.ts` has the defaults.
 */
async function listEveryName(request: APIRequestContext, client: Client, installId: string): Promise<void> {
  const read = await call(request, client, 'GET', `/api/tenant-modules/${installId}`);
  expect(read.status, show(read)).toBe(200);
  const install = resourceOf(read);
  const settings = isRecord(install.attributes.settings) ? install.attributes.settings : {};
  const linkage = install.relationships?.moduleVersion?.data;
  const versionId = isRecord(linkage) ? String(linkage.id) : '';
  expect(versionId, 'the installed kn-mcp module version').not.toBe('');
  const version = await call(request, client, 'GET', `/api/module-versions/${versionId}`);
  expect(version.status, show(version)).toBe(200);
  const installed = String(resourceOf(version).attributes.version);
  const wanted: Record<string, unknown> = {};
  if (compareVersions(installed, COMPACT_COLLECTIONS_VERSION) >= 0) wanted['max-listed-collection-names'] = 2000;
  if (compareVersions(installed, SHORT_ARGUMENTS_VERSION) >= 0) wanted['max-listed-tool-bytes'] = 65_536;
  if (Object.entries(wanted).every(([name, value]) => settings[name] === value)) return;
  await setSettings(request, client, installId, { ...settings, ...wanted });
}

/** Compares two `x.y.z` versions numerically. */
function compareVersions(a: string, b: string): number {
  const parts = (version: string): number[] => version.split(/[.+-]/).slice(0, 3).map((part) => Number(part) || 0);
  const [left, right] = [parts(a), parts(b)];
  for (let i = 0; i < 3; i += 1) if (left[i] !== right[i]) return left[i] - right[i];
  return 0;
}

/** The id of kn-mcp's newest listed version (by `version`). */
export async function latestVersionId(request: APIRequestContext, client: Client): Promise<string> {
  const listed = await call(request, client, 'GET', `/api/module-versions?filter%5BmoduleId%5D=${MODULE_ID}`);
  expect(listed.status, show(listed)).toBe(200);
  const versions = resourcesOf(listed).filter((version) => version.attributes.moduleId === MODULE_ID);
  expect(versions.length, show(listed)).toBeGreaterThan(0);
  versions.sort((a, b) => compareVersions(String(b.attributes.version), String(a.attributes.version)));
  return versions[0].id;
}

/**
 * Installs kn-mcp, or upgrades its install, to the newest listed version (spec p4/03 C2, C25: plan,
 * then apply with the plan's digest, which is the consent); returns the install's id, enabled.
 */
export async function ensureLatest(request: APIRequestContext, client: Client): Promise<string> {
  const installId = await ensureInstalled(request, client);
  const target = await latestVersionId(request, client);
  const read = await call(request, client, 'GET', `/api/tenant-modules/${installId}`);
  expect(read.status, show(read)).toBe(200);
  const linkage = resourceOf(read).relationships?.moduleVersion?.data;
  if (isRecord(linkage) && linkage.id === target) {
    await listEveryName(request, client, installId);
    return installId;
  }
  const body = (type: string, extra: Record<string, unknown>): unknown => ({
    data: {
      type,
      attributes: { operation: 'upgrade', ...extra },
      relationships: {
        tenantModule: { data: { type: 'tenant-modules', id: installId } },
        moduleVersion: { data: { type: 'module-versions', id: target } },
      },
    },
  });
  const plan = await call(request, client, 'POST', '/api/tenant-module-plans', body('tenant-module-plans', {}));
  expect(plan.status, show(plan)).toBe(200);
  const applied = await call(
    request,
    client,
    'POST',
    '/api/tenant-module-applies',
    body('tenant-module-applies', { planDigest: resourceOf(plan).id, allowDestructive: false }),
  );
  expect([200, 201], show(applied)).toContain(applied.status);
  await listEveryName(request, client, installId);
  return installId;
}

/** `PATCH /api/tenant-modules/{id}` `{enabled}`; asserts `200`. */
export async function setEnabled(request: APIRequestContext, client: Client, installId: string, enabled: boolean): Promise<void> {
  const patched = await call(request, client, 'PATCH', `/api/tenant-modules/${installId}`, {
    data: { type: 'tenant-modules', id: installId, attributes: { enabled } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

/** The install's own settings values (`tenant-modules` `settings`, spec p4/04 C20). */
export async function settingsOf(request: APIRequestContext, client: Client, installId: string): Promise<Record<string, unknown>> {
  const read = await call(request, client, 'GET', `/api/tenant-modules/${installId}`);
  expect(read.status, show(read)).toBe(200);
  const settings = resourceOf(read).attributes.settings;
  return isRecord(settings) ? settings : {};
}

/** The newest consent record of kn-mcp (`tenant-module-applies`, spec p4/03 C3) of `operation` (default `install`; null is any). */
export async function installApply(request: APIRequestContext, client: Client, operation: string | null = 'install'): Promise<Record<string, unknown>> {
  const filter = operation === null ? '' : `&filter%5Boperation%5D=${operation}`;
  const listed = await call(request, client, 'GET', `/api/tenant-module-applies?filter%5BmoduleId%5D=${MODULE_ID}${filter}&sort=-createdAt&page%5Bsize%5D=1`);
  expect(listed.status, show(listed)).toBe(200);
  const rows = resourcesOf(listed);
  expect(rows.length, show(listed)).toBe(1);
  return rows[0].attributes;
}

/**
 * What an admin reads before consenting to kn-mcp's newest version: the `consent` of its plan (spec
 * p4/03 C2), disclosures included. The stored record (`installApply`) keeps the grants, not the
 * disclosures. The plan of an upgrade to the installed version carries the same consent and changes
 * nothing.
 */
export async function planConsent(request: APIRequestContext, client: Client, installId: string): Promise<Record<string, unknown>> {
  const planned = await call(request, client, 'POST', '/api/tenant-module-plans', {
    data: {
      type: 'tenant-module-plans',
      attributes: { operation: 'upgrade' },
      relationships: {
        tenantModule: { data: { type: 'tenant-modules', id: installId } },
        moduleVersion: { data: { type: 'module-versions', id: await latestVersionId(request, client) } },
      },
    },
  });
  expect(planned.status, show(planned)).toBe(200);
  const consent = resourceOf(planned).attributes.consent;
  expect(isRecord(consent), show(planned)).toBe(true);
  return consent as Record<string, unknown>;
}

/** `PATCH /api/tenant-modules/{id}` `{settings}` (it replaces the whole object, spec p4/04 C20); asserts `200`. */
export async function setSettings(request: APIRequestContext, client: Client, installId: string, settings: Record<string, unknown>): Promise<void> {
  const patched = await call(request, client, 'PATCH', `/api/tenant-modules/${installId}`, {
    data: { type: 'tenant-modules', id: installId, attributes: { settings } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

// ---------------------------------------------------------------------------------------------
// Scratch data
// ---------------------------------------------------------------------------------------------

export interface Scratch {
  readonly id: string;
  readonly name: string;
  /** Field name to field id. */
  readonly fieldIds: Record<string, string>;
  readonly recordAccessGrant?: string;
}

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  const deadline = Date.now() + 60_000;
  while (Date.now() < deadline) {
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  throw new Error(`timed out: ${description}`);
}

/** Creates a user collection with text fields `fields` and waits until its record route answers. */
export async function scratchCollection(
  request: APIRequestContext,
  client: Client,
  name: string,
  fields: readonly string[],
  trackHistory = false,
  access: RecordAccess = { canRead: true },
): Promise<Scratch> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, client, 'POST', '/api/collections', {
    // `ownerScope: NONE` (spec p2/25 R1): every reader with the grant sees every row, whoever made it.
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix, ownerScope: 'NONE' } },
  }));
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => call(request, client, method, path, body), settleFixture,
    sliceBuilt('p2/14'), { id, name }, access,
  );
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = await call(request, client, 'POST', '/api/fields', {
      data: {
        type: 'fields',
        attributes: { name: field, displayName: field, fieldType: 'TEXT' },
        relationships: { collectionId: { data: { type: 'collections', id } } },
      },
    });
    expect(added.status, show(added)).toBe(201);
    fieldIds[field] = resourceOf(added).id;
  }
  if (trackHistory) {
    // A collection keeps record history only with `trackHistory`.
    const tracked = await call(request, client, 'PATCH', `/api/collections/${id}`, {
      data: { type: 'collections', id, attributes: { trackHistory: true } },
    });
    expect(tracked.status, show(tracked)).toBe(200);
  }
  const deadline = Date.now() + 60_000;
  let ready = await call(request, client, 'GET', `/api/${name}?page[size]=1`);
  while (ready.status !== 200 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    ready = await call(request, client, 'GET', `/api/${name}?page[size]=1`);
  }
  expect(ready.status, show(ready)).toBe(200);
  return { id, name, fieldIds, recordAccessGrant };
}

/** Deletes a scratch collection; any status is accepted (cleanup). */
export async function dropScratch(request: APIRequestContext, client: Client, scratch: Scratch | null): Promise<void> {
  if (scratch === null) return;
  try {
    if (scratch.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
      (method, path, body) => call(request, client, method, path, body), settleFixture, scratch.recordAccessGrant,
    );
  } finally {
    await call(request, client, 'DELETE', `/api/collections/${scratch.id}?confirmDestructive=true`);
  }
}

/** The id of the tenant's profile named `name`. */
export async function profileId(request: APIRequestContext, client: Client, name: string): Promise<string> {
  const listed = await call(request, client, 'GET', `/api/profiles?filter%5Bname%5D=${encodeURIComponent(name)}`);
  expect(listed.status, show(listed)).toBe(200);
  const rows = resourcesOf(listed).filter((row) => row.attributes.name === name);
  expect(rows.length, show(listed)).toBe(1);
  return rows[0].id;
}

/** Reference fields of the grant rows, sent as relationships only (spec p2/40 D6). */
const REFERENCES: Readonly<Record<string, string>> = { profileId: 'profiles', collectionId: 'collections', fieldId: 'fields' };

/** Writes a grant row of `collection` as `client` (asking again for 15 s while busy); returns its id. */
export async function grant(request: APIRequestContext, client: Client, collection: string, values: Record<string, unknown>): Promise<string> {
  const attributes: Record<string, unknown> = {};
  const relationships: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(values)) {
    const target = REFERENCES[name];
    if (target === undefined) attributes[name] = value;
    else relationships[name] = { data: { type: target, id: String(value) } };
  }
  const body = { data: { type: collection, attributes, relationships } };
  const deadline = Date.now() + 15_000;
  let created = await call(request, client, 'POST', `/api/${collection}`, body);
  while (created.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    created = await call(request, client, 'POST', `/api/${collection}`, body);
  }
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** Mints a PAT of `client`'s user expiring at `expiresAt`; returns its id and token (registered). */
export async function mintPat(request: APIRequestContext, client: Client, expiresAt: Date): Promise<{ id: string; token: string }> {
  const minted = await call(request, client, 'POST', '/api/me/tokens', {
    data: { type: 'personal-access-tokens', attributes: { name: `acc-mcp-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`, expiresAt: expiresAt.toISOString() } },
  });
  expect(minted.status, show(minted)).toBe(201);
  const resource = resourceOf(minted);
  const token = resource.attributes.token;
  expect(typeof token, show(minted)).toBe('string');
  return { id: resource.id, token: registerSecret(token as string) };
}
