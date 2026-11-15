/**
 * P4.08 — module UI bundles written by hand for the module UI cases (spec:
 * kn-dev/specs/p4/08-module-ui.md). Not a test file.
 *
 * `moduleUi` writes what `knModule` would build (spec C21, Annex E): one ES module that imports
 * `registerComponent` from `@kn/shell-api`, `useState` from `react` and `jsx` from
 * `react/jsx-runtime` (all on the module surface, Annex A) and registers each component; its
 * `ui-manifest.json` (`ui-bundle-manifest.v1`, every file pinned by SRI); and the package's
 * `components` rows (`records/components.json`, `component.v1`). A block renders
 * `<p data-testid="acc-module-text">` with its text and its `label` prop. It calls a hook, so it
 * renders only on the shell's own React: a second copy would throw "Invalid hook call". Each option makes one fault for the plan's UI checks (Annex D). The file route and
 * the UI manifest readers below are the spec's C3 and C7.
 */
import { createHash } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, resourcesOf, show, type ApiResult, type Client, type Resource } from './api';
import type { ModuleFixture } from './module-fixture.mjs';
import { publishModule, type Json, type ModuleOptions, type Published, type TreeFile, type UiBundle } from './modules';

/** The range a bundle built against module surface 1.0 declares (spec C12). */
export const SURFACE_RANGE = '^1.0';

/** The file route's prefix (spec C3). */
export const UI_MODULES = '/ui/modules/';

/** What same-origin module code can reach, as the plan's `consent.ui` and the registration say it (spec C2). */
export const DISCLOSURE =
  "This module's screens run inside Kelta with the full access of whoever opens them, in every workspace that person is signed in to, platform administration included.";

/** One component of a hand-written module bundle. */
export interface UiComponent {
  /** The key's part after `<moduleId>.` (default key `<moduleId>.<name>`). */
  readonly name: string;
  /** Default `block`. */
  readonly kind?: 'block' | 'action';
  /** The whole key, in place of `<moduleId>.<name>` (a key outside the namespace, U2). */
  readonly key?: string;
  /** The expose's `kind`, in place of `kind` (a `page` expose, U1). */
  readonly exposeKind?: string;
  /** False: no expose and no code for it (a descriptor with no expose, U7). Default true. */
  readonly exposed?: boolean;
  /** False: no descriptor row for it (an expose with no descriptor, U6). Default true. */
  readonly described?: boolean;
  /** Changes its descriptor row (U8, U9, a breaking change, C17). */
  readonly descriptor?: (row: Json) => Json;
  /** What the block renders before its `label` prop (default: the key). */
  readonly text?: string;
}

export interface UiOptions {
  /** Default: one block `widget`. */
  readonly components?: readonly UiComponent[];
  /** Changes the UI manifest's `shared` (U3–U5). */
  readonly shared?: (shared: Json) => Json;
}

