import { credentialText, generatedPassword, credentialRequest } from '../../support/credential-results';
/**
 * P2.04 — shared environment and helpers for the authorization specs in ../tests (spec:
 * kn-dev/specs/p2/04-profiles-permissions.md). Not a test file. Slices p2/14, p2/24 and p2/25
 * add their cases to this suite.
 *
 * Kelta Next only: profiles, grants and the catalog are admin and metadata APIs, outside the
 * external contract. What a member's grants put in /api/me is ../tests/me-permissions.spec.ts.
 *
 * Status (2026-11-02): written with the spec; not yet run. Every describe takes `forSlice('p2/04')`
 * (./slices.ts): its cases are tagged `@p2-04` and skip until slice p2/04 is built (KN_PHASE 3 or
 * later, or KN_PHASE 2 with KN_SLICES unset, the Phase 2 gate run, or naming `p2/04`). At
 * KN_PHASE 2, KN_SLICES lists the Phase 2 slices the stack has built, e.g. "p2/02,p2/04".
 *
 * Environment:
 *   API_BASE_URL      required. Base URL up to, not including, "/api", for tenant A: through the
 *                     edge "<edge>/<tenant A slug>".
 *   API_TOKEN         required. Bearer token of a tenant A user on the System Administrator
 *                     profile. It must not hold the platform-admin grant.
 *   OIDC_ISSUER_BASE  required by the cases that sign in a user on a profile they made (most of
 *                     them): the stack's KELTA_AUTH_ISSUER_URI, as this runner reaches it. The
 *                     admin mints the user's claim link under the tenant issuer, and the user
 *                     signs in by direct login (the test stacks allow it). They skip without it.
 *   KN_PHASE          optional. The highest phase the stack under test has built (default 1).
 *   KN_SLICES         optional. Comma-separated slices the stack has built (see Status).
 *   SETTLE_MS         optional. How long a grant change may take to reach every replica's
 *                     registries (default 5000; spec p2/04 → `/api/me/permissions`).
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { withCollectionPrefix } from '../../support/wire';
import { sliceBuilt } from './slices';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

function trimBase(value: string): string {
  return value.replace(/\/+$/, '');
}

export const SETTLE_MS = Number(optional('SETTLE_MS') ?? '5000');

// ---------------------------------------------------------------------------------------------
// Clients and HTTP
// ---------------------------------------------------------------------------------------------

export interface Client {
  readonly label: string;
  readonly base: string;
  /** Null for the anonymous client. */
  readonly token: string | null;
}

const apiBase = trimBase(optional('API_BASE_URL') ?? '');

export const admin: Client = { label: 'tenant A admin', base: apiBase, token: optional('API_TOKEN') ?? '' };

export interface ApiResult {
  readonly status: number;
  readonly body: Record<string, unknown>;
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Record<string, unknown>;
}

export interface ApiError {
  readonly status?: string;
  readonly code?: string;
  readonly detail?: string;
  readonly source?: { readonly pointer?: string };
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** One call; a JSON:API body is sent as `application/vnd.api+json`. `/api/me/**` answers plain JSON. */
export async function call(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'POST' | 'PATCH' | 'DELETE',
  path: string,
  body?: unknown,
): Promise<ApiResult> {
  if (client.base === '') {
    throw new Error('API_BASE_URL is required (see ../README.md)');
  }
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (client.token !== null) {
    headers.Authorization = `Bearer ${client.token}`;
  }
  if (body !== undefined) {
    headers['Content-Type'] = 'application/vnd.api+json';
  }
  const response = await credentialRequest(`${client.base}${path}`, () => request.fetch(`${client.base}${path}`, {
    method,
    headers,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  }), method);
  const text = await credentialText(response);
  let parsed: unknown = {};
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { raw: text };
    }
  }
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed } };
}

export function show(result: ApiResult): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

/**
 * A resource as the cases read it: its attributes, plus each to-one relationship's id under the
 * relationship's name. A reference field is a relationship only (spec p2/40 D6); the cases compare
 * ids, so they read both members as one map.
 */
