/**
 * P4.14 — isolated module UI bundles written by hand, the isolated host as a client, and the UI
 * manifest's `isolatedModules` reader (spec: kn-dev/specs/p4/14-isolated-module-ui.md). Not a
 * test file.
 *
 * `isolatedUi` writes what `knModule({ isolated: true })` would build (spec C19), by hand, so a
 * case watches the wire: one self-contained ES module with no import (an isolated bundle shares
 * nothing with the shell, I4) that speaks `ui-bridge.v1` itself (spec Annex B). It posts `hello`
 * every 100 ms until it takes a `connect` port (only from `parent`, exactly one port, once), and
 * renders into `#kn-module-root`:
 *
 *   acc-isolated-text      the component key and its `label` prop
 *   acc-isolated-origin    `self.origin` (an opaque frame says "null")
 *   acc-isolated-received  every port message it received, as JSON (an ArrayBuffer as its text)
 *   acc-isolated-result    what its `mode` prop did, as JSON
 *
 * Its `mode` prop picks what the frame does after `init`:
 *   render    sends `resize` to `height` when the prop is set; nothing more.
 *   probe     tries `parent.document`, `parent.localStorage`, its own `localStorage` and
 *             `document.cookie`, and reports each as `ok` or the error's name.
 *   network   tries `fetch(target)`, an image of `target` and a `data:` image, and reports each
 *             with the CSP violations the frame saw (`directive URL`).
 *   escape    navigates its own document to `target`.
 *   call      calls `path` (GET), then each of `badPaths`, and reports every reply.
 *   resize    sends `resize` 321, then `navigate` to `route`, then to `foreignRoute`, and reports;
 *             then shows the button `acc-isolated-go`, whose click sends `navigate` to `goRoute`
 *             and shows the reply as `acc-isolated-go-result`.
 *   reload    reloads its own document (a second document).
 *
 * The isolated host (spec C3) answers only to its own `Host`, which Node does not resolve for
 * `*.localhost` (CLAUDE.md → Split stack): `isolatedFetch` connects to `API_BASE_URL`'s address
 * and sends the isolated URL's `Host` (spec C21).
 */
import { createHash } from 'node:crypto';
import { request as httpRequest, type IncomingHttpHeaders } from 'node:http';
import { request as httpsRequest } from 'node:https';

import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, resourcesOf, show, type ApiResult, type Client, type Resource } from './api';
import { ACKNOWLEDGE, awaitInstall, installVersion, noticesSettled, permissionsOf, publishWithBaseUrl, storeVersion, type ObjectGrant } from './installs';
import type { FixtureSpace, ModuleFixture } from './module-fixture.mjs';
import type { Json, Published, TreeFile, UiBundle } from './modules';
import { descriptorOf, records } from './ui';

/** The plan's `consent.ui.disclosure` for an isolated version (spec C17). */
export const ISOLATED_DISCLOSURE =
  "This module's screens run in a sealed frame, apart from your session. They see only what a view passes them, and whatever a view passes them can reach the module's server. They can call this module's own routes as the person using them. Their code is public: anyone with its address can download it.";

/** The isolated origin setting (spec C2). */
export const ISOLATED_ORIGIN_SETTING = 'edge.isolated-ui.origin';

/** The modes of the hand-written frame (see the file comment). */
export type FrameMode = 'render' | 'probe' | 'network' | 'escape' | 'call' | 'resize' | 'reload';

/** The props schema of every hand-written isolated block. */
const PROPS_SCHEMA: Json = {
  type: 'object',
  additionalProperties: false,
  properties: {
    label: { type: 'string', maxLength: 80 },
    mode: { type: 'string', enum: ['render', 'probe', 'network', 'escape', 'call', 'resize', 'reload'] },
    target: { type: 'string', maxLength: 512 },
    path: { type: 'string', maxLength: 512 },
    badPaths: { type: 'array', maxItems: 16, items: { type: 'string', maxLength: 512 } },
    route: { type: 'string', maxLength: 200 },
    foreignRoute: { type: 'string', maxLength: 200 },
    goRoute: { type: 'string', maxLength: 200 },
    height: { type: 'integer', minimum: 0, maximum: 8192 },
  },
};

