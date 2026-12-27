/**
 * P4.03 install, consent, upgrade, uninstall (kn-dev specs/p4/03-install-consent.md §6).
 *
 * Kelta Next only. Each case serves module versions from the suite's module fixture
 * (support/modules.ts), fetches them by URL (spec p4/01), and plans and applies through
 * support/installs.ts. A module with a base URL is a fixture space: the lifecycle notices
 * (spec C22) reach `{space}/lifecycle`, and the case's handler answers them. Every module and
 * collection a case makes has a fresh name, and each case removes what it made.
 *
 * One worker runs the file in order (playwright.config.ts).
 */
import { storedId } from '../../support/wire';
import type { APIRequestContext } from '@playwright/test';

import { expect, test } from '../support/test';
import {
  admin,
  anonymous,
  call,
  create,
  errorsOf,
  expectError,
  isRecord,
  member,
  need,
  platformAdmin,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from '../support/api';
import {
  ACKNOWLEDGE,
  APPLIES,
  INSTALLS,
  PLANS,
  applyOf,
  awaitInstall,
  awaitNotice,
  baseUrlOf,
  blockersOf,
  digestOf,
  dropVersionQuietly,
  installIdOf,
  installVersion,
  noticesOf,
  noticesSettled,
  patchEnabled,
  permissionsOf,
  planAndApply,
  planAttributes,
  planOf,
  publishWithBaseUrl,
  readInstall,
  relatedId,
  section,
  stepsOf,
  storeVersion,
  uninstallQuietly,
  warningsOf,
  type Finding,
  type ObjectGrant,
  type PlanRequest,
} from '../support/installs';
import type { FixtureHandler, FixtureResponse, FixtureSpace, ModuleFixture } from '../support/module-fixture.mjs';
import {
  REGISTRY,
  VERSIONS,
  fetchVersion,
  moduleId,
  publishModule,
  storedOf,
  versionsOf,
  type Json,
  type ModuleOptions,
  type TreeFile,
} from '../support/modules';
import { principalClient } from '../support/principals';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';

// ---------------------------------------------------------------------------------------------
// Package files (spec C6, C7: `records/<type>.json` are the items of config type `<type>`)
// ---------------------------------------------------------------------------------------------

function records(type: string, rows: readonly Json[]): TreeFile {
  return { path: `records/${type}.json`, content: `${JSON.stringify({ collection: type, records: rows }, null, 2)}\n` };
}

function collectionRow(name: string, idPrefix: string, displayName = `Acc ${name}`): Json {
  return { name, displayName, idPrefix };
}

function fieldRow(collection: string, name: string): Json {
  return { collectionId: collection, name, fieldType: 'STRING', displayName: name };
}

function permissionRow(name: string, extra: Json = {}): Json {
  return {
    name,
    displayName: `Acc ${name}`,
    description: 'An acceptance permission a module defines',
    category: 'Acceptance',
    sortOrder: 10,
    setupGrade: false,
    platformOnly: false,
    dataActions: [],
    ...extra,
  };
}

/** A fresh random suffix of upper-case letters and digits. */
function suffix(): string {
  return Math.random().toString(36).slice(2, 10).toUpperCase();
}

/** A permission name no other case or run uses, in module `module`'s namespace (spec C7: `ACC_X__`). */
function permissionName(module: string): string {
  return `${module.toUpperCase().replace(/-/g, '_')}__${suffix()}`;
}

/** A user collection name no other case or run uses. */
function collectionName(): string {
  return uniqueName('acc_p403');
}

// ---------------------------------------------------------------------------------------------
// Cleanup
// ---------------------------------------------------------------------------------------------

/** What one case made, removed after it in reverse order; any outcome is accepted. */
class Made {
  private readonly installs: string[] = [];
  private readonly versions: string[] = [];
  private readonly registered: string[] = [];
  private readonly rows: { path: string; client: Client }[] = [];

  install(id: string): string {
    this.installs.push(id);
    return id;
  }

  version(id: string): string {
    this.versions.push(id);
    return id;
  }

  registryVersion(id: string): string {
    this.registered.push(id);
    return id;
  }

  row(path: string, client: Client = admin): void {
    this.rows.push({ path, client });
  }

  async drop(request: APIRequestContext): Promise<void> {
    for (const id of this.installs.splice(0).reverse()) await uninstallQuietly(request, admin, id);
    for (const id of this.versions.splice(0).reverse()) await dropVersionQuietly(request, admin, id);
    if (platformAdmin !== null) {
      for (const id of this.registered.splice(0).reverse()) await call(request, platformAdmin, 'DELETE', `${REGISTRY}/${id}`);
    }
    for (const { path, client } of this.rows.splice(0).reverse()) await call(request, client, 'DELETE', path);
  }
}

let made = new Made();

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

interface Served {
  readonly id: string;
  readonly versionId: string;
}

/**
 * Publishes a version of module `options.id` whose base URL is `base` (or none when `base` is
 * null), with `grants` as its `permissions`, and stores it in tenant A.
 */
async function serve(
  request: APIRequestContext,
  fixture: ModuleFixture,
  base: FixtureSpace | null,
  options: ModuleOptions & { readonly grants?: readonly ObjectGrant[]; readonly system?: readonly string[] } = {},
): Promise<Served> {
  const { grants, system, ...rest } = options;
  const transform = rest.manifest;
  const withGrants = (manifest: Json): Json => {
    const granted = grants === undefined && system === undefined ? manifest : { ...manifest, permissions: permissionsOf(grants ?? [], system) };
    return transform === undefined ? granted : transform(granted);
  };
  const published =
    base === null
      ? publishModule(fixture, { ...rest, manifest: withGrants })
      : publishWithBaseUrl(fixture, base, { ...rest, manifest: withGrants });
  const versionId = made.version(await storeVersion(request, admin, published));
  return { id: published.id, versionId };
}

/** A base URL space whose `lifecycle` path answers with `handler` (default: acknowledge). */
function moduleSpace(fixture: ModuleFixture, label: string, handler: FixtureResponse | FixtureHandler = ACKNOWLEDGE): FixtureSpace {
  const space = fixture.space(label);
  space.serve('lifecycle', handler);
  return space;
}

/** Installs `versionId` and records it for cleanup; returns the install's id. */
async function install(request: APIRequestContext, versionId: string): Promise<string> {
  return made.install(await installVersion(request, admin, versionId));
}

/** Waits until the install is active and every notice settled. */
function awaitActive(request: APIRequestContext, installId: string): Promise<Resource> {
  return awaitInstall(request, admin, installId, (a) => a.status === 'active' && noticesSettled(a));
}

function codes(found: readonly Finding[]): string[] {
  return found.map((finding) => finding.code);
}

function expectFinding(found: readonly Finding[], code: string, where: Partial<Finding> = {}): Finding {
  const match = found.find(
    (finding) =>
      finding.code === code &&
      (where.pointer === undefined || finding.pointer === where.pointer) &&
      (where.meta === undefined || Object.entries(where.meta).every(([key, value]) => finding.meta?.[key] === value)),
  );
  expect(match, `${code} ${JSON.stringify(where)} in ${JSON.stringify(found)}`).toBeDefined();
  return match as Finding;
}

function stepFor(steps: readonly Record<string, unknown>[], type: string, key: string): Record<string, unknown> | undefined {
  return steps.find((step) => step.type === type && step.key === key);
}

/** The tenant's user collection named `name`, or null. */
async function collectionNamed(request: APIRequestContext, name: string): Promise<Resource | null> {
  const listed = await call(request, admin, 'GET', `/api/collections?filter[name][eq]=${encodeURIComponent(name)}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed)[0] ?? null;
}

/** The config item's `provenance` (spec p2/08 `config-items`), or null when there is none. */
async function provenanceOf(request: APIRequestContext, type: string, key: string): Promise<string | null> {
  const listed = await call(request, admin, 'GET', `/api/admin/config/types/${type}/items?filter[key]=${encodeURIComponent(key)}`);
  expect(listed.status, show(listed)).toBe(200);
  const item = resourcesOf(listed)[0];
  return item === undefined ? null : String(item.attributes.provenance);
}

/** Creates a collection as the admin, with one `STRING` field `label`; returns its ids. */
async function scratchWithField(request: APIRequestContext): Promise<{ id: string; name: string; fieldId: string; idPrefix: string }> {
  const name = collectionName();
  const prefixes = await packagePrefixes(request, admin, call, [name]);
  const collection = await create(request, admin, '/api/collections', 'collections', { name, displayName: `Acc ${name}`, idPrefix: packagePrefix(prefixes, name) });
  expect(collection.status, show(collection)).toBe(201);
  const id = resourceOf(collection).id;
  made.row(`/api/collections/${id}?confirmDestructive=true`);
  const field = await create(
    request,
    admin,
    '/api/fields',
    'fields',
    { name: 'label', displayName: 'Label', fieldType: 'STRING' },
    { collectionId: { data: { type: 'collections', id } } },
  );
  expect(field.status, show(field)).toBe(201);
  const ready = await until(() => call(request, admin, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name, fieldId: resourceOf(field).id, idPrefix: String(resourceOf(collection).attributes.idPrefix) };
}

/** Writes one record into user collection `name` as the admin, once its route answers. */
async function addRecord(request: APIRequestContext, name: string): Promise<void> {
  const ready = await until(() => call(request, admin, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  const written = await create(request, admin, `/api/${name}`, name, { label: 'kept' });
  expect(written.status, show(written)).toBe(201);
}

/** Hides `fieldId` from the System Administrator profile, the admin's (spec p2/24); removed after the case. */
async function hideFromAdmin(request: APIRequestContext, fieldId: string): Promise<void> {
  const profiles = await call(request, admin, 'GET', `/api/profiles?filter[name][eq]=${encodeURIComponent('System Administrator')}`);
  expect(profiles.status, show(profiles)).toBe(200);
  const profileId = resourcesOf(profiles)[0]?.id;
  expect(profileId, show(profiles)).toBeDefined();
  const grant = await create(
    request,
    admin,
    '/api/profile-field-permissions',
    'profile-field-permissions',
    { visibility: 'HIDDEN' },
    {
      profileId: { data: { type: 'profiles', id: profileId } },
      fieldId: { data: { type: 'fields', id: fieldId } },
    },
  );
  expect(grant.status, show(grant)).toBe(201);
  made.row(`/api/profile-field-permissions/${resourceOf(grant).id}`);
}

/** A personal access token of the admin (spec p1/09b), revoked after the case. */
async function adminPat(request: APIRequestContext): Promise<Client> {
  const expiresAt = new Date(Date.now() + 3_600_000).toISOString();
  const minted = await create(request, admin, '/api/me/tokens', 'personal-access-tokens', { name: uniqueName('acc_p403_pat'), expiresAt });
  expect(minted.status, show(minted)).toBe(201);
  const resource = resourceOf(minted);
  made.row(`/api/me/tokens/${resource.id}`);
  return { label: 'a PAT of the tenant A admin', base: admin.base, token: registerSecret(String(resource.attributes.token)) };
}

/** A handler that answers `statuses` in turn, then acknowledges. */
function answering(...statuses: number[]): FixtureHandler {
  let index = 0;
  return () => {
    const status = statuses[index];
    index += 1;
    return status === undefined ? ACKNOWLEDGE : { status, body: '{}', contentType: 'application/json' };
  };
}

function metaOf(result: ApiResult, code: string): Record<string, unknown> {
  const error = errorsOf(result).find((entry) => entry.code === code);
  expect(error, show(result)).toBeDefined();
  return error?.meta ?? {};
}

/** The blockers in an apply's `409 PLAN_BLOCKED` or `MODULE_ENABLE_BLOCKED` answer. */
function metaBlockers(result: ApiResult, code: string): Finding[] {
  const blockers = metaOf(result, code).blockers;
  return Array.isArray(blockers) ? blockers.filter((entry): entry is Finding => isRecord(entry) && typeof entry.code === 'string') : [];
}

const ZERO_DIGEST = '0'.repeat(64);

test.beforeEach(() => {
  made = new Made();
});

test.afterEach(async ({ request }) => {
  await made.drop(request);
});

test.describe('P4.03 install, consent, upgrade, uninstall', forSlice('p4/03'), () => {
  // ---------------------------------------------------------------------------------------------
  // The plan
  // ---------------------------------------------------------------------------------------------

  test('a plan lists the grants, egress hosts, credential reads and package steps and writes nothing', async ({ request, moduleFixture }) => {
    // spec R1, C2, C5
    const id = moduleId();
    const collection = collectionName();
    const permission = permissionName(id);
    const base = moduleSpace(moduleFixture, 'p403-plan');
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const served = await serve(request, moduleFixture, base, {
      id,
      packageFiles: [
        records('collections', [collectionRow(collection, packagePrefix(prefixes, collection))]),
        records('fields', [fieldRow(collection, 'title')]),
        records('permissions', [permissionRow(permission)]),
      ],
      grants: [{ collection, actions: ['read', 'create'] }],
      system: [permission, 'VIEW_ALL_DATA'],
      manifest: (manifest) => ({
        ...manifest,
        egress: { hosts: ['api.example.com:443'] },
        credentials: [{ key: 'acc-relay', type: 'smtp-login' }],
      }),
    });

    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    const attributes = planAttributes(plan);
    expect(plan.headers['cache-control'] ?? '', show(plan)).toContain('no-store');
    expect(attributes).toMatchObject({ operation: 'install', moduleId: served.id, fromVersion: null, toVersion: '1.0.0', empty: false });
    expect(blockersOf(plan), show(plan)).toEqual([]);

    const consent = section(plan, 'consent');
    const grants = consent.grants as { system: Json[]; objects: Json[] };
    expect(grants.system).toContainEqual(expect.objectContaining({ name: 'API_ACCESS' }));
    expect(grants.system).toContainEqual(expect.objectContaining({ name: permission, own: true }));
    expect(grants.system).toContainEqual(expect.objectContaining({ name: 'VIEW_ALL_DATA', setupGrade: true, dataWide: true, own: false }));
    expect(grants.objects).toContainEqual(expect.objectContaining({ collection, actions: ['read', 'create'], own: true }));
    const origin = new URL(baseUrlOf(base));
    const egress = consent.egress as string[];
    expect(egress[0]).toBe(`${origin.hostname}:${origin.port === '' ? '443' : origin.port}`);
    expect(egress).toContain('api.example.com:443');
    expect(consent.credentials).toContainEqual(expect.objectContaining({ key: 'acc-relay', type: 'smtp-login', present: false }));
    expectFinding(warningsOf(plan), 'CREDENTIAL_MISSING', { pointer: '/credentials/0' });

    const steps = stepsOf(plan);
    expect(stepFor(steps, 'collections', collection)).toMatchObject({ action: 'create', decision: 'create' });
    expect(stepFor(steps, 'fields', `${collection}.title`)).toMatchObject({ action: 'create', decision: 'create' });
    expect(stepFor(steps, 'permissions', permission)).toMatchObject({ action: 'create', decision: 'create' });

    // a plan writes nothing
    expect(await collectionNamed(request, collection)).toBeNull();
    const installs = await call(request, admin, 'GET', `${INSTALLS}?filter[moduleId][eq]=${served.id}`);
    expect(resourcesOf(installs)).toEqual([]);
    const applies = await call(request, admin, 'GET', `${APPLIES}?filter[moduleId][eq]=${served.id}`);
    expect(resourcesOf(applies)).toEqual([]);
    expect(noticesOf(base)).toEqual([]);
  });

  test('a plan is not stored and its id is its digest', async ({ request, moduleFixture }) => {
    // spec C2, C13
    const served = await serve(request, moduleFixture, null);
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const first = await planOf(request, admin, planned);
    const second = await planOf(request, admin, planned);
    const digest = digestOf(first);
    expect(digest).toMatch(/^[0-9a-f]{64}$/);
    expect(digestOf(second)).toBe(digest);
    expect(first.headers.location).toBeUndefined();
    const read = await call(request, admin, 'GET', `${PLANS}/${digest}`);
    expect([404, 405], show(read)).toContain(read.status);
  });

  test('the install resource takes only enabled, and plans and applies are its only writers', async ({ request, moduleFixture }) => {
    // spec C1, C3: read-only system collections with one dedicated write route each
    const served = await serve(request, moduleFixture, null);
    const { applied } = await planAndApply(request, admin, { operation: 'install', versionId: served.versionId });
    const installId = made.install(installIdOf(applied));

    const other = await call(request, admin, 'PATCH', `${INSTALLS}/${installId}`, {
      data: { type: 'tenant-modules', id: installId, attributes: { version: '9.9.9' } },
    });
    expect(other.status, show(other)).toBe(400);
    expect(errorsOf(other).some((error) => error.source?.pointer === '/data/attributes/version'), show(other)).toBe(true);
    expectError(await create(request, admin, INSTALLS, 'tenant-modules', { moduleId: served.id }), 403, 'READ_ONLY_COLLECTION');
    expectError(await call(request, admin, 'DELETE', `${INSTALLS}/${installId}`), 403, 'READ_ONLY_COLLECTION');
    expectError(await call(request, admin, 'DELETE', `${APPLIES}/${resourceOf(applied).id}`), 403, 'READ_ONLY_COLLECTION');
    expect(resourceOf(await readInstall(request, admin, installId)).attributes).toMatchObject({ version: '1.0.0', enabled: true });
  });

  test('a member cannot plan, apply or change an install, and anonymous is 401', async ({ request, moduleFixture }) => {
    // spec R18, C4
    const standard = need(member, 'needs MEMBER_TOKEN');
    const served = await serve(request, moduleFixture, null);
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const digest = digestOf(await planOf(request, admin, planned));
    const installId = await install(request, served.versionId);

    expectError(await planOf(request, standard, planned), 403, 'FORBIDDEN');
    expectError(await applyOf(request, standard, planned, digest), 403, 'FORBIDDEN');
    expectError(await patchEnabled(request, standard, installId, false), 403, 'FORBIDDEN');
    expect((await readInstall(request, standard, installId)).status).toBe(403);

    expect((await planOf(request, anonymous, planned)).status).toBe(401);
    expect((await call(request, anonymous, 'GET', INSTALLS)).status).toBe(401);
    expect((await call(request, anonymous, 'GET', APPLIES)).status).toBe(401);
  });

  test('a personal access token may plan and disable but not install, enable or uninstall', async ({ request, moduleFixture }) => {
    // spec C4
    const pat = await adminPat(request);
    const served = await serve(request, moduleFixture, null);
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };

    const plan = await planOf(request, pat, planned);
    expect(plan.status, show(plan)).toBe(200);
    const refused = await applyOf(request, pat, planned, digestOf(plan));
    expect(refused.status, show(refused)).toBe(403);
    expect((await call(request, admin, 'GET', `${INSTALLS}?filter[moduleId][eq]=${served.id}`)).body.data).toEqual([]);

    const installId = await install(request, served.versionId);
    const disabled = await patchEnabled(request, pat, installId, false);
    expect(disabled.status, show(disabled)).toBe(200);
    expect(resourceOf(disabled).attributes).toMatchObject({ enabled: false, status: 'disabled' });
    expectError(await patchEnabled(request, pat, installId, true), 403, 'MODULE_CONSENT_NEEDS_SESSION');

    const uninstalling: PlanRequest = { operation: 'uninstall', installId };
    const uninstallPlan = await planOf(request, pat, uninstalling);
    expect(uninstallPlan.status, show(uninstallPlan)).toBe(200);
    expect((await applyOf(request, pat, uninstalling, digestOf(uninstallPlan), true)).status).toBe(403);
    expect((await readInstall(request, admin, installId)).status).toBe(200);
  });

  test('a distribution version is not a tenant install', async ({ request }) => {
    // spec C2 (spec p4/01 C4: `system` and `platform` tiers are platform-scoped)
    for (const id of ['kn-notify', 'kn-edge']) {
      const versions = await versionsOf(request, admin, id);
      expect(versions.length, `${id} is listed`).toBeGreaterThan(0);
      const plan = await planOf(request, admin, { operation: 'install', versionId: versions[0].id });
      expectError(plan, 422, 'TIER_NOT_ALLOWED');
    }
  });

  test('an upgrade to another module, an unresolved reference, an unsupported list and a missing port are refused', async ({ request, moduleFixture }) => {
    // spec C2 (MODULE_ID_MISMATCH), C6 (REFERENCE_UNRESOLVED), C10 (MODULE_CAPABILITY_UNSUPPORTED), C12
    const first = await serve(request, moduleFixture, null);
    const installId = await install(request, first.versionId);
    const other = await serve(request, moduleFixture, null, { version: '2.0.0' });
    expectError(await planOf(request, admin, { operation: 'upgrade', installId, versionId: other.versionId }), 422, 'MODULE_ID_MISMATCH');

    const missing = collectionName();
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [records('fields', [fieldRow(missing, 'title')])],
      manifest: (manifest) => ({
        ...manifest,
        requires: [
          { port: 'acc-p403.none', version: 1 },
          { port: 'acc-p403.maybe', version: 1, optional: true },
        ],
      }),
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    const blockers = blockersOf(plan);
    expectFinding(blockers, 'REFERENCE_UNRESOLVED', { meta: { file: 'records/fields.json' } });
    expectFinding(blockers, 'PORT_UNAVAILABLE', { pointer: '/requires/0' });
    expectFinding(warningsOf(plan), 'PORT_UNAVAILABLE', { pointer: '/requires/1' });
    expect(blockers.filter((found) => found.pointer === '/requires/1')).toEqual([]);
  });

  test('an unknown or ungrantable name, and a write on a system collection, are blockers at their pointers', async ({ request, moduleFixture }) => {
    // spec C4 (the catalog flags), C9 (the grantable rule; spec p4/02 C15a)
    const scratch = await scratchWithField(request);
    const served = await serve(request, moduleFixture, null, {
      manifest: (manifest) => ({
        ...manifest,
        permissions: {
          system: ['ACC_P403_NO_SUCH_PERMISSION', 'MANAGE_USERS', 'MANAGE_MODULES', 'MODIFY_ALL_DATA'],
          objects: [
            { collection: 'acc_p403_no_such_collection', actions: ['read'] },
            { collection: 'users', actions: ['read', 'edit'] },
            { collection: scratch.name, actions: ['read'] },
          ],
          fields: [{ collection: scratch.name, field: 'no_such_field', visibility: 'HIDDEN' }],
        },
      }),
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    const blockers = blockersOf(plan);
    expectFinding(blockers, 'PERMISSION_UNKNOWN', { pointer: '/permissions/system/0' });
    expectFinding(blockers, 'PERMISSION_NOT_GRANTABLE', { pointer: '/permissions/system/1', meta: { reason: 'catalog' } });
    expectFinding(blockers, 'PERMISSION_NOT_GRANTABLE', { pointer: '/permissions/system/2', meta: { reason: 'catalog' } });
    // MODIFY_ALL_DATA writes the grant rows (their `writePermission`) and has write data actions
    expectFinding(blockers, 'PERMISSION_NOT_GRANTABLE', { pointer: '/permissions/system/3', meta: { reason: 'system-write' } });
    expectFinding(blockers, 'COLLECTION_UNKNOWN', { pointer: '/permissions/objects/0/collection' });
    expectFinding(blockers, 'SYSTEM_COLLECTION_WRITE', { pointer: '/permissions/objects/1/actions' });
    expectFinding(blockers, 'FIELD_UNKNOWN', { pointer: '/permissions/fields/0/field' });
    expect(codes(blockers).filter((code) => code === 'SYSTEM_COLLECTION_WRITE')).toHaveLength(1);
  });

  test('a field hidden from the admin must be hidden from the principal', async ({ request, moduleFixture }) => {
    // spec C9 (d): the bound is the consenting admin's own access
    const scratch = await scratchWithField(request);
    await hideFromAdmin(request, scratch.fieldId);

    const open = await serve(request, moduleFixture, null, { grants: [{ collection: scratch.name, actions: ['read'] }] });
    const blocked = await planOf(request, admin, { operation: 'install', versionId: open.versionId });
    const exceeds = expectFinding(blockersOf(blocked), 'CONSENT_EXCEEDS_CALLER');
    expect(JSON.stringify(exceeds.meta ?? {})).toContain('label');

    const hidden = await serve(request, moduleFixture, null, {
      manifest: (manifest) => ({
        ...manifest,
        permissions: {
          objects: [{ collection: scratch.name, actions: ['read'] }],
          fields: [{ collection: scratch.name, field: 'label', visibility: 'HIDDEN' }],
        },
      }),
    });
    const allowed = await planOf(request, admin, { operation: 'install', versionId: hidden.versionId });
    expect(codes(blockersOf(allowed))).not.toContain('CONSENT_EXCEEDS_CALLER');
  });

  test("an adopted collection is the tenant's, so the consent bound applies to it", async ({ request, moduleFixture }) => {
    // spec C8, C9: only rows this install creates are its own; an adopted one is bounded
    const scratch = await scratchWithField(request);
    await hideFromAdmin(request, scratch.fieldId);
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [records('collections', [collectionRow(scratch.name, scratch.idPrefix)])],
      grants: [{ collection: scratch.name, actions: ['read', 'edit'] }],
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    expect(stepFor(stepsOf(plan), 'collections', scratch.name)).toMatchObject({ decision: 'adopt' });
    const grants = section(plan, 'consent').grants as { objects: Json[] };
    expect(grants.objects).toContainEqual(expect.objectContaining({ collection: scratch.name, own: false }));
    const exceeds = expectFinding(blockersOf(plan), 'CONSENT_EXCEEDS_CALLER');
    expect(JSON.stringify(exceeds.meta ?? {})).toContain('label');
  });

  test('a package of a system collection or of record data is not allowed', async ({ request, moduleFixture }) => {
    // spec C7
    const scratch = await scratchWithField(request);
    // A complete definition, so the version passes spec p4/01's structural check and the plan
    // refuses the type.
    const defined = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [defined]);
    const definition: TreeFile = {
      path: `collections/${defined}.json`,
      content: `${JSON.stringify(
        { name: defined, displayName: 'A packaged definition', idPrefix: packagePrefix(prefixes, defined), table: defined, fields: [{ name: 'label', type: 'STRING' }] },
        null,
        2,
      )}\n`,
    };
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [definition, records(scratch.name, [{ label: 'seeded' }])],
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    const blockers = blockersOf(plan);
    expectFinding(blockers, 'PACKAGE_TYPE_NOT_ALLOWED', { meta: { file: definition.path } });
    expectFinding(blockers, 'PACKAGE_TYPE_NOT_ALLOWED', { meta: { file: `records/${scratch.name}.json` } });
  });

  test('a module permission outside its rules, a package flow and a package grant row are blockers', async ({ request, moduleFixture }) => {
    // spec C7: the module's name prefix, no data actions, and the `moduleWrite` allowlist. Spec
    // p5/14 C7: a package grant row may name only a permission the same package declares, so a
    // grant of a core permission (`API_ACCESS`) is refused.
    const id = moduleId();
    const withData = permissionName(id);
    const unprefixed = `ACC_P403_${suffix()}`;
    const invalidFlow = uniqueName('acc_p403_flow');
    const served = await serve(request, moduleFixture, null, {
      id,
      packageFiles: [
        records('permissions', [permissionRow(withData, { dataActions: ['read'] }), permissionRow(unprefixed)]),
        records('flows', [{ name: invalidFlow, displayName: 'An incomplete packaged flow' }]),
        records('profile-system-permissions', [{ profileId: 'System Administrator', permissionName: 'API_ACCESS' }]),
      ],
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    const blockers = blockersOf(plan);
    expectFinding(blockers, 'MODULE_PERMISSION_NOT_ALLOWED', { meta: { file: 'records/permissions.json', key: withData } });
    expectFinding(blockers, 'MODULE_PERMISSION_NOT_ALLOWED', { meta: { file: 'records/permissions.json', key: unprefixed } });
    // p8/25 R19 allows a valid packaged flow. This incomplete row must still be refused.
    expectFinding(blockers, 'PACKAGE_ROW_INVALID', { meta: { file: 'records/flows.json', key: invalidFlow } });
    expectFinding(blockers, 'MODULE_PERMISSION_NOT_ALLOWED', {
      meta: { type: 'profile-system-permissions', file: 'records/profile-system-permissions.json' },
    });
  });

  test('a row another package owns is a conflict', async ({ request, moduleFixture }) => {
    // spec C8: another module's collection is never adopted
    const shared = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [shared]);
    const first = await serve(request, moduleFixture, null, { packageFiles: [records('collections', [collectionRow(shared, packagePrefix(prefixes, shared))])] });
    await install(request, first.versionId);
    const second = await serve(request, moduleFixture, null, { packageFiles: [records('collections', [collectionRow(shared, packagePrefix(prefixes, shared))])] });
    const plan = await planOf(request, admin, { operation: 'install', versionId: second.versionId });
    expectFinding(blockersOf(plan), 'MODULE_PACKAGE_CONFLICT', { meta: { type: 'collections', key: shared, owner: `module:${first.id}` } });
  });

  // ---------------------------------------------------------------------------------------------
  // The apply
  // ---------------------------------------------------------------------------------------------

  test('an apply with another digest is PLAN_STALE with the current one', async ({ request, moduleFixture }) => {
    // spec R3, C14
    const served = await serve(request, moduleFixture, null);
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const digest = digestOf(await planOf(request, admin, planned));
    const stale = await applyOf(request, admin, planned, ZERO_DIGEST);
    expectError(stale, 409, 'PLAN_STALE');
    expect(metaOf(stale, 'PLAN_STALE').currentPlanDigest).toBe(digest);
    expect((await call(request, admin, 'GET', `${INSTALLS}?filter[moduleId][eq]=${served.id}`)).body.data).toEqual([]);
  });

  test('an apply of a blocked plan is PLAN_BLOCKED', async ({ request, moduleFixture }) => {
    // spec R2, C14
    const served = await serve(request, moduleFixture, null, { system: ['ACC_P403_NO_SUCH_PERMISSION'] });
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const plan = await planOf(request, admin, planned);
    expectFinding(blockersOf(plan), 'PERMISSION_UNKNOWN');
    const refused = await applyOf(request, admin, planned, digestOf(plan));
    expectError(refused, 409, 'PLAN_BLOCKED');
    expectFinding(metaBlockers(refused, 'PLAN_BLOCKED'), 'PERMISSION_UNKNOWN', { pointer: '/permissions/system/0' });
  });

  test('an install creates the install, its principal, its package rows and its consent record', async ({ request, moduleFixture }) => {
    // spec R5, R6, C3, C14, C16, C17
    const id = moduleId();
    const collection = collectionName();
    const permission = permissionName(id);
    const base = moduleSpace(moduleFixture, 'p403-install');
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const served = await serve(request, moduleFixture, base, {
      id,
      packageFiles: [records('collections', [collectionRow(collection, packagePrefix(prefixes, collection))]), records('permissions', [permissionRow(permission)])],
      grants: [{ collection, actions: ['read', 'create'] }],
      system: [permission],
    });
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const { plan, applied } = await planAndApply(request, admin, planned);
    const installId = made.install(installIdOf(applied));

    const record = resourceOf(applied);
    expect(record.type).toBe('tenant-module-applies');
    expect(applied.headers.location ?? '').toContain(`${APPLIES}/${record.id}`);
    expect(record.attributes).toMatchObject({
      operation: 'install',
      moduleId: served.id,
      fromVersion: null,
      toVersion: '1.0.0',
      planDigest: digestOf(plan),
      widened: [],
      allowDestructive: false,
    });
    expect(JSON.stringify(record.attributes.grants)).toContain(permission);
    expect(record.attributes.manifestSha256).toMatch(/^[0-9a-f]{64}$/);
    const logged = await call(request, admin, 'GET', `${APPLIES}?filter[moduleId][eq]=${served.id}`);
    expect(resourcesOf(logged).map((row) => row.id)).toEqual([record.id]);

    const installed = await awaitActive(request, installId);
    expect(installed.attributes).toMatchObject({
      moduleId: served.id,
      version: '1.0.0',
      enabled: true,
      source: 'tenant',
      origin: 'fetched',
      baseUrl: baseUrlOf(base),
      lastError: null,
      acknowledgedVersion: '1.0.0',
    });
    const grants = installed.attributes.grants as { system: string[]; objects: Json[] };
    expect(grants.system).toEqual(expect.arrayContaining(['API_ACCESS', permission]));
    expect(grants.objects).toContainEqual({ collection, actions: ['read', 'create'] });
    expect(relatedId(installed, 'moduleVersion')).toBe(served.versionId);
    expect(relatedId(installed, 'lastApply')).toBe(record.id);

    const principalId = relatedId(installed, 'principal');
    expect(principalId).not.toBeNull();
    const principal = await call(request, admin, 'GET', `/api/users/${principalId}`);
    expect(principal.status, show(principal)).toBe(200);
    expect(resourceOf(principal).attributes).toMatchObject({ userType: 'SERVICE', status: 'ACTIVE' });

    expect(await collectionNamed(request, collection)).not.toBeNull();
    expect(await provenanceOf(request, 'collections', collection)).toBe(`module:${served.id}`);
    const permissions = await call(request, admin, 'GET', `/api/permissions?filter[name][eq]=${permission}`);
    expect(resourcesOf(permissions)).toHaveLength(1);
  });

  test('an existing tenant collection is adopted, never changed, and kept at uninstall', async ({ request, moduleFixture }) => {
    // spec R5, C8, C27
    const scratch = await scratchWithField(request);
    const before = await collectionNamed(request, scratch.name);
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [records('collections', [collectionRow(scratch.name, scratch.idPrefix, 'The module would rename it')])],
      grants: [{ collection: scratch.name, actions: ['read'] }],
    });
    const plan = await planOf(request, admin, { operation: 'install', versionId: served.versionId });
    expect(stepFor(stepsOf(plan), 'collections', scratch.name)).toMatchObject({ decision: 'adopt' });
    expectFinding(warningsOf(plan), 'ADOPTED', { meta: { key: scratch.name } });
    const applied = await applyOf(request, admin, { operation: 'install', versionId: served.versionId }, digestOf(plan));
    expect(applied.status, show(applied)).toBe(201);
    const installId = installIdOf(applied);

    expect((await collectionNamed(request, scratch.name))?.attributes.displayName).toBe(before?.attributes.displayName);

    const uninstalling: PlanRequest = { operation: 'uninstall', installId };
    const uninstallPlan = await planOf(request, admin, uninstalling);
    expect(section(uninstallPlan, 'package').kept).toContainEqual(
      expect.objectContaining({ type: 'collections', key: scratch.name, reason: 'adopted' }),
    );
    const removed = await applyOf(request, admin, uninstalling, digestOf(uninstallPlan), true);
    expect(removed.status, show(removed)).toBe(201);
    expect(await collectionNamed(request, scratch.name)).not.toBeNull();
    expect(await provenanceOf(request, 'collections', scratch.name)).not.toBe(`module:${served.id}`);
  });

  test('a second install of the module is refused, and two concurrent applies install it once', async ({ request, moduleFixture }) => {
    // spec R4, C30
    const served = await serve(request, moduleFixture, null);
    const planned: PlanRequest = { operation: 'install', versionId: served.versionId };
    const digest = digestOf(await planOf(request, admin, planned));
    const answers = await Promise.all([applyOf(request, admin, planned, digest), applyOf(request, admin, planned, digest)]);
    const statuses = answers.map((answer) => answer.status).sort();
    expect(statuses, answers.map(show).join('\n')).toEqual([201, 409]);
    const winner = answers.find((answer) => answer.status === 201) as ApiResult;
    const installId = made.install(installIdOf(winner));
    expectError(answers.find((answer) => answer.status === 409) as ApiResult, 409, 'MODULE_ALREADY_INSTALLED');

    const again = await planOf(request, admin, planned);
    expectError(again, 409, 'MODULE_ALREADY_INSTALLED');
    expect(metaOf(again, 'MODULE_ALREADY_INSTALLED').tenantModule).toBe(installId);
    const listed = await call(request, admin, 'GET', `${INSTALLS}?filter[moduleId][eq]=${served.id}`);
    expect(resourcesOf(listed)).toHaveLength(1);
  });

  // ---------------------------------------------------------------------------------------------
  // State and notices
  // ---------------------------------------------------------------------------------------------

  test('the installed notice carries the principal token and the install turns active on 2xx', async ({ request, moduleFixture }) => {
    // spec R7, C21, C22
    const base = moduleSpace(moduleFixture, 'p403-installed');
    const served = await serve(request, moduleFixture, base);
    const installId = await install(request, served.versionId);
    const notice = await awaitNotice(base, (n) => n.event === 'installed');
    expect(notice).toMatchObject({ installId: storedId('tmo', installId), version: '1.0.0', sequence: 1, fromVersion: null });
    expect(notice.token, 'Kn-Access-Token on installed').not.toBeNull();
    registerSecret(notice.token as string);
    expect(notice.token?.split('.')).toHaveLength(3);
    expect(notice.idempotencyKey).toMatch(/^[0-9a-f-]{36}$/);
    const installed = await awaitActive(request, installId);
    expect(installed.attributes).toMatchObject({ acknowledgedVersion: '1.0.0', noticeSequence: 1, deliveredSequence: 1 });
  });

  test('a module without a base URL is active at once and gets no notice', async ({ request, moduleFixture }) => {
    // spec C21, C22
    const served = await serve(request, moduleFixture, null);
    const installId = await install(request, served.versionId);
    const read = await readInstall(request, admin, installId);
    expect(read.status, show(read)).toBe(200);
    expect(resourceOf(read).attributes).toMatchObject({ baseUrl: null, status: 'active', noticeSequence: 0, deliveredSequence: 0 });
  });

  test('a module that is down gets its notice retried', async ({ request, moduleFixture }) => {
    // spec C22: 503 and 429 are transient
    const base = moduleSpace(moduleFixture, 'p403-down', answering(503, 429));
    const served = await serve(request, moduleFixture, base);
    const installId = await install(request, served.versionId);
    expect((await readInstall(request, admin, installId)).body.data).toMatchObject({ attributes: { status: 'pending' } });
    await awaitActive(request, installId);
    const installed = noticesOf(base).filter((n) => n.event === 'installed');
    expect(installed.length).toBeGreaterThanOrEqual(3);
    expect(new Set(installed.map((n) => n.idempotencyKey)).size).toBe(1);
    expect(new Set(installed.map((n) => n.sequence))).toEqual(new Set([1]));
  });

  test('a refused notice leaves the install failed, and enable retries it', async ({ request, moduleFixture }) => {
    // spec R7, R9, C21, C23
    const base = moduleSpace(moduleFixture, 'p403-refused', { status: 400, body: '{}', contentType: 'application/json' });
    const served = await serve(request, moduleFixture, base);
    const installId = await install(request, served.versionId);
    const failed = await awaitInstall(request, admin, installId, (a) => a.status === 'failed');
    expect(failed.attributes).toMatchObject({ enabled: true, acknowledgedVersion: null });
    expect(failed.attributes.lastError).toMatchObject({ code: 'MODULE_NOTICE_REFUSED' });
    // a failed install does no work: its principal is suspended (C21)
    const principalPath = `/api/users/${relatedId(failed, 'principal')}`;
    expect(resourceOf(await call(request, admin, 'GET', principalPath)).attributes.status).toBe('INACTIVE');
    const refusedCount = noticesOf(base).filter((n) => n.event === 'installed').length;
    expect(refusedCount).toBe(1);

    base.serve('lifecycle', ACKNOWLEDGE);
    const retried = await patchEnabled(request, admin, installId, true);
    expect(retried.status, show(retried)).toBe(200);
    expect(resourceOf(retried).attributes.lastError).toBeNull();
    await awaitActive(request, installId);
    expect(noticesOf(base).filter((n) => n.event === 'installed').length).toBe(refusedCount + 1);
    expect(resourceOf(await call(request, admin, 'GET', principalPath)).attributes.status).toBe('ACTIVE');
  });

  test('disable is immediate and sends a disabled notice without a token', async ({ request, moduleFixture }) => {
    // spec R8, C23
    const base = moduleSpace(moduleFixture, 'p403-disable');
    const served = await serve(request, moduleFixture, base);
    const installId = await install(request, served.versionId);
    const active = await awaitActive(request, installId);

    const disabled = await patchEnabled(request, admin, installId, false);
    expect(disabled.status, show(disabled)).toBe(200);
    expect(resourceOf(disabled).attributes).toMatchObject({ enabled: false, status: 'disabled' });
    const principal = await call(request, admin, 'GET', `/api/users/${relatedId(active, 'principal')}`);
    expect(resourceOf(principal).attributes.status).toBe('INACTIVE');
    const notice = await awaitNotice(base, (n) => n.event === 'disabled');
    expect(notice.token).toBeNull();
    expect(notice.sequence).toBe(2);

    const enabled = await patchEnabled(request, admin, installId, true);
    expect(enabled.status, show(enabled)).toBe(200);
    const again = await awaitNotice(base, (n) => n.event === 'enabled');
    expect(again.token).not.toBeNull();
    registerSecret(again.token as string);
    await awaitActive(request, installId);
  });

  test('enable reruns the consent bound and refuses a caller who no longer holds a grant', async ({ request, moduleFixture }) => {
    // spec C23 (C9 for the enabling caller)
    const scratch = await scratchWithField(request);
    const served = await serve(request, moduleFixture, null, { grants: [{ collection: scratch.name, actions: ['read'] }] });
    const installId = await install(request, served.versionId);
    expect((await patchEnabled(request, admin, installId, false)).status).toBe(200);
    await hideFromAdmin(request, scratch.fieldId);

    const blocked = await patchEnabled(request, admin, installId, true);
    expectError(blocked, 409, 'MODULE_ENABLE_BLOCKED');
    expectFinding(metaBlockers(blocked, 'MODULE_ENABLE_BLOCKED'), 'CONSENT_EXCEEDS_CALLER');
    expect(resourceOf(await readInstall(request, admin, installId)).attributes).toMatchObject({ enabled: false, status: 'disabled' });
  });

  // ---------------------------------------------------------------------------------------------
  // Upgrade
  // ---------------------------------------------------------------------------------------------

  test("an upgrade updates unedited rows and keeps the tenant's edits", async ({ request, moduleFixture }) => {
    // spec R10, C24
    const edited = collectionName();
    const untouched = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [edited, untouched]);
    const base = moduleSpace(moduleFixture, 'p403-upgrade');
    const id = moduleId();
    const v1 = await serve(request, moduleFixture, base, {
      id,
      packageFiles: [records('collections', [collectionRow(edited, packagePrefix(prefixes, edited), 'Edited one'), collectionRow(untouched, packagePrefix(prefixes, untouched), 'Untouched one')])],
    });
    const installId = await install(request, v1.versionId);
    await awaitActive(request, installId);
    const target = await collectionNamed(request, edited);
    const renamed = await call(request, admin, 'PATCH', `/api/collections/${target?.id}`, {
      data: { type: 'collections', id: target?.id, attributes: { displayName: 'The tenant renamed it' } },
    });
    expect(renamed.status, show(renamed)).toBe(200);

    const v2 = await serve(request, moduleFixture, base, {
      id,
      version: '1.1.0',
      packageFiles: [records('collections', [collectionRow(edited, packagePrefix(prefixes, edited), 'Edited two'), collectionRow(untouched, packagePrefix(prefixes, untouched), 'Untouched two')])],
    });
    const upgrading: PlanRequest = { operation: 'upgrade', installId, versionId: v2.versionId };
    const plan = await planOf(request, admin, upgrading);
    expect(planAttributes(plan)).toMatchObject({ fromVersion: '1.0.0', toVersion: '1.1.0' });
    expect(stepFor(stepsOf(plan), 'collections', untouched)).toMatchObject({ decision: 'update' });
    expect(stepFor(stepsOf(plan), 'collections', edited)).toMatchObject({ decision: 'keep-modified' });
    expectFinding(warningsOf(plan), 'KEPT_TENANT_EDIT', { meta: { key: edited } });
    const applied = await applyOf(request, admin, upgrading, digestOf(plan));
    expect(applied.status, show(applied)).toBe(201);

    expect((await collectionNamed(request, edited))?.attributes.displayName).toBe('The tenant renamed it');
    expect((await collectionNamed(request, untouched))?.attributes.displayName).toBe('Untouched two');
    const upgraded = await awaitActive(request, installId);
    expect(upgraded.attributes).toMatchObject({ version: '1.1.0', acknowledgedVersion: '1.1.0' });
    expect(upgraded.attributes.upgradedAt).not.toBeNull();
    const notice = await awaitNotice(base, (n) => n.event === 'upgraded');
    expect(notice).toMatchObject({ version: '1.1.0', fromVersion: '1.0.0' });
    expect(notice.token).not.toBeNull();
    registerSecret(notice.token as string);
  });

  test('an upgrade deletes an unedited row it drops and orphans an edited one', async ({ request, moduleFixture }) => {
    // spec C24
    const dropped = collectionName();
    const edited = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [dropped, edited]);
    const id = moduleId();
    const v1 = await serve(request, moduleFixture, null, {
      id,
      packageFiles: [records('collections', [collectionRow(dropped, packagePrefix(prefixes, dropped)), collectionRow(edited, packagePrefix(prefixes, edited))])],
    });
    const installId = await install(request, v1.versionId);
    const target = await collectionNamed(request, edited);
    const renamed = await call(request, admin, 'PATCH', `/api/collections/${target?.id}`, {
      data: { type: 'collections', id: target?.id, attributes: { displayName: 'Kept by the tenant' } },
    });
    expect(renamed.status, show(renamed)).toBe(200);
    const v2 = await serve(request, moduleFixture, null, { id, version: '1.1.0' });

    const upgrading: PlanRequest = { operation: 'upgrade', installId, versionId: v2.versionId };
    const plan = await planOf(request, admin, upgrading);
    expect(stepFor(stepsOf(plan), 'collections', dropped)).toMatchObject({ action: 'delete' });
    expectFinding(warningsOf(plan), 'ORPHANED', { meta: { key: edited } });
    expect(JSON.stringify(planAttributes(plan).destructive)).toContain(dropped);
    expectError(await applyOf(request, admin, upgrading, digestOf(plan)), 409, 'DESTRUCTIVE_NOT_ALLOWED');
    const applied = await applyOf(request, admin, upgrading, digestOf(plan), true);
    expect(applied.status, show(applied)).toBe(201);

    expect(await collectionNamed(request, dropped)).toBeNull();
    expect(await collectionNamed(request, edited)).not.toBeNull();
    expect(await provenanceOf(request, 'collections', edited)).not.toBe(`module:${id}`);
    const orphan = await collectionNamed(request, edited);
    if (orphan !== null) made.row(`/api/collections/${orphan.id}?confirmDestructive=true`);
  });

  test('a widening upgrade is flagged, and the old grants hold until it applies', async ({ request, moduleFixture }) => {
    // spec R11, C25 (README design call 4)
    const scratch = await scratchWithField(request);
    await addRecord(request, scratch.name);
    const base = moduleSpace(moduleFixture, 'p403-widen');
    const id = moduleId();
    const v1 = await serve(request, moduleFixture, base, { id, grants: [] });
    const installId = await install(request, v1.versionId);
    await awaitActive(request, installId);
    const installed = await awaitNotice(base, (n) => n.event === 'installed');
    const principal = principalClient(admin.base, installed.token as string);
    expect((await call(request, principal, 'GET', `/api/${scratch.name}`)).status).toBe(403);

    const v2 = await serve(request, moduleFixture, base, { id, version: '1.1.0', grants: [{ collection: scratch.name, actions: ['read'] }] });
    const upgrading: PlanRequest = { operation: 'upgrade', installId, versionId: v2.versionId };
    const plan = await planOf(request, admin, upgrading);
    const widened = section(plan, 'consent').widened as Json[];
    expect(widened.length).toBeGreaterThan(0);
    expect(JSON.stringify(widened)).toContain(scratch.name);

    // the old grants hold until the upgrade applies: a plan writes nothing (C2)
    expect((await call(request, principal, 'GET', `/api/${scratch.name}`)).status).toBe(403);

    const applied = await applyOf(request, admin, upgrading, digestOf(plan));
    expect(applied.status, show(applied)).toBe(201);
    expect(JSON.stringify(resourceOf(applied).attributes.widened)).toContain(scratch.name);
    const reads = await until(
      () => call(request, principal, 'GET', `/api/${scratch.name}`),
      (result) => result.status === 200,
      30_000,
    );
    expect(reads.status, show(reads)).toBe(200);
  });

  test("every upgrade is bound by the applying admin's grants", async ({ request, moduleFixture }) => {
    // spec C25, D9: an upgrade with the same grants that moves the base URL is bounded like an
    // install. Both spaces are on the fixture's one origin, so nothing widens (C25 counts an origin
    // change only): the bound applies to every upgrade, widening or not.
    const scratch = await scratchWithField(request);
    const id = moduleId();
    const grants: ObjectGrant[] = [{ collection: scratch.name, actions: ['read'] }];
    const first = moduleSpace(moduleFixture, 'p403-bound-one');
    const v1 = await serve(request, moduleFixture, first, { id, grants });
    const installId = await install(request, v1.versionId);
    await awaitActive(request, installId);
    await hideFromAdmin(request, scratch.fieldId);

    const moved = moduleSpace(moduleFixture, 'p403-bound-two');
    const v2 = await serve(request, moduleFixture, moved, { id, version: '1.0.1', grants });
    const upgrading: PlanRequest = { operation: 'upgrade', installId, versionId: v2.versionId };
    const plan = await planOf(request, admin, upgrading);
    expect(baseUrlOf(moved)).not.toBe(baseUrlOf(first));
    expect(section(plan, 'consent').widened).toEqual([]);
    expectFinding(blockersOf(plan), 'CONSENT_EXCEEDS_CALLER');
    expectError(await applyOf(request, admin, upgrading, digestOf(plan)), 409, 'PLAN_BLOCKED');
    expect(noticesOf(moved)).toEqual([]);
    expect(resourceOf(await readInstall(request, admin, installId)).attributes).toMatchObject({
      version: '1.0.0',
      baseUrl: baseUrlOf(first),
    });
  });

  test('a downgrade is a blocker and the same version is an empty plan', async ({ request, moduleFixture }) => {
    // spec R12, C26
    const id = moduleId();
    const newer = await serve(request, moduleFixture, null, { id, version: '1.1.0' });
    const older = await serve(request, moduleFixture, null, { id, version: '1.0.0' });
    const installId = await install(request, newer.versionId);

    const down = await planOf(request, admin, { operation: 'upgrade', installId, versionId: older.versionId });
    expectFinding(blockersOf(down), 'MODULE_DOWNGRADE_NOT_ALLOWED');

    const same: PlanRequest = { operation: 'upgrade', installId, versionId: newer.versionId };
    const plan = await planOf(request, admin, same);
    expect(planAttributes(plan).empty).toBe(true);
    const applied = await applyOf(request, admin, same, digestOf(plan));
    expect(applied.status, show(applied)).toBe(200);
    expect(applied.body.meta).toMatchObject({ outcome: 'no-changes' });
    const logged = await call(request, admin, 'GET', `${APPLIES}?filter[moduleId][eq]=${id}`);
    expect(resourcesOf(logged)).toHaveLength(1);
  });

  test('an upgrade of a disabled install keeps it disabled and holds its notice', async ({ request, moduleFixture }) => {
    // spec C21, C22, C24 (the reference re-enabled it, ES:289)
    const base = moduleSpace(moduleFixture, 'p403-held');
    const id = moduleId();
    const v1 = await serve(request, moduleFixture, base, { id });
    const installId = await install(request, v1.versionId);
    await awaitActive(request, installId);
    expect((await patchEnabled(request, admin, installId, false)).status).toBe(200);
    await awaitNotice(base, (n) => n.event === 'disabled');

    const v2 = await serve(request, moduleFixture, base, { id, version: '1.1.0' });
    await planAndApply(request, admin, { operation: 'upgrade', installId, versionId: v2.versionId });
    const held = await awaitInstall(request, admin, installId, (a) => noticesSettled(a));
    expect(held.attributes).toMatchObject({ enabled: false, status: 'disabled', version: '1.1.0', acknowledgedVersion: '1.0.0' });
    expect(noticesOf(base).map((n) => n.event)).not.toContain('upgraded');

    expect((await patchEnabled(request, admin, installId, true)).status).toBe(200);
    const sent = await awaitNotice(base, (n) => n.event === 'upgraded');
    expect(sent).toMatchObject({ version: '1.1.0', fromVersion: '1.0.0' });
    registerSecret(sent.token as string);
    expect(noticesOf(base).map((n) => n.event)).not.toContain('enabled');
    await awaitActive(request, installId);
  });

  // ---------------------------------------------------------------------------------------------
  // Uninstall
  // ---------------------------------------------------------------------------------------------

  test('the uninstall plan lists what is removed and what stays', async ({ request, moduleFixture }) => {
    // spec R13, C27
    const empty = collectionName();
    const filled = collectionName();
    const edited = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [empty, filled, edited]);
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [
        records('collections', [collectionRow(empty, packagePrefix(prefixes, empty)), collectionRow(filled, packagePrefix(prefixes, filled)), collectionRow(edited, packagePrefix(prefixes, edited))]),
        records('fields', [fieldRow(filled, 'label')]),
      ],
    });
    const installId = await install(request, served.versionId);
    await addRecord(request, filled);
    const target = await collectionNamed(request, edited);
    const renamed = await call(request, admin, 'PATCH', `/api/collections/${target?.id}`, {
      data: { type: 'collections', id: target?.id, attributes: { displayName: 'The tenant renamed it' } },
    });
    expect(renamed.status, show(renamed)).toBe(200);

    const plan = await planOf(request, admin, { operation: 'uninstall', installId });
    expect(stepFor(stepsOf(plan), 'collections', empty)).toMatchObject({ action: 'delete' });
    const kept = section(plan, 'package').kept as Json[];
    expect(kept).toContainEqual(expect.objectContaining({ type: 'collections', key: filled, reason: 'has-data' }));
    expect(kept).toContainEqual(expect.objectContaining({ type: 'collections', key: edited, reason: 'modified' }));
    expect(JSON.stringify(section(plan, 'package').dataStays)).toContain(filled);
    expect(JSON.stringify(planAttributes(plan).destructive)).toContain(empty);
    expect(JSON.stringify(planAttributes(plan).destructive)).not.toContain(filled);
    for (const name of [filled, edited]) {
      const row = await collectionNamed(request, name);
      if (row !== null) made.row(`/api/collections/${row.id}?confirmDestructive=true`);
    }
  });

  test("removing the module's data needs allowDestructive", async ({ request, moduleFixture }) => {
    // spec C28
    const filled = collectionName();
    const prefixes = await packagePrefixes(request, admin, call, [filled]);
    const served = await serve(request, moduleFixture, null, {
      packageFiles: [records('collections', [collectionRow(filled, packagePrefix(prefixes, filled))]), records('fields', [fieldRow(filled, 'label')])],
    });
    const installId = await install(request, served.versionId);
    await addRecord(request, filled);

    const removing: PlanRequest = { operation: 'uninstall', installId, removeData: true };
    const plan = await planOf(request, admin, removing);
    expect(stepFor(stepsOf(plan), 'collections', filled)).toMatchObject({ action: 'delete' });
    expect(JSON.stringify(planAttributes(plan).destructive)).toContain(filled);
    expectError(await applyOf(request, admin, removing, digestOf(plan)), 409, 'DESTRUCTIVE_NOT_ALLOWED');
    expect(await collectionNamed(request, filled)).not.toBeNull();
    const applied = await applyOf(request, admin, removing, digestOf(plan), true);
    expect(applied.status, show(applied)).toBe(201);
    expect(resourceOf(applied).attributes).toMatchObject({ operation: 'uninstall', removeData: true, allowDestructive: true });
    expect(await collectionNamed(request, filled)).toBeNull();
  });

  test('uninstall removes the package rows, retires the principal and sends a tokenless uninstalled notice', async ({ request, moduleFixture }) => {
    // spec R14, R15, C29
    const id = moduleId();
    const collection = collectionName();
    const permission = permissionName(id);
    const base = moduleSpace(moduleFixture, 'p403-uninstall');
    const prefixes = await packagePrefixes(request, admin, call, [collection]);
    const served = await serve(request, moduleFixture, base, {
      id,
      packageFiles: [records('collections', [collectionRow(collection, packagePrefix(prefixes, collection))]), records('permissions', [permissionRow(permission)])],
      grants: [{ collection, actions: ['read'] }],
      system: [permission],
    });
    const installId = await install(request, served.versionId);
    const active = await awaitActive(request, installId);
    const principalId = relatedId(active, 'principal');

    const uninstalling: PlanRequest = { operation: 'uninstall', installId };
    const { applied } = await planAndApply(request, admin, uninstalling, true);
    expect(resourceOf(applied).attributes).toMatchObject({ operation: 'uninstall', toVersion: null, fromVersion: '1.0.0' });

    expect((await readInstall(request, admin, installId)).status).toBe(404);
    expect(await collectionNamed(request, collection)).toBeNull();
    const permissions = await call(request, admin, 'GET', `/api/permissions?filter[name][eq]=${permission}`);
    expect(resourcesOf(permissions)).toEqual([]);
    const principal = await call(request, admin, 'GET', `/api/users/${principalId}`);
    expect(principal.status, show(principal)).toBe(200);
    expect(resourceOf(principal).attributes.status).toBe('INACTIVE');
    expect(resourceOf(principal).attributes.retiredAt).not.toBeNull();

    const notice = await awaitNotice(base, (n) => n.event === 'uninstalled');
    expect(notice.token).toBeNull();
    expect(notice.installId).toBe(storedId('tmo', installId));
    const deleted = await call(request, admin, 'DELETE', `${VERSIONS}/${served.versionId}`);
    expect(deleted.status, show(deleted)).toBe(204);
  });

  test('a stored version an install uses cannot be deleted', async ({ request, moduleFixture }) => {
    // spec C26 (spec p4/01 C16's refusal)
    const served = await serve(request, moduleFixture, null);
    const installId = await install(request, served.versionId);
    const refused = await call(request, admin, 'DELETE', `${VERSIONS}/${served.versionId}`);
    expectError(refused, 409, 'MODULE_VERSION_IN_USE');
    expect(metaOf(refused, 'MODULE_VERSION_IN_USE').tenantModule).toBe(installId);
    expect((await call(request, admin, 'GET', `${VERSIONS}/${served.versionId}`)).status).toBe(200);
  });

  test('a withdrawn registry version cannot be installed and keeps serving its installs', async ({ request, moduleFixture }) => {
    // spec C26, D8
    const platform = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    const id = moduleId();
    const register = async (version: string): Promise<string> => {
      const published = publishModule(moduleFixture, { id, version });
      return made.registryVersion(storedOf(await fetchVersion(request, platform, published.url, undefined, REGISTRY)).id);
    };
    const v1 = await register('1.0.0');
    const v2 = await register('1.1.0');
    const installId = await install(request, v1);
    const withdraw = (versionId: string) =>
      call(request, platform, 'PATCH', `${REGISTRY}/${versionId}`, {
        data: { type: 'module-versions', id: versionId, attributes: { withdrawn: true } },
      });

    expect((await withdraw(v2)).status).toBe(200);
    expectError(await planOf(request, admin, { operation: 'upgrade', installId, versionId: v2 }), 409, 'MODULE_VERSION_WITHDRAWN');

    expect((await withdraw(v1)).status).toBe(200);
    const kept = await readInstall(request, admin, installId);
    expect(resourceOf(kept).attributes).toMatchObject({ version: '1.0.0', status: 'active', source: 'platform', origin: 'registered' });
    expect((await call(request, admin, 'GET', `${VERSIONS}/${v1}`)).status).toBe(200);
    if (tenantB !== null) {
      expectError(await planOf(request, tenantB, { operation: 'install', versionId: v1 }), 409, 'MODULE_VERSION_WITHDRAWN');
    }
  });

  // ---------------------------------------------------------------------------------------------
  // Audit and isolation
  // ---------------------------------------------------------------------------------------------

  test('each lifecycle change is audited', async ({ request, moduleFixture }) => {
    // spec C31
    const served = await serve(request, moduleFixture, null);
    const installId = await install(request, served.versionId);
    expect((await patchEnabled(request, admin, installId, false)).status).toBe(200);
    expect((await patchEnabled(request, admin, installId, true)).status).toBe(200);
    await planAndApply(request, admin, { operation: 'uninstall', installId }, true);
    const expected = ['tenant-module.installed', 'tenant-module.disabled', 'tenant-module.enabled', 'tenant-module.uninstalled'];
    const audited = await until(
      async () => {
        const listed = await call(request, admin, 'GET', `/api/audit-events?filter[targetId][eq]=${installId}&page[size]=50`);
        return resourcesOf(listed).map((entry) => String(entry.attributes.eventType));
      },
      (types) => expected.every((type) => types.includes(type)),
      30_000,
    );
    expect(audited).toEqual(expect.arrayContaining(expected));
  });

  test("tenant B sees none of tenant A's installs or applies", async ({ request, moduleFixture }) => {
    // spec C1 (rule 4)
    const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const served = await serve(request, moduleFixture, null);
    const { applied } = await planAndApply(request, admin, { operation: 'install', versionId: served.versionId });
    const installId = made.install(installIdOf(applied));

    expect((await readInstall(request, other, installId)).status).toBe(404);
    expect((await call(request, other, 'GET', `${APPLIES}/${resourceOf(applied).id}`)).status).toBe(404);
    expect(resourcesOf(await call(request, other, 'GET', `${INSTALLS}?filter[moduleId][eq]=${served.id}`))).toEqual([]);
    expect(resourcesOf(await call(request, other, 'GET', `${APPLIES}?filter[moduleId][eq]=${served.id}`))).toEqual([]);
    expect((await planOf(request, other, { operation: 'install', versionId: served.versionId })).status).toBe(404);
    expect((await patchEnabled(request, other, installId, false)).status).toBe(404);
  });
});