function toResource(item: Record<string, unknown>): Resource {
  const attributes: Record<string, unknown> = isRecord(item.attributes) ? { ...item.attributes } : {};
  if (isRecord(item.relationships)) {
    for (const [name, relationship] of Object.entries(item.relationships)) {
      if (!isRecord(relationship) || !('data' in relationship) || Array.isArray(relationship.data)) continue;
      const data = relationship.data;
      attributes[name] = isRecord(data) && typeof data.id === 'string' ? data.id : null;
    }
  }
  return { id: String(item.id), type: String(item.type), attributes };
}

export function resourceOf(result: ApiResult): Resource {
  const data = result.body.data;
  if (!isRecord(data) || typeof data.id !== 'string') {
    throw new Error(`expected one resource, got ${show(result)}`);
  }
  return toResource(data);
}

export function resourcesOf(result: ApiResult): Resource[] {
  const data = result.body.data;
  if (!Array.isArray(data)) {
    throw new Error(`expected a resource list, got ${show(result)}`);
  }
  return data.filter(isRecord).map(toResource);
}

export function errorsOf(result: ApiResult): ApiError[] {
  const errors = result.body.errors;
  return Array.isArray(errors) ? (errors.filter(isRecord) as ApiError[]) : [];
}

/**
 * Expects `status` and, when given, an error with `code` (at `/data/attributes/<field>`, or
 * `/data/relationships/<field>` for a reference field, when given).
 */
export function expectError(result: ApiResult, status: number, code?: string, field?: string): ApiError | undefined {
  expect(result.status, show(result)).toBe(status);
  if (code === undefined) {
    return undefined;
  }
  const match = errorsOf(result).find(
    (error) =>
      error.code === code &&
      (field === undefined ||
        error.source?.pointer === `/data/attributes/${field}` ||
        error.source?.pointer === `/data/relationships/${field}` ||
        error.source?.pointer === `/data/relationships/${field}/data`),
  );
  expect(match, `${code}${field === undefined ? '' : ` at ${field}`} in ${show(result)}`).toBeDefined();
  return match;
}

/**
 * The reference fields of the system collections these cases write, with their target type. A
 * reference field is a relationship only (spec p2/40 D6): `doc` sends each as
 * `relationships.<name>.data`.
 */
const REFERENCES: Readonly<Record<string, string>> = {
  profileId: 'profiles',
  collectionId: 'collections',
  fieldId: 'fields',
  referenceCollectionId: 'collections',
};

/** A JSON:API write body; reference fields (`REFERENCES`) go in `relationships`. */
export function doc(type: string, values: Record<string, unknown>, id?: string): Record<string, unknown> {
  const attributes: Record<string, unknown> = {};
  const relationships: Record<string, unknown> = {};
  for (const [name, value] of Object.entries(values)) {
    const target = REFERENCES[name];
    if (target === undefined) {
      attributes[name] = value;
    } else {
      relationships[name] = { data: value === null ? null : { type: target, id: String(value) } };
    }
  }
  const data: Record<string, unknown> = id === undefined ? { type, attributes } : { type, id, attributes };
  if (Object.keys(relationships).length > 0) data.relationships = relationships;
  return { data };
}

