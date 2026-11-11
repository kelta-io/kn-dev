/**
 * Helpers for the wasm runtime's cases (spec p4/11): a scratch collection, the stub module's
 * version served by the module fixture, its fetch and its install. Not a test file.
 *
 * The stub code is built by slice p4/11 (kn-sdk-rust `crates/kn-extension/stub`, `stub-net`;
 * kn-sdk-web `packages/extension/stub`) and vendored into ../fixtures/wasm/ with its digests
 * (../fixtures/wasm/README.md). Its hook and validator act on the written record's `name`
 * (spec p4/11 → The conformance stub).
 *
 * The manifest, its package document and the fetch route `POST /api/module-versions` are slice
 * p4/01's (spec p4/01 C1, C3, C6, C8, C16, Annex A), with spec p4/11's hook and validator fields
 * (→ Capabilities in the manifest). Once p4/01's `support/modules.ts` is on main, `serveStubModule`
 * can build on its `publishModule` (`ui: false` plus a `manifest` transform).
 *
 * The install routes are slice p4/03's. Until spec p4/03 fixes them, `planInstall`,
 * `installVersion`, `setEnabled`, `installsOf` and `uninstall` follow specs/p4/README.md:
 * `tenant-modules` is a resource; an install plans a stored version, then applies with the admin's
 * consent to that plan. Where a module declares the grants its principal requests is p4/03's too
 * (spec p4/02 X2): slice p4/01's manifest is closed, so `installVersion` sends them with the
 * consent. Slice p4/03's implementer aligns these functions with its spec; no case calls the
 * routes directly.
 */
import { randomBytes } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, type APIRequestContext } from '@playwright/test';

import {
  call,
  create,
  errorsOf,
  isRecord,
  resourceOf,
  show,
  type ApiResult,
  type Client,
  uniqueName,
  until,
} from './api';
import { sha256Hex, type FixtureSpace } from './module-fixture.mjs';

// ---------------------------------------------------------------------------------------------
// Scratch collections
// ---------------------------------------------------------------------------------------------

export interface Scratch {
  readonly id: string;
  readonly name: string;
}

/** A user collection with STRING fields `name`, `note` and `code`, ready for record writes. */
export async function scratchCollection(request: APIRequestContext, client: Client): Promise<Scratch> {
  const name = uniqueName('acc_p4');
  const created = await create(request, client, '/api/collections', 'collections', { name, displayName: `Acc ${name}` });
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  for (const field of ['name', 'note', 'code']) {
    const added = await create(
      request,
      client,
      '/api/fields',
      'fields',
      { name: field, displayName: field, fieldType: 'STRING' },
      { collectionId: { data: { type: 'collections', id } } },
    );
    expect(added.status, show(added)).toBe(201);
  }
  const ready = await until(
    () => call(request, client, 'GET', `/api/${name}?page[size]=1`),
    (result) => result.status === 200,
    60_000,
  );
  expect(ready.status, show(ready)).toBe(200);
  return { id, name };
}

/** Deletes a scratch collection; any status is accepted (cleanup). */
export async function dropScratch(request: APIRequestContext, client: Client, scratch: Scratch | null): Promise<void> {
  if (scratch !== null) await call(request, client, 'DELETE', `/api/collections/${scratch.id}?confirmDestructive=true`);
}

/** Creates a record of `collection` with `attributes`; asserts nothing. */
export function writeRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return create(request, client, `/api/${collection}`, collection, attributes);
}

