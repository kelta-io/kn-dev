/**
 * P4.01 — module versions made on the module fixture (spec:
 * kn-dev/specs/p4/01-manifest-registry.md). Not a test file.
 *
 * `publishModule` serves one module version in a fresh space of the module fixture
 * (./module-fixture.mjs): its manifest `kn-module.json`, its package document `kn-package.json` and,
 * unless `ui: false`, a UI bundle `ui/ui-manifest.json` with one asset (or the `uiBundle` a case
 * wrote, support/ui.ts), every digest correct.
 * Options change what is served, so a case can make each fault of the spec's test map. The route
 * helpers below fetch, list and delete versions, and `Versions` deletes what a case stored.
 */
import { createHash, randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, isRecord, resourceOf, resourcesOf, show, type ApiResult, type Client, type Resource } from './api';
import { sha256Hex, type FixtureResponse, type FixtureSpace, type ModuleFixture } from './module-fixture.mjs';

/** A tenant's route: its own versions plus the platform registry's (spec C16). */
export const VERSIONS = '/api/module-versions';
/** The platform registry (spec C16, C18). */
export const REGISTRY = '/api/admin/module-versions';
export const TYPE = 'module-versions';

/** The distribution's modules and their tiers (spec C21). */
export const DISTRIBUTION: Readonly<Record<string, string>> = {
  'kn-edge': 'system',
  'kn-identity': 'system',
  'kn-notify': 'platform',
  'kn-shell': 'system',
};

export type Json = Record<string, unknown>;

/** A tree file of the package document (spec C8; kn-protocol `config-plan.v1` `TreeFile`). */
export interface TreeFile {
  readonly path: string;
  readonly content: string;
}

export type FileKind = 'manifest' | 'package' | 'ui-manifest' | 'ui-asset';

/**
 * A UI bundle as a module serves it under `ui/` (spec p4/08: support/ui.ts writes them): its
 * `ui-manifest.json` bytes and each asset, at a path relative to `ui/` (`assets/<name>.js`).
 */
export interface UiBundle {
  readonly manifest: string;
  readonly assets: readonly { readonly path: string; readonly body: string }[];
}

export interface ModuleOptions {
  /** The module id (default: a fresh `acc-…`). */
  readonly id?: string;
  readonly version?: string;
  readonly tier?: 'system' | 'platform' | 'tenant';
  readonly name?: string;
  /** `package.json`'s id (default: the module id). */
  readonly packageId?: string;
  /** Package files besides `package.json`. */
  readonly packageFiles?: readonly TreeFile[];
  /** Serves a UI bundle (default true). */
  readonly ui?: boolean;
  /** The UI manifest's `name` (default: the module id). */
  readonly uiName?: string;
  /** Serves this UI bundle in place of the default one (spec p4/08; `uiName` is then unused). */
  readonly uiBundle?: UiBundle;
  /** Changes the manifest after its digests are filled in, before it is served. */
  readonly manifest?: (manifest: Json) => Json;
  /** Replaces what a file answers. The manifest still pins the honest file's digest. */
  readonly serve?: Partial<Record<FileKind, FixtureResponse>>;
  /** The fixture space's label. */
  readonly label?: string;
  /** Serves into this space instead of a fresh one (`label` is then unused; spec p4/03's installs). */
  readonly space?: FixtureSpace;
}

export interface PublishedFile {
  readonly kind: FileKind;
  /** Relative to the manifest's directory. */
  readonly path: string;
  readonly sha256: string;
  readonly bytes: number;
}

export interface Published {
  readonly id: string;
  readonly version: string;
  readonly space: FixtureSpace;
  /** The manifest's URL, as the stack fetches it. */
  readonly url: string;
  readonly manifest: Json;
  /** The manifest's bytes as served (unless `serve.manifest` replaced them). */
  readonly manifestBody: string;
  readonly manifestSha256: string;
  readonly packageSha256: string;
  readonly uiSha256: string | null;
  /** Every file the version pins, the manifest first (spec C9). */
  readonly files: readonly PublishedFile[];
}