/** The events every hand-written isolated block declares. */
export const ISOLATED_EVENTS: Json[] = [
  { name: 'selected', description: 'The person picked something in the block.', payloadSchema: null },
];

/** One component of a hand-written isolated bundle. */
export interface IsolatedComponent {
  /** The key's part after `<moduleId>.` (default key `<moduleId>.<name>`). */
  readonly name: string;
  /** The expose's `kind` (default `block`; `action` is I1). */
  readonly exposeKind?: string;
  /** Changes its descriptor row (I2, I3). */
  readonly descriptor?: (row: Json) => Json;
}

export interface IsolatedOptions {
  /** Default: one block `widget`. */
  readonly components?: readonly IsolatedComponent[];
  /** The UI manifest's `shared` (default `{}`; anything else is I4). */
  readonly shared?: Json;
}

export interface IsolatedUi {
  readonly bundle: UiBundle;
  /** The package's `components` rows, in key order. */
  readonly descriptors: readonly Json[];
  /** Every exposed key, in key order. */
  readonly keys: readonly string[];
}

function sri(text: string): string {
  return `sha256-${createHash('sha256').update(text, 'utf8').digest('base64')}`;
}

function shortHash(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex').slice(0, 8);
}

/** The frame side by hand: speaks `ui-bridge.v1` (spec Annex B) and runs its `mode` prop. */
function frameScript(id: string, version: string): string {
  return `// ${id} ${version}: an isolated acceptance block (kn-dev spec p4/14)
const root = document.getElementById("kn-module-root");
const received = [];
let port = null;
let nextId = 1;
const pending = new Map();
function show(testId, text) {
  let el = root.querySelector('[data-testid="' + testId + '"]');
  if (el === null) { el = document.createElement("pre"); el.setAttribute("data-testid", testId); root.appendChild(el); }
  el.textContent = text;
}
function plain(value) {
  if (value instanceof ArrayBuffer) return { arrayBuffer: new TextDecoder().decode(value) };
  if (Array.isArray(value)) return value.map(plain);
  if (value !== null && typeof value === "object") { const out = {}; for (const k of Object.keys(value)) out[k] = plain(value[k]); return out; }
  return value;
}
function request(message) {
  const id = nextId++;
  return new Promise((resolve) => { pending.set(id, resolve); port.postMessage({ ...message, id }); });
}
function attempt(run) { try { run(); return "ok"; } catch (error) { return error && error.name ? error.name : "error"; } }
const violations = [];
document.addEventListener("securitypolicyviolation", (event) => violations.push(event.effectiveDirective + " " + event.blockedURI));
async function act(init) {
  const props = init.props || {};
  const result = {};
  switch (props.mode) {
    case "render":
      if (typeof props.height === "number") port.postMessage({ type: "resize", height: props.height });
      break;
    case "probe":
      result.parentDocument = attempt(() => parent.document.title);
      result.parentStorage = attempt(() => parent.localStorage.length);
      result.ownStorage = attempt(() => localStorage.length);
      result.cookie = attempt(() => document.cookie);
      break;
    case "network": {
      const image = (src) => new Promise((resolve) => { const img = new Image(); img.onload = () => resolve("ok"); img.onerror = () => resolve("blocked"); img.src = src; });
      try { await fetch(props.target); result.fetch = "ok"; } catch (error) { result.fetch = error && error.name ? error.name : "error"; }
      result.image = await image(props.target);
      result.dataImage = await image("data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7");
      await new Promise((resolve) => setTimeout(resolve, 200));
      result.violations = violations.slice();
      break;
    }
    case "escape":
      location.href = props.target;
      return;
    case "call": {
      result.calls = [];
      for (const path of [props.path, ...(props.badPaths || [])]) {
        result.calls.push({ path, reply: plain(await request({ type: "call", method: "GET", path, query: [["q", "1"]], headers: { accept: "application/json" } })) });
      }
      break;
    }
    case "resize": {
      port.postMessage({ type: "resize", height: 321 });
      result.navigate = plain(await request({ type: "navigate", route: props.route, params: {} }));
      result.foreign = plain(await request({ type: "navigate", route: props.foreignRoute, params: {} }));
      const go = document.createElement("button");
      go.setAttribute("data-testid", "acc-isolated-go");
      go.textContent = "Open the module page";
      go.addEventListener("click", async () => show("acc-isolated-go-result", JSON.stringify(plain(await request({ type: "navigate", route: props.goRoute, params: {} })))));
      root.appendChild(go);
      break;
    }
    case "reload":
      location.reload();
      return;
    default:
      break;
  }
  show("acc-isolated-result", JSON.stringify(result));
}
function onPortMessage(event) {
  const message = event.data;
  received.push(plain(message));
  show("acc-isolated-received", JSON.stringify(received));
  if (message && message.type === "init") {
    show("acc-isolated-text", message.key + " " + String((message.props || {}).label ?? ""));
    show("acc-isolated-origin", String(self.origin));
    act(message);
  } else if (message && message.type === "reply" && pending.has(message.id)) {
    const resolve = pending.get(message.id);
    pending.delete(message.id);
    resolve(message);
  }
}
window.addEventListener("message", (event) => {
  const data = event.data;
  if (port !== null || event.source !== parent || !data || data.kn !== "bridge" || data.type !== "connect" || data.protocol !== 1 || event.ports.length !== 1) return;
  port = event.ports[0];
  port.onmessage = onPortMessage;
  clearInterval(hello);
});
const sayHello = () => parent.postMessage({ kn: "bridge", type: "hello", protocol: 1 }, "*");
const hello = setInterval(sayHello, 100);
sayHello();
export const served = ${JSON.stringify(id)};
`;
}