export function post(request: APIRequestContext, client: Client, collection: string, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${collection}`, doc(collection, attributes));
}

export function patch(
  request: APIRequestContext,
  client: Client,
  collection: string,
  id: string,
  attributes: Record<string, unknown>,
): Promise<ApiResult> {
  return call(request, client, 'PATCH', `/api/${collection}/${id}`, doc(collection, attributes, id));
}

export function remove(request: APIRequestContext, client: Client, collection: string, id: string): Promise<ApiResult> {
  return call(request, client, 'DELETE', `/api/${collection}/${id}`);
}

/** Every row of `collection` matching `filter` (`filter[<field>][eq]=<value>` pairs). */
export async function list(
  request: APIRequestContext,
  client: Client,
  collection: string,
  filter: Record<string, string> = {},
): Promise<Resource[]> {
  const query = Object.entries(filter)
    .map(([field, value]) => `filter[${field}][eq]=${encodeURIComponent(value)}`)
    .concat(['page[size]=200'])
    .join('&');
  const result = await call(request, client, 'GET', `/api/${collection}?${query}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** A short random token: lower-case letters and digits. */
export function token(): string {
  return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

/** A name no other run uses: `<prefix>_<token>`, lower-case letters, digits and `_`. */
export function uniqueName(prefix = 'acc_p204'): string {
  return `${prefix}_${token()}`;
}

async function sleep(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Calls `check` every 250 ms until it returns a value, or fails after SETTLE_MS. */
export async function eventually<T>(what: string, check: () => Promise<T | null | undefined | false>): Promise<T> {
  const deadline = Date.now() + SETTLE_MS;
  for (;;) {
    const value = await check();
    if (value !== null && value !== undefined && value !== false) {
      return value;
    }
    if (Date.now() > deadline) {
      throw new Error(`${what}: not within ${SETTLE_MS} ms`);
    }
    await sleep(250);
  }
}

/**
 * The status of `write` once a grant change has reached every replica: repeats a write answered
 * `refusedStatus` until another status comes or SETTLE_MS passes, and returns the last status.
 */
export async function eventuallyStatus(write: () => Promise<{ status: number }>, refusedStatus = 403): Promise<number> {
  const deadline = Date.now() + SETTLE_MS;
  let status = (await write()).status;
  while (status === refusedStatus && Date.now() < deadline) {
    await sleep(250);
    status = (await write()).status;
  }
  return status;
}

// ---------------------------------------------------------------------------------------------
// The spec's values
// ---------------------------------------------------------------------------------------------

/** Core's 15 grantable permissions (spec p2/04 → The `permissions` catalog). */
export const CORE_GRANTABLE = [
  'API_ACCESS',
  'CUSTOMIZE_APPLICATION',
  'MANAGE_APPROVALS',
  'MANAGE_CONNECTED_APPS',
  'MANAGE_CREDENTIALS',
  'MANAGE_DELEGATED_ADMINS',
  'MANAGE_GROUPS',
  'MANAGE_LISTVIEWS',
  'MANAGE_SHARING',
  'MANAGE_USERS',
  'MANAGE_WORKFLOWS',
  'MODIFY_ALL_DATA',
  'VIEW_ALL_DATA',
  'VIEW_CREDENTIALS',
  'VIEW_SETUP',
] as const;

/**
 * The built-in profiles and the system permissions each holds (spec p2/04 R2; spec p1/06 X1).
 * Slice p2/25 adds Portal User and Guest, nine in all (spec p2/04 → built-in profile).
 */
export const BUILT_IN: Readonly<Record<string, readonly string[]>> = {
  // Spec p4/01 C18: from that slice core's package grants MANAGE_MODULES to System Administrator.
  // Core's package also grants it MANAGE_SANDBOXES (spec p6/03), BULK_RECORD_JOBS (spec p6/09),
  // MANAGE_EGRESS (spec p6/10), GENERATE_DOCUMENTS and DELETE_DOCUMENTS (spec p6/12): seeded
  // whatever KN_PHASE says, since every stack runs this commit's core.
  'System Administrator': [
    ...CORE_GRANTABLE,
    ...(sliceBuilt('p4/01') ? ['MANAGE_MODULES'] : []),
    'MANAGE_SANDBOXES',
    'BULK_RECORD_JOBS',
    'MANAGE_EGRESS',
    'GENERATE_DOCUMENTS',
    'START_FORM_DOCUMENTS',
    'CREATE_REPORTS',
    'SHARE_REPORTS',
    'EXPORT_REPORTS',
    'PUBLISH_REPORTS',
    'MANAGE_REPORTS',
    'DELETE_DOCUMENTS',
    // Spec p9/01 C9: MANAGE_ORG_TREE, seeded whatever KN_PHASE says.
    'MANAGE_ORG_TREE',
    // Spec p9/10 (MANAGE_DOMAINS), p9/12 (OFFBOARD_ORG_NODES) and p9/11 R25 (VIEW_NODE_USAGE).
    'MANAGE_DOMAINS',
    'OFFBOARD_ORG_NODES',
    'VIEW_NODE_USAGE',
    // Core's later catalog permissions (see the corresponding Phase 10 slice contracts).
    'MANAGE_RECORD_ENTRIES',
    'MANAGE_ANALYTICS',
    'MANAGE_CALENDARS',
    'RUN_CALCULATIONS',
    'MANAGE_LLM_MODELS',
    'MANAGE_SNAPSHOTS',
    'MANAGE_CONNECTORS',
    'VIEW_CONNECTOR_LOG',
    'VIEW_NOTIFICATION_LOG',
    'RUN_BULK_ACTIONS',
    'EXPORT_RECORDS',
    'VIEW_ANALYTICS',
    'OVERRIDE_SEAL',
    'ERASE_PERSONAL_DATA',
    'MANAGE_LEGAL_HOLDS',
  ],
  // Spec p11/01 R45: CREATE_REPORTS is granted with GENERATE_DOCUMENTS; spec p11/05 R17: so is EXPORT_REPORTS.
  // Spec p6/17 C: START_FORM_DOCUMENTS is granted to the same six internal profiles.
  // Spec p6/12 C34: GENERATE_DOCUMENTS acts on records, so core's package also grants it to every
  // internal built-in profile but Minimum Access, whatever KN_PHASE says.
  'Standard User': ['API_ACCESS', 'CREATE_REPORTS', 'EXPORT_REPORTS', 'GENERATE_DOCUMENTS', 'START_FORM_DOCUMENTS', 'MANAGE_LISTVIEWS', 'VIEW_CREDENTIALS'],
  'Read Only': ['CREATE_REPORTS', 'EXPORT_REPORTS', 'GENERATE_DOCUMENTS', 'START_FORM_DOCUMENTS', 'VIEW_ALL_DATA'],
  'Marketing User': ['API_ACCESS', 'CREATE_REPORTS', 'EXPORT_REPORTS', 'GENERATE_DOCUMENTS', 'START_FORM_DOCUMENTS', 'MANAGE_LISTVIEWS'],
  // Spec p3/11 C17 (b): from that slice MANAGE_APPROVALS is admin-grade, and kn-core's package
  // no longer grants it to Contract Manager. A Phase 2 stack still seeds it here.
  'Contract Manager': [
    'API_ACCESS',
    'GENERATE_DOCUMENTS',
    'START_FORM_DOCUMENTS',
    'CREATE_REPORTS',
    'SHARE_REPORTS',
    'EXPORT_REPORTS',
    'PUBLISH_REPORTS',
    ...(sliceBuilt('p3/11') ? [] : ['MANAGE_APPROVALS']),
    'MANAGE_LISTVIEWS',
  ],
  // Spec p3/06 C17 (b): from that slice MANAGE_WORKFLOWS is admin-grade, held by the System
  // Administrator only. A Phase 2 stack (the Phase 2 gate, spec p2/39) still seeds it here.
  'Solution Manager': [
    'API_ACCESS',
    'CUSTOMIZE_APPLICATION',
    'GENERATE_DOCUMENTS',
    'START_FORM_DOCUMENTS',
    'CREATE_REPORTS',
    'SHARE_REPORTS',
    'EXPORT_REPORTS',
    'PUBLISH_REPORTS',
    'MANAGE_LISTVIEWS',
    ...(sliceBuilt('p3/06') ? [] : ['MANAGE_WORKFLOWS']),
    'VIEW_SETUP',
  ],
  'Minimum Access': [],
  'Portal User': ['API_ACCESS'],
  Guest: ['API_ACCESS'],
};

export interface Crud {
  readonly canCreate: boolean;
  readonly canRead: boolean;
  readonly canEdit: boolean;
  readonly canDelete: boolean;
}

export const NONE: Crud = { canCreate: false, canRead: false, canEdit: false, canDelete: false };
export const ALL: Crud = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
export const READ: Crud = { ...NONE, canRead: true };

/** The detail of the built-in guard's refusal of a change (spec p2/04 → Profiles). */
export function builtInDetail(name: string): string {
  return `Profile '${name}' is built in: its name, description and system permissions cannot be changed`;
}

// ---------------------------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------------------------

/** The id of the tenant's profile named `name`. */
export async function profileId(request: APIRequestContext, name: string): Promise<string> {
  const rows = await list(request, admin, 'profiles', { name });
  expect(rows.length, `one profile named ${name}`).toBe(1);
  return rows[0].id;
}

/**
 * Creates a custom profile as the admin; returns its id. A `503` (the tenant converges after a grant
 * edit) wrote nothing and asks for a retry: the fixture asks again for up to 15 s.
 */
export async function createProfile(request: APIRequestContext, name = uniqueName('Acc profile')): Promise<string> {
  const deadline = Date.now() + 15_000;
  let created = await post(request, admin, 'profiles', { name, description: 'kn-acceptance p2/04' });
  while (created.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    created = await post(request, admin, 'profiles', { name, description: 'kn-acceptance p2/04' });
  }
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** Grants `permission` to `profile` as the admin; returns the grant's id. */
export async function grantSystem(request: APIRequestContext, profile: string, permission: string): Promise<string> {
  const created = await post(request, admin, 'profile-system-permissions', { profileId: profile, permissionName: permission });
  expect(created.status, `grant ${permission}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Gives `profile` an object grant on `collection` as the admin; returns the grant's id. */
export async function grantObject(
  request: APIRequestContext,
  profile: string,
  collection: string,
  flags: Partial<Crud>,
): Promise<string> {
  const created = await post(request, admin, 'profile-object-permissions', {
    profileId: profile,
    collectionId: collection,
    ...NONE,
    ...flags,
  });
  expect(created.status, `object grant: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Gives one field a visibility for `profile` as the admin; returns the grant's id. */
export async function grantField(request: APIRequestContext, profile: string, field: string, visibility: string): Promise<string> {
  const created = await post(request, admin, 'profile-field-permissions', { profileId: profile, fieldId: field, visibility });
  expect(created.status, `field grant: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

export interface UserCollection {
  readonly id: string;
  readonly name: string;
  readonly idPrefix: string;
  /** Field name to field id. */
  readonly fieldIds: Record<string, string>;
}

/**
 * Posts as the admin, asking again for up to 15 s while the answer is `503`: the edge closes a
 * tenant while its policy snapshot reloads after a grant edit, and core answers busy while the
 * tenant converges (gate 42859896247, split). Says whether a retry was needed.
 */
async function postConverging(
  request: APIRequestContext,
  collection: string,
  attributes: Record<string, unknown>,
): Promise<{ result: ApiResult; retried: boolean }> {
  const deadline = Date.now() + 15_000;
  let result = await post(request, admin, collection, attributes);
  let retried = false;
  while (result.status === 503 && Date.now() < deadline) {
    await sleep(250);
    retried = true;
    result = await post(request, admin, collection, attributes);
  }
  return { result, retried };
}

/** Whether `result` is the `400 unique` refusal of a duplicate name. */
function unique(result: ApiResult): boolean {
  const errors = Array.isArray(result.body.errors) ? result.body.errors : [];
  return result.status === 400 && errors.some((error) => isRecord(error) && error.code === 'unique');
}

/** Creates a data collection with STRING `fields` as the admin, and waits until it is served. */
export async function createCollection(
  request: APIRequestContext,
  fields: readonly string[],
  name = uniqueName(),
): Promise<UserCollection> {
  const created = await withCollectionPrefix(name, async (idPrefix) => {
    const { result, retried } = await postConverging(request, 'collections', { name, displayName: `Acc ${name}`, idPrefix });
    return { ...result, retried };
  });
  // A 503 after the definition committed (kn-core#212, not in every pinned core) makes the retry a
  // duplicate: the collection is there, so read it back by its unique name.
  let collection;
  if (created.retried && unique(created)) {
    const id = await collectionId(request, name);
    const read = await call(request, admin, 'GET', `/api/collections/${id}`);
    expect(read.status, show(read)).toBe(200);
    collection = resourceOf(read);
  } else {
    expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
    collection = resourceOf(created);
  }
  const id = collection.id;
  const idPrefix = collection.attributes.idPrefix;
  if (typeof idPrefix !== 'string' || !/^[a-z]{3}$/.test(idPrefix)) throw new Error('invalid collection idPrefix');
  const fieldIds: Record<string, string> = {};
  for (const field of fields) {
    const added = (await postConverging(request, 'fields', { collectionId: id, name: field, displayName: field, fieldType: 'STRING' })).result;
    expect(added.status, `create field ${field}: ${show(added)}`).toBe(201);
    fieldIds[field] = resourceOf(added).id;
  }
  await eventually(`/api/${name} is served`, async () => (await call(request, admin, 'GET', `/api/${name}?page[size]=1`)).status === 200);
  return { id, name, idPrefix, fieldIds };
}

/** Deletes a collection with `?confirmDestructive=true`; any status is accepted (cleanup). */
export function deleteCollection(request: APIRequestContext, id: string): Promise<ApiResult> {
  return call(request, admin, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
}

/** The id of the served collection named `name` (a system one included). */
export async function collectionId(request: APIRequestContext, name: string): Promise<string> {
  const rows = await list(request, admin, 'collections', { name });
  expect(rows.length, `one collection named ${name}`).toBe(1);
  return rows[0].id;
}

/** `/api/me/permissions` of a client. */
export async function mePermissions(
  request: APIRequestContext,
  client: Client,
): Promise<{
  systemPermissions: Record<string, boolean>;
  objectPermissions: Record<string, Crud>;
  fieldPermissions: Record<string, Record<string, string>>;
}> {
  const result = await call(request, client, 'GET', '/api/me/permissions');
  expect(result.status, `${client.label}: ${show(result)}`).toBe(200);
  // Spec p2/40: the `principal-permissions` resource; its attributes are the three maps.
  return resourceOf(result).attributes as never;
}

// ---------------------------------------------------------------------------------------------
// A user on a profile: claim link (slice p1/09a), then direct login
// ---------------------------------------------------------------------------------------------

const issuerBaseValue = optional('OIDC_ISSUER_BASE');
const issuerBase: string | null = issuerBaseValue === null ? null : trimBase(issuerBaseValue);

const WAIT_ISSUER =
  "needs OIDC_ISSUER_BASE: the stack's KELTA_AUTH_ISSUER_URI, under which a new user's claim link is minted and the user signs in";

function needIssuerBase(): string {
  test.skip(issuerBase === null, WAIT_ISSUER);
  return issuerBase as string;
}

/** The tenant slug: the last path segment of API_BASE_URL. */
function tenantSlug(): string {
  return new URL(apiBase).pathname.split('/').filter((s) => s !== '').at(-1) ?? '';
}

/** A URL under a tenant issuer, fetched on OIDC_ISSUER_BASE's origin (the link names the public one). */
function reachIssuer(url: string): string {
  const target = new URL(url);
  return `${new URL(needIssuerBase()).origin}${target.pathname}${target.search}`;
}

/** An attribute of a tag, entity-decoded, or null. */
function attribute(tag: string, name: string): string | null {
  const match = tag.match(new RegExp(`(?:^|\\s)${name}\\s*=\\s*"([^"]*)"`, 'i'));
  return match === null
    ? null
    : match[1].replace(/&#x2F;|&#47;/gi, '/').replace(/&#x3D;|&#61;/gi, '=').replace(/&quot;/g, '"').replace(/&amp;/g, '&');
}

/** Gives user `userId` a password through a claim link the admin mints, as a browser does. Never prints the link. */
async function claim(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, userId: string): Promise<string> {
  const mint = () => credentialRequest(`${needIssuerBase()}/${tenantSlug()}/claim-links`, () => request.post(`${needIssuerBase()}/${tenantSlug()}/claim-links`, {
    data: JSON.stringify({ data: { type: 'claim-links', attributes: { userId } } }),
    headers: {
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
      Authorization: `Bearer ${admin.token}`,
    },
    failOnStatusCode: false,
    maxRedirects: 0,
  }), "POST");
  // Identity answers 503 while core's admission of the minter is busy (the tenant converges after
  // a grant edit: gate 42859896247, all-in-one). A new mint supersedes any earlier link, so the
  // fixture asks again for up to 15 s, as createProfile does.
  const deadline = Date.now() + 15_000;
  let minted = await mint();
  while (minted.status() === 503 && Date.now() < deadline) {
    await sleep(250);
    minted = await mint();
  }
  expect(minted.status(), 'mint a claim link').toBe(201);
  const body: unknown = JSON.parse(await credentialText(minted));
  const data = isRecord(body) && isRecord(body.data) ? body.data : {};
  const url = new URL(String(isRecord(data.attributes) ? data.attributes.url : ''));
  const claimToken = url.hash.replace(/^#/, '');
  url.hash = '';
  const password = generatedPassword();
  const browser = await playwright.request.newContext();
  try {
    const page = await credentialRequest(reachIssuer(url.toString()), () => browser.get(reachIssuer(url.toString()), { headers: { Accept: 'text/html' }, failOnStatusCode: false }), "GET");
    expect(page.status(), 'the claim page').toBe(200);
    const html = await page.text();
    const form = [...html.matchAll(/<form\b([^>]*)>([\s\S]*?)<\/form>/gi)].find((m) => /name="newPassword"/.test(m[2]));
    if (form === undefined) {
      throw new Error('the claim page has no newPassword form');
    }
    const hidden: Record<string, string> = {};
    for (const input of form[2].matchAll(/<input\b[^>]*>/gi)) {
      const name = attribute(input[0], 'name');
      if (name !== null && attribute(input[0], 'type')?.toLowerCase() === 'hidden') {
        hidden[name] = attribute(input[0], 'value') ?? '';
      }
    }
    const action = new URL(attribute(` ${form[1]}`, 'action') ?? '', url).toString();
    const post = () => credentialRequest(reachIssuer(action), () => browser.post(reachIssuer(action), {
      form: { ...hidden, token: claimToken, newPassword: password, confirmPassword: password },
      headers: { Accept: 'text/html' },
      maxRedirects: 0,
      failOnStatusCode: false,
    }), "POST");
    // A full sign-in admission answers 503 (spec p2/11); a 503 never sets the password, so the
    // same link is posted again.
    let posted = await post();
    for (let attempt = 0; attempt < 5 && posted.status() === 503; attempt += 1) {
      const wait = Number(posted.headers()['retry-after'] ?? '1');
      await new Promise((resolve) => setTimeout(resolve, (Number.isFinite(wait) && wait > 0 ? wait : 1) * 1000));
      posted = await post();
    }
    expect(posted.status(), 'the claim post').toBeLessThan(400);
    return password;
  } finally {
    await browser.dispose();
  }
}

/** Creates an ACTIVE internal user on `profile` and signs it in; returns its client and id. */
export async function userOn(
  playwright: PlaywrightWorkerArgs['playwright'],
  request: APIRequestContext,
  profile: string,
  label = 'tenant A user',
): Promise<{ client: Client; userId: string }> {
  needIssuerBase();
  const email = `acc-p204-${token()}@example.com`;
  const created = await post(request, admin, 'users', { email, userType: 'INTERNAL', status: 'ACTIVE', profileId: profile });
  expect(created.status, `create user: ${show(created)}`).toBe(201);
  const userId = resourceOf(created).id;
  const password = await claim(playwright, request, userId);
  const slug = tenantSlug();
  const signedIn = await credentialRequest(reachIssuer(`${needIssuerBase()}/${slug}/auth/direct-login`), () => request.post(reachIssuer(`${needIssuerBase()}/${slug}/auth/direct-login`), {
    data: { username: email, password, tenantSlug: slug },
    failOnStatusCode: false,
  }), "POST");
  expect(signedIn.status(), 'direct login').toBe(200);
  const tokens: unknown = JSON.parse(await credentialText(signedIn));
  const accessToken = isRecord(tokens) ? String(tokens.access_token) : '';
  return { client: { label, base: apiBase, token: accessToken }, userId };
}

/** Moves a user to another profile (cleanup before a profile delete); any status is accepted. */
export function moveUser(request: APIRequestContext, userId: string, profile: string): Promise<ApiResult> {
  return patch(request, admin, 'users', userId, { profileId: profile });
}

/** Deactivates a user made by a case (Kelta Next has no user delete); any status is accepted. */
export function deactivateUser(request: APIRequestContext, userId: string): Promise<ApiResult> {
  return patch(request, admin, 'users', userId, { status: 'INACTIVE' });
}