export const MANIFEST_PATH = 'kn-module.json';
export const PACKAGE_PATH = 'kn-package.json';
export const UI_MANIFEST_PATH = 'ui/ui-manifest.json';

/** A module id no other case or run uses (`^[a-z][a-z0-9-]{1,62}$`). */
export function moduleId(prefix = 'acc'): string {
  return `${prefix}-${randomBytes(6).toString('hex')}`;
}

/** The SRI form `ui-bundle-manifest.v1` pins an asset with. */
function sri(bytes: string): string {
  return `sha256-${createHash('sha256').update(bytes, 'utf8').digest('base64')}`;
}

function size(text: string): number {
  return Buffer.byteLength(text, 'utf8');
}

/** The package document of `id` (spec C8). */
export function packageDocument(id: string, files: readonly TreeFile[] = []): string {
  const packageJson: TreeFile = {
    path: 'package.json',
    content: `${JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }, null, 2)}\n`,
  };
  return JSON.stringify({ formatVersion: 1, files: [packageJson, ...files] });
}

/** The default UI bundle: one block asset that imports nothing (spec p4/01's cases). */
function defaultUiBundle(id: string, version: string, name: string): UiBundle {
  const asset = `export function Widget() {\n  return null;\n}\n// ${id} ${version}\n`;
  const assetFile = `assets/widget-${sha256Hex(asset).slice(0, 8)}.js`;
  const manifest = JSON.stringify({
    name,
    version,
    shared: {},
    exposes: { [`${id}.widget`]: { kind: 'block', file: assetFile, export: 'Widget', imports: [] } },
    files: { [assetFile]: sri(asset) },
  });
  return { manifest, assets: [{ path: assetFile, body: asset }] };
}

/** The SRI form of `bytes` (`ui-bundle-manifest.v1` `files`). */
export function sriOf(bytes: string): string {
  return sri(bytes);
}

/** Serves one module version in a fresh space of `fixture`. */
export function publishModule(fixture: ModuleFixture, options: ModuleOptions = {}): Published {
  const id = options.id ?? moduleId();
  const version = options.version ?? '1.0.0';
  const space = options.space ?? fixture.space(options.label ?? 'module');
  const files: PublishedFile[] = [];

  const packageBody = packageDocument(options.packageId ?? id, options.packageFiles);
  const packageSha256 = sha256Hex(packageBody);
  files.push({ kind: 'package', path: PACKAGE_PATH, sha256: packageSha256, bytes: size(packageBody) });
  space.serve(PACKAGE_PATH, options.serve?.package ?? { body: packageBody });

  let uiSha256: string | null = null;
  let ui: Json | undefined;
  if (options.ui !== false) {
    const bundle = options.uiBundle ?? defaultUiBundle(id, version, options.uiName ?? id);
    uiSha256 = sha256Hex(bundle.manifest);
    files.push({ kind: 'ui-manifest', path: UI_MANIFEST_PATH, sha256: uiSha256, bytes: size(bundle.manifest) });
    space.serve(UI_MANIFEST_PATH, options.serve?.['ui-manifest'] ?? { body: bundle.manifest });
    for (const asset of bundle.assets) {
      files.push({ kind: 'ui-asset', path: `ui/${asset.path}`, sha256: sha256Hex(asset.body), bytes: size(asset.body) });
      space.serve(`ui/${asset.path}`, options.serve?.['ui-asset'] ?? { body: asset.body });
    }
    ui = { manifest: { path: UI_MANIFEST_PATH, sha256: uiSha256 } };
  }

  const honest: Json = {
    protocolVersion: 2,
    id,
    version,
    name: options.name ?? `Acceptance ${id}`,
    description: 'A module version a p4/01 case made.',
    tier: options.tier ?? 'tenant',
    package: { path: PACKAGE_PATH, sha256: packageSha256 },
    ...(ui === undefined ? {} : { ui }),
  };
  const manifest = options.manifest === undefined ? honest : options.manifest(honest);
  const manifestBody = `${JSON.stringify(manifest, null, 2)}\n`;
  const manifestSha256 = sha256Hex(manifestBody);
  files.unshift({ kind: 'manifest', path: MANIFEST_PATH, sha256: manifestSha256, bytes: size(manifestBody) });
  const url = space.serve(MANIFEST_PATH, options.serve?.manifest ?? { body: manifestBody });

  return { id, version, space, url, manifest, manifestBody, manifestSha256, packageSha256, uiSha256, files };
}