/** The `component.v1` descriptor of an isolated block `key` (spec C17: a view or slot block, no slots). */
export function isolatedDescriptor(key: string): Json {
  return { ...descriptorOf(key, 'block'), propsSchema: PROPS_SCHEMA, events: ISOLATED_EVENTS, placements: ['view', 'slot'] };
}

/** Writes module `id`'s isolated UI bundle and its descriptor rows (spec C19, Annex A). */
export function isolatedUi(id: string, version: string, options: IsolatedOptions = {}): IsolatedUi {
  const components = options.components ?? [{ name: 'widget' }];
  const body = frameScript(id, version);
  const file = `assets/frame-${shortHash(body)}.js`;
  const exposes: Json = {};
  const descriptors: Json[] = [];
  for (const component of [...components].sort((a, b) => (a.name < b.name ? -1 : 1))) {
    const key = `${id}.${component.name}`;
    exposes[key] = { kind: component.exposeKind ?? 'block', file, export: 'served', imports: [] };
    const row = isolatedDescriptor(key);
    descriptors.push(component.descriptor === undefined ? row : component.descriptor(row));
  }
  const manifest = JSON.stringify({ name: id, version, shared: options.shared ?? {}, exposes, files: { [file]: sri(body) } });
  return { bundle: { manifest, assets: [{ path: file, body }] }, descriptors, keys: Object.keys(exposes) };
}

export interface IsolatedInstallOptions extends IsolatedOptions {
  /** The fixture space the module is served from; its URL is the module's base URL. */
  readonly space: FixtureSpace;
  /** Package files besides `components` (spec p4/06: `module-routes.json`). */
  readonly packageFiles?: readonly TreeFile[];
  /** The object grants the admin consents to (default none). */
  readonly grants?: readonly ObjectGrant[];
  readonly id: string;
  readonly version?: string;
  readonly name?: string;
}

export interface PublishedIsolated {
  readonly published: Published;
  readonly ui: IsolatedUi;
}