/** The records of `collection` whose `name` is `name`. */
export async function recordsNamed(
  request: APIRequestContext,
  client: Client,
  collection: string,
  name: string,
): Promise<Record<string, unknown>[]> {
  const listed = await call(request, client, 'GET', `/api/${collection}?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(listed.status, show(listed)).toBe(200);
  const data = listed.body.data;
  return Array.isArray(data) ? data.filter(isRecord) : [];
}

// ---------------------------------------------------------------------------------------------
// The stub code
// ---------------------------------------------------------------------------------------------

/** The vendored stub builds (../fixtures/wasm/README.md). */
export const STUB = {
  /** The component on `kn-extension`: every verdict and host function. */
  component: 'kn-extension-stub.wasm',
  /** The same behaviors as a JavaScript bundle, plus `net`. */
  bundle: 'stub.js',
  /** A component that imports `wasi:sockets`: it exists to be refused. */
  network: 'kn-extension-net.wasm',
} as const;

const FIXTURES = resolve(dirname(fileURLToPath(import.meta.url)), '..', 'fixtures', 'wasm');

/** The bytes of one vendored stub build. Fails the case with a clear message when it is missing. */
export function stubBytes(file: string): Buffer {
  try {
    return readFileSync(join(FIXTURES, file));
  } catch {
    throw new Error(`fixtures/wasm/${file} is missing: slice p4/11 vendors the stub builds (fixtures/wasm/README.md)`);
  }
}

// ---------------------------------------------------------------------------------------------
// The stub module
// ---------------------------------------------------------------------------------------------

export interface StubModuleOptions {
  /** The collection the hook and validator bind to; the principal may read, create, edit and delete it. */
  readonly collection: string;
  /** Run the JavaScript bundle instead of the component. */
  readonly javascript?: boolean;
  /** Serve a component other than the stub (STUB.network). */
  readonly file?: string;
  /** Pin this digest in the manifest instead of the served bytes' own. */
  readonly sha256?: string;
  /** A second collection the principal may read; it is the hook's one `reads` entry. */
  readonly readable?: string;
}

/** A grant the stub's principal requests (the placeholder of the header). */
export interface Grant {
  readonly collection: string;
  readonly read: boolean;
  readonly create?: boolean;
  readonly edit?: boolean;
  readonly delete?: boolean;
}

export interface StubModule {
  /** The module id: unique to the case. */
  readonly id: string;
  /** The manifest URL the stack fetches. */
  readonly url: string;
  /** The code's path, relative to the manifest (slice p4/01's `files[].path`). */
  readonly codePath: string;
  /** The capability keys. */
  readonly hook: string;
  readonly validator: string;
  /** The grants its principal requests. */
  readonly grants: readonly Grant[];
}

/** The package document of `id` (spec p4/01 C8): `package.json` only. */
function packageDocument(id: string): string {
  const packageJson = {
    path: 'package.json',
    content: `${JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }, null, 2)}\n`,
  };
  return JSON.stringify({ formatVersion: 1, files: [packageJson] });
}

/** Serves a stub module version in `space`: its manifest, its package document and its code. */
export function serveStubModule(space: FixtureSpace, options: StubModuleOptions): StubModule {
  const id = `acc-wasm-${randomBytes(6).toString('hex')}`;
  const file = options.javascript === true ? STUB.bundle : (options.file ?? STUB.component);
  const bytes = stubBytes(file);
  const codePath = `code/${file}`;
  space.serve(codePath, { body: bytes });
  const packageBody = packageDocument(id);
  space.serve('kn-package.json', { body: packageBody });

  const wasm = (exported: 'hooks' | 'validators') => ({ component: 'stub', export: exported });
  const manifest = {
    protocolVersion: 2,
    id,
    version: '1.0.0',
    name: 'Wasm stub',
    description: 'The p4/11 stub module.',
    tier: 'tenant',
    package: { path: 'kn-package.json', sha256: sha256Hex(packageBody) },
    wasmComponents: [
      {
        key: 'stub',
        path: codePath,
        sha256: options.sha256 ?? sha256Hex(bytes),
        world: 'kn:extension/write@1.0.0',
        type: options.javascript === true ? 'javascript' : 'component',
      },
    ],
    hooks: [
      {
        key: 'stub-hook',
        runtime: 'wasm',
        wasm: wasm('hooks'),
        collections: [options.collection],
        on: ['beforeCreate', 'beforeUpdate', 'beforeDelete'],
        reads: options.readable === undefined ? [] : [options.readable],
        writes: ['note'],
      },
    ],
    validators: [
      {
        key: 'stub-validator',
        runtime: 'wasm',
        wasm: wasm('validators'),
        collections: [options.collection],
        fields: ['code'],
      },
    ],
  };
  const url = space.serve('kn-module.json', { body: `${JSON.stringify(manifest, null, 2)}\n` });
  const grants: Grant[] = [{ collection: options.collection, read: true, create: true, edit: true, delete: true }];
  if (options.readable !== undefined) grants.push({ collection: options.readable, read: true });
  return { id, url, codePath, hook: 'stub-hook', validator: 'stub-validator', grants };
}

// ---------------------------------------------------------------------------------------------
// Fetch (slice p4/01) and install (slice p4/03; see the header)
// ---------------------------------------------------------------------------------------------

/** Fetches the module version at `url` into the tenant's store (spec p4/01 C16); asserts nothing. */
export function fetchVersion(request: APIRequestContext, client: Client, url: string): Promise<ApiResult> {
  return create(request, client, '/api/module-versions', 'module-versions', { url });
}

/** The tenant's stored versions of module `moduleId`. */
export async function versionsOf(request: APIRequestContext, client: Client, moduleId: string): Promise<unknown[]> {
  const listed = await call(
    request,
    client,
    'GET',
    `/api/module-versions?filter[moduleId]=${encodeURIComponent(moduleId)}`,
  );
  expect(listed.status, show(listed)).toBe(200);
  return Array.isArray(listed.body.data) ? listed.body.data : [];
}

/** Deletes a stored version; any status is accepted (cleanup, after its uninstall). */
export async function dropVersion(request: APIRequestContext, client: Client, versionId: string | null): Promise<void> {
  if (versionId !== null) await call(request, client, 'DELETE', `/api/module-versions/${versionId}`);
}

export interface Install {
  readonly id: string;
  /** The stored version it installed. */
  readonly versionId: string;
}

/** Plans an install of the stored version `versionId`; asserts nothing. */
export function planInstall(request: APIRequestContext, client: Client, versionId: string): Promise<ApiResult> {
  return create(request, client, '/api/tenant-module-plans', 'tenant-module-plans', { moduleVersionId: versionId });
}

/** The blocker codes of a plan answer: its error codes, or its `blockers[].code`. */
export function blockerCodes(plan: ApiResult): string[] {
  const codes = errorsOf(plan)
    .map((error) => error.code)
    .filter((code): code is string => typeof code === 'string');
  const data = plan.body.data;
  const blockers = isRecord(data) && isRecord(data.attributes) ? data.attributes.blockers : undefined;
  if (Array.isArray(blockers)) {
    for (const blocker of blockers) if (isRecord(blocker) && typeof blocker.code === 'string') codes.push(blocker.code);
  }
  return codes;
}

/** Installs the stored version `versionId` with the admin's consent to its plan and `grants`. */
export async function installVersion(
  request: APIRequestContext,
  client: Client,
  versionId: string,
  grants: readonly Grant[],
): Promise<Install> {
  const plan = await planInstall(request, client, versionId);
  expect(plan.status, show(plan)).toBe(201);
  expect(blockerCodes(plan), show(plan)).toEqual([]);
  const planned = resourceOf(plan);
  const installed = await create(request, client, '/api/tenant-modules', 'tenant-modules', {
    moduleVersionId: versionId,
    consent: { plan: planned.id, digest: planned.attributes.digest, grants },
  });
  expect(installed.status, show(installed)).toBe(201);
  return { id: resourceOf(installed).id, versionId };
}

/** Fetches the served `stub` module and installs it. */
export async function fetchAndInstall(request: APIRequestContext, client: Client, stub: StubModule): Promise<Install> {
  const fetched = await fetchVersion(request, client, stub.url);
  expect(fetched.status, show(fetched)).toBe(201);
  return installVersion(request, client, resourceOf(fetched).id, stub.grants);
}

/** Enables or disables an install. */
export async function setEnabled(request: APIRequestContext, client: Client, install: Install, enabled: boolean): Promise<void> {
  const changed = await call(request, client, 'PATCH', `/api/tenant-modules/${install.id}`, {
    data: { type: 'tenant-modules', id: install.id, attributes: { enabled } },
  });
  expect(changed.status, show(changed)).toBe(200);
}

/** The tenant's installs of module `moduleId`. */
export async function installsOf(request: APIRequestContext, client: Client, moduleId: string): Promise<unknown[]> {
  const listed = await call(request, client, 'GET', `/api/tenant-modules?filter[moduleId][eq]=${encodeURIComponent(moduleId)}`);
  expect(listed.status, show(listed)).toBe(200);
  return Array.isArray(listed.body.data) ? listed.body.data : [];
}

/** Uninstalls, then deletes the stored version; any status is accepted (cleanup). */
export async function uninstall(request: APIRequestContext, client: Client, install: Install | null): Promise<void> {
  if (install === null) return;
  await call(request, client, 'DELETE', `/api/tenant-modules/${install.id}?confirmDestructive=true`);
  await dropVersion(request, client, install.versionId);
}