/** `POST {url, sha256?}` to `path` (a tenant fetch or a registration); asserts nothing. */
export function fetchVersion(
  request: APIRequestContext,
  client: Client,
  url: string,
  sha256?: string,
  path = VERSIONS,
): Promise<ApiResult> {
  return create(request, client, path, TYPE, sha256 === undefined ? { url } : { url, sha256 });
}

/** The versions `client` lists at `path` with `query` (e.g. `filter[moduleId]=…`). */
export async function listVersions(
  request: APIRequestContext,
  client: Client,
  query = '',
  path = VERSIONS,
): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `${path}${query === '' ? '' : `?${query}`}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** The versions of module `id` that `client` lists. */
export function versionsOf(
  request: APIRequestContext,
  client: Client,
  id: string,
  path = VERSIONS,
): Promise<Resource[]> {
  return listVersions(request, client, `filter[moduleId]=${encodeURIComponent(id)}`, path);
}

/** The error's `meta`, or an empty object. */
export function metaOf(error: { meta?: Record<string, unknown> }): Record<string, unknown> {
  return isRecord(error.meta) ? error.meta : {};
}

/** Asserts `version` is the stored form of `published` (spec C9, Annex C). */
export function expectStored(version: Resource, published: Published, source: 'tenant' | 'platform'): void {
  const attributes = version.attributes;
  expect(version.type).toBe(TYPE);
  expect(attributes.moduleId).toBe(published.id);
  expect(attributes.version).toBe(published.version);
  expect(attributes.source).toBe(source);
  expect(attributes.origin).toBe(source === 'tenant' ? 'fetched' : 'registered');
  expect(attributes.url).toBe(published.url);
  expect(attributes.manifestSha256).toBe(published.manifestSha256);
  expect(attributes.packageSha256).toBe(published.packageSha256);
  expect(attributes.uiSha256 ?? null).toBe(published.uiSha256);
  expect(attributes.withdrawn).toBe(false);
  const files = Array.isArray(attributes.files) ? attributes.files.filter(isRecord) : [];
  const stored = files.map((file) => `${file.kind} ${file.path} ${file.sha256} ${file.bytes}`).sort();
  const pinned = published.files.map((file) => `${file.kind} ${file.path} ${file.sha256} ${file.bytes}`).sort();
  expect(stored).toEqual(pinned);
  expect(attributes.bytes).toBe(published.files.reduce((sum, file) => sum + file.bytes, 0));
}

/** The resource of a `201` or `200` fetch. */
export function storedOf(result: ApiResult, status: 200 | 201 = 201): Resource {
  expect(result.status, show(result)).toBe(status);
  return resourceOf(result);
}

/** The versions a case stored, deleted after it (tenant ones by their client, registry ones by the platform admin). */
export class Versions {
  private readonly stored: { client: Client; path: string; id: string }[] = [];

  add(client: Client, result: ApiResult, path = VERSIONS): void {
    if (result.status === 201 || result.status === 200) this.stored.push({ client, path, id: resourceOf(result).id });
  }

  async drop(request: APIRequestContext): Promise<void> {
    for (const { client, path, id } of this.stored.splice(0).reverse()) {
      const result = await call(request, client, 'DELETE', `${path}/${id}`);
      expect([204, 404], `delete ${path}/${id}: ${show(result)}`).toContain(result.status);
    }
  }
}