/** Serves a tenant version of module `options.id` with an isolated UI and `options.space` as its base URL. */
export function publishIsolated(fixture: ModuleFixture, options: IsolatedInstallOptions): PublishedIsolated {
  const version = options.version ?? '1.0.0';
  const ui = isolatedUi(options.id, version, options);
  options.space.serve('lifecycle', ACKNOWLEDGE);
  const published = publishWithBaseUrl(fixture, options.space, {
    id: options.id,
    version,
    ui: true,
    uiBundle: ui.bundle,
    label: 'p414-isolated',
    ...(options.name === undefined ? {} : { name: options.name }),
    packageFiles: [records('components', ui.descriptors), ...(options.packageFiles ?? [])],
    manifest: (manifest) => ({ ...manifest, permissions: permissionsOf(options.grants ?? []) }),
  });
  return { published, ui };
}

export interface IsolatedInstall extends PublishedIsolated {
  readonly versionId: string;
  readonly installId: string;
}

/** Fetches `published` into `client`'s tenant and installs it; waits until it is active. */
export async function installIsolated(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  options: IsolatedInstallOptions,
  track: { readonly version: (id: string) => string; readonly install: (id: string) => string },
): Promise<IsolatedInstall> {
  const { published, ui } = publishIsolated(fixture, options);
  const versionId = track.version(await storeVersion(request, client, published));
  const installId = track.install(await installVersion(request, client, versionId));
  await awaitInstall(request, client, installId, (attributes) => attributes.status === 'active' && noticesSettled(attributes));
  return { published, ui, versionId, installId };
}

// ---------------------------------------------------------------------------------------------
// The UI manifest's isolated modules (spec C9, Annex C)
// ---------------------------------------------------------------------------------------------

function related(result: ApiResult, name: string): Resource[] {
  const data = result.body.data;
  const relationships = isRecord(data) && isRecord(data.relationships) ? data.relationships : {};
  const identifiers = isRecord(relationships[name]) ? (relationships[name] as Record<string, unknown>).data : undefined;
  expect(Array.isArray(identifiers), `${name} in ${show(result)}`).toBe(true);
  const included = resourcesOf({ ...result, body: { data: Array.isArray(result.body.included) ? result.body.included : [] } });
  return (identifiers as unknown[]).filter(isRecord).map((identifier) => {
    const found = included.find((entry) => entry.type === identifier.type && entry.id === identifier.id);
    expect(found, `included ${String(identifier.type)} ${String(identifier.id)}`).toBeDefined();
    return found as Resource;
  });
}

/** The included `ui-isolated-modules` the manifest's `isolatedModules` names, in its order. */
export function isolatedModulesOf(result: ApiResult): Resource[] {
  return related(result, 'isolatedModules');
}

/** The isolated ref of module `id` in `result`, or undefined. */
export function isolatedOf(result: ApiResult, id: string): Resource | undefined {
  return isolatedModulesOf(result).find((entry) => entry.attributes.moduleId === id);
}

/** The included `ui-module-bundles` (spec p4/08 C7) of the manifest, in its order. */
export function moduleBundlesOf(result: ApiResult): Resource[] {
  return related(result, 'moduleBundles');
}

/** `GET /api/ui/manifest` as `client`; asserts `200`. */
export async function readManifest(request: APIRequestContext, client: Client): Promise<ApiResult> {
  const result = await call(request, client, 'GET', '/api/ui/manifest');
  expect(result.status, show(result)).toBe(200);
  return result;
}

/** The `frames` URL of an isolated ref (spec C9). */
export function framesOf(ref: Resource): URL {
  expect(typeof ref.attributes.frames, `frames of ${JSON.stringify(ref)}`).toBe('string');
  return new URL(String(ref.attributes.frames));
}

/** The frame document URL of `key` under an isolated ref (spec C12). */
export function frameUrl(ref: Resource, key: string): string {
  return `${framesOf(ref).href}${encodeURIComponent(key)}.html`;
}

// ---------------------------------------------------------------------------------------------
// The isolated host as a client (spec C3, C21)
// ---------------------------------------------------------------------------------------------

export interface HostAnswer {
  readonly status: number;
  /** Lower-case names; a repeated header is joined with ", ". */
  readonly headers: Record<string, string>;
  readonly body: string;
}