export interface ModuleUi {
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

/** A `component.v1` descriptor a module may ship for `key` (spec C14). */
export function descriptorOf(key: string, kind: 'block' | 'action' = 'block'): Json {
  const block = kind === 'block';
  return {
    key,
    displayName: `Acceptance ${key}`,
    description: 'A module component a p4/08 case made.',
    category: 'acceptance',
    // An item form, as core's own `components` rows: `icon`, `bundle` and `authorPermission` are
    // strings when present and absent otherwise; a null is refused, so the plan's tree is invalid.
    version: '1.0.0',
    placements: block ? ['view'] : ['record-action'],
    codeExport: null,
    propsSchema: block
      ? { type: 'object', properties: { label: { type: 'string', maxLength: 80 } }, additionalProperties: false }
      : { type: 'object', properties: {}, additionalProperties: false },
    events: [],
    slots: [],
    testIds: block
      ? { root: null, parts: [{ id: 'acc-module-text', description: 'The text the block renders.' }] }
      : { root: null, parts: [{ id: 'acc-module-dialog', description: "The action's dialog text." }] },
    a11y: { pattern: block ? 'none' : 'dialog', keyboard: [], notes: null },
  };
}

/** The package file of `rows` as config items of type `type` (spec p4/03 C6). */
export function records(type: string, rows: readonly Json[]): TreeFile {
  return { path: `records/${type}.json`, content: `${JSON.stringify({ collection: type, records: rows }, null, 2)}\n` };
}

/** Writes module `id`'s UI bundle and its descriptor rows (spec C21, Annex E). */
export function moduleUi(id: string, version: string, options: UiOptions = {}): ModuleUi {
  const components = options.components ?? [{ name: 'widget' }];
  const lines = [
    'import { registerComponent } from "@kn/shell-api";',
    'import { useState } from "react";',
    'import { jsx } from "react/jsx-runtime";',
  ];
  const exposed: { key: string; kind: string; exportName: string }[] = [];
  const descriptors: Json[] = [];
  components.forEach((component, index) => {
    const key = component.key ?? `${id}.${component.name}`;
    const kind = component.kind ?? 'block';
    const text = JSON.stringify(component.text ?? key);
    const exportName = `c${index}`;
    if (component.exposed !== false) {
      if (kind === 'action') {
        lines.push(
          `export const ${exportName} = registerComponent(${JSON.stringify(key)}, { key: ${JSON.stringify(key)}, labelKey: ${JSON.stringify(`module.${id}.${component.name}`)}, Dialog: function AccDialog() { return jsx("p", { "data-testid": "acc-module-dialog", children: ${text} }); } });`,
        );
      } else {
        lines.push(
          `export const ${exportName} = registerComponent(${JSON.stringify(key)}, function AccBlock({ props }) { const [mounted] = useState("yes"); return jsx("p", { "data-testid": "acc-module-text", "data-mounted": mounted, children: ${text} + " " + String(props.label ?? "") }); });`,
        );
      }
      exposed.push({ key, kind: component.exposeKind ?? kind, exportName });
    }
    if (component.described !== false) {
      const row = descriptorOf(key, kind);
      descriptors.push(component.descriptor === undefined ? row : component.descriptor(row));
    }
  });
  lines.push(`// ${id} ${version}`, '');
  const body = lines.join('\n');
  const file = `assets/components-${shortHash(body)}.js`;
  const shared: Json = {
    '@kn/shell-api': { range: SURFACE_RANGE, imports: ['registerComponent'] },
    react: { range: SURFACE_RANGE, imports: ['useState'] },
    'react/jsx-runtime': { range: SURFACE_RANGE, imports: ['jsx'] },
  };
  const exposes: Json = {};
  for (const entry of [...exposed].sort((a, b) => (a.key < b.key ? -1 : 1))) {
    exposes[entry.key] = { kind: entry.kind, file, export: entry.exportName, imports: [] };
  }
  const manifest = JSON.stringify({
    name: id,
    version,
    shared: options.shared === undefined ? shared : options.shared(shared),
    exposes,
    files: { [file]: sri(body) },
  });
  descriptors.sort((a, b) => (String(a.key) < String(b.key) ? -1 : 1));
  return { bundle: { manifest, assets: [{ path: file, body }] }, descriptors, keys: Object.keys(exposes) };
}

export interface PublishedUi {
  readonly published: Published;
  readonly ui: ModuleUi;
}

/** Serves a version of module `id` with a hand-written UI bundle, its `components` rows in the package, and `packageFiles`. */
export function publishUi(
  fixture: ModuleFixture,
  id: string,
  version: string,
  options: UiOptions & { readonly packageFiles?: readonly TreeFile[]; readonly name?: string; readonly label?: string } = {},
): PublishedUi {
  const ui = moduleUi(id, version, options);
  const packageFiles = [...(ui.descriptors.length === 0 ? [] : [records('components', ui.descriptors)]), ...(options.packageFiles ?? [])];
  const moduleOptions: ModuleOptions = {
    id,
    version,
    uiBundle: ui.bundle,
    packageFiles,
    label: options.label ?? 'module-ui',
    ...(options.name === undefined ? {} : { name: options.name }),
  };
  return { published: publishModule(fixture, moduleOptions), ui };
}

// ---------------------------------------------------------------------------------------------
// The file route (spec C3–C5, Annex B)
// ---------------------------------------------------------------------------------------------

/** The app origin: API_BASE_URL's scheme, host and port (the file route is tenantless, C5). */
export function appOrigin(client: Client): string {
  return new URL(client.base).origin;
}

/** The directory a registered version's UI is served from: `/ui/modules/{id}/{uiSha256}/`. */
export function uiDirectory(published: Published): string {
  expect(published.uiSha256, `${published.id} ${published.version} has no UI`).not.toBeNull();
  return `${UI_MODULES}${published.id}/${published.uiSha256}/`;
}

export interface FileAnswer {
  readonly status: number;
  readonly headers: Record<string, string>;
  readonly body: string;
}

/** A request to the file route with no credentials at all; asserts nothing. */
export async function fetchFile(
  request: APIRequestContext,
  url: string,
  method: 'GET' | 'HEAD' | 'POST' = 'GET',
  headers: Record<string, string> = {},
): Promise<FileAnswer> {
  const response = await request.fetch(url, { method, headers, failOnStatusCode: false, maxRedirects: 0 });
  return { status: response.status(), headers: response.headers(), body: method === 'HEAD' ? '' : await response.text() };
}

/** The lowercase hex SHA-256 of `text`. */
export function hexOf(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

// ---------------------------------------------------------------------------------------------
// The UI manifest's module bundles (spec C7, Annex C)
// ---------------------------------------------------------------------------------------------

/** `GET /api/ui/manifest` as `client`; asserts `200`. */
export async function uiManifest(request: APIRequestContext, client: Client): Promise<ApiResult> {
  const result = await call(request, client, 'GET', '/api/ui/manifest');
  expect(result.status, show(result)).toBe(200);
  return result;
}

/** The manifest's stamp (spec p2/33 R25). */
export function stampOf(result: ApiResult): string {
  const data = result.body.data;
  const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
  return String(attributes.version);
}

/** The included `ui-module-bundles` the manifest's `moduleBundles` relationship names, in its order. */
export function moduleBundlesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  const relationships = isRecord(data) && isRecord(data.relationships) ? data.relationships : {};
  const related = isRecord(relationships.moduleBundles) ? relationships.moduleBundles.data : undefined;
  expect(Array.isArray(related), `moduleBundles in ${show(result)}`).toBe(true);
  const included = resourcesOf({ ...result, body: { data: Array.isArray(result.body.included) ? result.body.included : [] } });
  return (related as unknown[]).filter(isRecord).map((identifier) => {
    const found = included.find((entry) => entry.type === identifier.type && entry.id === identifier.id);
    expect(found, `included ${String(identifier.type)} ${String(identifier.id)}`).toBeDefined();
    return found as Resource;
  });
}

/** The module bundle of module `id` in `result`, or undefined. */
export function moduleBundleOf(result: ApiResult, id: string): Resource | undefined {
  return moduleBundlesOf(result).find((entry) => entry.attributes.moduleId === id);
}