function flatten(headers: IncomingHttpHeaders): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [name, value] of Object.entries(headers)) {
    if (value !== undefined) out[name.toLowerCase()] = Array.isArray(value) ? value.join(', ') : value;
  }
  return out;
}

/** A raw request target: `path` is sent as written, never normalized (no `..` collapse). */
export interface RawTarget {
  readonly origin: string;
  readonly path: string;
}

/**
 * One request for `url` (on any host the stack's edge serves), sent to `API_BASE_URL`'s address
 * with `url`'s `Host`. A `RawTarget` sends its path byte for byte. No credential unless `headers`
 * holds one; follows no redirect; asserts nothing.
 */
export function hostFetch(
  client: Client,
  url: string | RawTarget,
  method: 'GET' | 'HEAD' | 'POST' = 'GET',
  headers: Record<string, string> = {},
): Promise<HostAnswer> {
  const target = new URL(typeof url === 'string' ? url : url.origin);
  const path = typeof url === 'string' ? `${target.pathname}${target.search}` : url.path;
  const shown = typeof url === 'string' ? url : `${url.origin}${url.path}`;
  const edge = new URL(client.base);
  const send = edge.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const outgoing = send(
      {
        protocol: edge.protocol,
        hostname: edge.hostname,
        port: edge.port === '' ? undefined : Number(edge.port),
        method,
        path,
        headers: { ...headers, host: target.host },
        servername: target.hostname,
        timeout: 30_000,
      },
      (incoming) => {
        const chunks: Buffer[] = [];
        incoming.on('data', (chunk: Buffer) => chunks.push(chunk));
        incoming.on('end', () =>
          resolve({ status: incoming.statusCode ?? 0, headers: flatten(incoming.headers), body: Buffer.concat(chunks).toString('utf8') }),
        );
        incoming.on('error', reject);
      },
    );
    outgoing.on('timeout', () => outgoing.destroy(new Error(`timeout: ${method} ${shown}`)));
    outgoing.on('error', reject);
    outgoing.end();
  });
}

/** The CSP directives of a header value, by name. */
export function directivesOf(csp: string | undefined): Map<string, string[]> {
  const out = new Map<string, string[]>();
  for (const part of (csp ?? '').split(';')) {
    const [name, ...values] = part.trim().split(/\s+/);
    if (name !== undefined && name !== '') out.set(name.toLowerCase(), values);
  }
  return out;
}

/** The SRI form of `text`. */
export function sriOf(text: string): string {
  return sri(text);
}

// ---------------------------------------------------------------------------------------------
// Platform settings (spec C2; `/api/admin/setting-values`, spec p2/40)
// ---------------------------------------------------------------------------------------------

/** The stored platform value of `key`, or null when none is stored. */
export async function platformValue(request: APIRequestContext, platform: Client, key: string): Promise<Resource | null> {
  const result = await call(request, platform, 'GET', `/api/admin/setting-values?filter%5Bkey%5D=${encodeURIComponent(key)}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result).find((row) => row.attributes.key === key && row.attributes.scope === 'platform') ?? null;
}

/** Stores `value` for `key` at platform scope; answers the write. */
export async function putPlatformValue(request: APIRequestContext, platform: Client, key: string, value: unknown): Promise<ApiResult> {
  const stored = await platformValue(request, platform, key);
  if (stored !== null) {
    return call(request, platform, 'PATCH', `/api/admin/setting-values/${encodeURIComponent(stored.id)}`, {
      data: { type: 'setting-values', id: stored.id, attributes: { value } },
    });
  }
  return call(request, platform, 'POST', '/api/admin/setting-values', { data: { type: 'setting-values', attributes: { key, scope: 'platform', value } } });
}

/** Restores `key`'s platform value to `before` (deletes it when none was stored). */
export async function restorePlatformValue(request: APIRequestContext, platform: Client, key: string, before: Resource | null): Promise<void> {
  if (before === null) {
    const now = await platformValue(request, platform, key);
    if (now !== null) await call(request, platform, 'DELETE', `/api/admin/setting-values/${encodeURIComponent(now.id)}`);
    return;
  }
  await putPlatformValue(request, platform, key, before.attributes.value);
}
