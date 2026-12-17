import { credentialRequest } from '../../support/credential-results';
/**
 * P2.40 — JSON:API 1.1 conformance of every API operation kn-protocol's OpenAPI lists (spec:
 * kn-dev/specs/p2/40-jsonapi-conformance.md → Conformance suite, §6).
 *
 * Kelta Next suite, every case `forSlice('p2/40')`. Generic: the operations come from
 * ../conformance/operations.json (kn-protocol's `generated/jsonapi-operations.json`, vendored), so
 * a route added to the OpenAPI is checked here without a case of its own. Its path parameters are
 * resolved by name below; a parameter with no resolver fails "every listed operation is probed".
 *
 * An operation another Phase 2 slice adds (SLICE_OF below) is probed once that slice is built too.
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, MEMBER_TOKEN, PLATFORM_TOKEN,
 * OIDC_ISSUER_BASE for the two issuer routes). The cases create a record fixture (three user
 * collections), a member token and, when tenant A stores no setting value, one value of
 * `users.locale.default` at its default; they remove them at the end. The type and id probes never
 * write (spec rule 6).
 */
import { readFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { operationOwner, projectOperations, validateOperationScope } from '../../support/operation-owners.mjs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  checkAnswer,
  checkDocument,
  describe as describeViolations,
  familyOf,
  isLegalImplementationName,
  JSON_API,
  type Answer,
  type Context,
} from '../support/jsonapi';
import { forSlice, sliceBuilt } from '../support/slices';
import { admin, member, needIssuerBase, platform, relatedId, resourceOf, call, eventually, isRecord, WAITS, type Client } from '../support/tenancy';
import { createRecord, createRecordFixture, deleteRecordFixture, type RecordFixture } from '../support/records';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { registerRunSecret, markRunSecretCaptureIncomplete } from '../../support/run-secrets.mjs';
import { wire } from '../../support/wire';

// This file mints a real self-PAT; never retain its response in browser traces.
test.use({trace: 'off'});

/** One entry of kn-protocol's `generated/jsonapi-operations.json` (scripts/jsonapi-lint.mjs). */
interface ListedOperation {
  readonly server: string;
  readonly method: 'GET' | 'POST' | 'PATCH' | 'DELETE';
  readonly path: string;
  readonly operationId: string;
  readonly caller: 'member' | 'admin' | 'platform' | 'public';
  readonly body: boolean;
  readonly families: readonly string[];
  readonly familyParameters: readonly string[];
  readonly parameters: ReadonlyArray<{ readonly name: string; readonly required: boolean }>;
  readonly success: number;
  readonly file: string;
  /** Why a `201` has no `Location` (spec A23's exception). */
  readonly noLocation?: string;
}

interface Operation extends ListedOperation {
  /** `api`: under the tenant's API base; `issuer`: under the issuer base (kn-identity's two routes). */
  readonly base: 'api' | 'issuer';
  /** Every query parameter the operation admits: its family parameters and implementation parameters. */
  readonly queryParameters: readonly string[];
  /** The slice that serves it (spec p2/40 for every Phase 1 route it reshapes). */
  readonly slice: string;
}

const here = dirname(fileURLToPath(import.meta.url));
const operationBytes = readFileSync(join(here, '..', 'conformance', 'operations.json'));
const hash = (bytes: Buffer): string => createHash('sha256').update(bytes).digest('hex');
const requestedScope = process.env.KN_GATE_OPERATION_SCOPE;
const scope = requestedScope === undefined ? undefined : validateOperationScope(
  JSON.parse(requestedScope) as unknown,
  hash(readFileSync(join(here, '..', '..', 'milestones', 'implemented-platform-cohort.yaml'))),
  hash(operationBytes),
);
const OPERATIONS: readonly Operation[] = projectOperations(
  (JSON.parse(operationBytes.toString('utf8')) as {operations: ListedOperation[]}).operations, scope,
).map((op) => ({
  ...op,
  base: op.server === '{issuer}' ? 'issuer' : 'api',
  queryParameters: [...op.familyParameters, ...op.parameters.map((p) => p.name)],
  slice: operationOwner(op),
}));

/** The operations the stack under test serves: every listed one whose slice is built. */
const SERVED = OPERATIONS.filter((op) => sliceBuilt(op.slice));

const WRONG_TYPE = 'conformance-wrong-type';

function slugOf(client: Client): string {
  return new URL(client.base).pathname.split('/').filter((s) => s !== '').at(-1) ?? '';
}

function requiredMember(): Client {
  if (member === null) throw new Error(WAITS.member);
  return member;
}

function callerOf(op: Operation): Client {
  if (op.caller === 'platform') {
    if (platform === null) throw new Error(WAITS.platform);
    return platform;
  }
  if (op.caller === 'member') return requiredMember();
  // `admin`, and `public` (kn-identity's headless routes, kn-dev spec p5/11), which take no
  // credential: any client's request is anonymous to them.
  return admin;
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

/**
 * A `503` is the platform refusing while it converges (a replica whose authorization snapshot has
 * not caught up with a write on the other one: gate 42823995127, split); it is retried after its
 * `Retry-After` for up to CONVERGE_MS from the first refusal, then returned. No case of this suite
 * expects a `503`.
 */
const CONVERGE_MS = 15_000;

async function send(
  request: APIRequestContext,
  client: Client,
  method: string,
  url: string,
  headers: Record<string, string>,
  body?: string,
): Promise<Answer> {
  let answer = await sendOnce(request, client, method, url, headers, body);
  const deadline = Date.now() + CONVERGE_MS;
  while (answer.status === 503 && Date.now() < deadline) {
    const seconds = Number(answer.headers['retry-after']);
    const delay = Number.isFinite(seconds) && seconds > 0 ? Math.min(seconds * 1000, 5_000) : 250;
    await new Promise((resolve) => setTimeout(resolve, delay));
    answer = await sendOnce(request, client, method, url, headers, body);
  }
  return answer;
}

async function sendOnce(
  request: APIRequestContext,
  client: Client,
  method: string,
  url: string,
  headers: Record<string, string>,
  body?: string,
): Promise<Answer> {
  const response = await credentialRequest(url, () => request.fetch(url, {
    method,
    headers: { Authorization: `Bearer ${client.token ?? ''}`, ...headers },
    data: body,
    failOnStatusCode: false,
  }), method);
  const text = await response.text();
  let parsed: unknown = null;
  if (text.trim() !== '') {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { unparsable: text.slice(0, 200) };
    }
  }
  return { status: response.status(), headers: response.headers(), body: parsed };
}

function show(answer: Answer): string {
  return `${answer.status} ${answer.headers['content-type'] ?? ''} ${JSON.stringify(answer.body).slice(0, 600)}`;
}

function errorsOf(answer: Answer): Array<Record<string, unknown>> {
  const body = answer.body as { errors?: unknown } | null;
  return Array.isArray(body?.errors) ? (body.errors as Array<Record<string, unknown>>) : [];
}

function expectRefusal(answer: Answer, status: number, ctx: Context, source?: Record<string, string>, code?: string): void {
  expect(answer.status, show(answer)).toBe(status);
  const violations = checkAnswer(answer, ctx);
  expect(violations, describeViolations(violations)).toEqual([]);
  if (source !== undefined) {
    expect(errorsOf(answer).map((e) => e.source), show(answer)).toContainEqual(source);
  }
  if (code !== undefined) {
    expect(errorsOf(answer).map((e) => e.code), show(answer)).toContain(code);
  }
}

// ---------------------------------------------------------------------------------------------
// Path parameters
// ---------------------------------------------------------------------------------------------

interface Fixtures {
  records: RecordFixture | null;
  /** Two accounts, so a list pages with page[size]=1. */
  accountIds: string[];
  /** A personal access token of the member, so `/api/me/tokens/{id}` resolves (slice p2/01). */
  tokenUrl: string | null;
  /** The setting value the fixture stored, so `/api/admin/setting-values/{id}` resolves; null if tenant A had one. */
  settingValueId: string | null;
  /** Any value tenant A stores (the fixture's, else one already there): what the item paths resolve to. */
  anySettingValueId: string | null;
  memberReadGrants: string[];
  /** A config apply of the fixture, so `/api/admin/config/applies/{id}` resolves (slice p2/31). */
  applyId: string | null;
  /** A search reindex job, so `/api/admin/search-reindexes/{id}` resolves (slice p2/32). */
  reindexId: string | null;
  /** The member's own rows, so the `/api/me/…/{id}` paths resolve (slices p2/22, p2/23, p2/28). */
  personal: Record<'list-views' | 'setting-values' | 'ui-menus', string | null>;
  /** A published view the member may render (slice p2/29). */
  view: { id: string; name: string } | null;
  /** A user the fixture created, whose identity work `/{slug}/user-delivery-work/{operationId}` reads (slice p2/17). */
  work: { userId: string; operationId: string } | null;
}

const fixtures: Fixtures = {
  records: null, accountIds: [], tokenUrl: null, settingValueId: null, anySettingValueId: null, memberReadGrants: [],
  applyId: null, reindexId: null, personal: { 'list-views': null, 'setting-values': null, 'ui-menus': null }, view: null, work: null,
};

/** The packaged config item the `/packaged` path reads: a seeded setup view (slice p2/41). */
const PACKAGED_ITEM = { type: 'ui-views', key: 'core.setup' } as const;

/** A setup view safe mode serves (slice p2/41). */
const SAFE_VIEW = 'core.setup';
/** Operations that admit `page[size]` but serve the top page only, with no other page to link. */
const TOP_PAGE_ONLY = new Set(['/api/_search']);

/** A tenant-scope setting the fixture may store at its default when tenant A stores none. */
const FIXTURE_SETTING = { key: 'users.locale.default', value: 'en_US' } as const;

/** `{collection}` → the fixture's accounts; `{id}` after it → an account; the rest by their reads. */
async function resolve(request: APIRequestContext, op: Operation): Promise<string | null> {
  const fx = fixtures.records;
  // The fixture's accounts collection tracks history (spec p2/30), so its first record has version
  // 1, its creation, which the member may read.
  const history = /^\/api\/\{collection\}\/\{id\}\/(_diff|_history(?:\/\{version\})?)$/.exec(op.path);
  if (history !== null) {
    const id = fixtures.accountIds[0];
    if (fx === null || id === undefined) return null;
    return `/api/${encodeURIComponent(fx.accounts.name)}/${encodeURIComponent(id)}/${(history[1] ?? '').replace('{version}', '1')}`;
  }
  // A revert restores a version of a config item (`metadata-reverts`, spec p2/30): the fixture's
  // accounts collection, whose version 1 is its creation.
  if (op.path === '/api/{collection}/{id}/_revert') {
    return fx === null ? null : `/api/collections/${encodeURIComponent(fx.accounts.id)}/_revert`;
  }
  if (op.path === '/api/admin/config/types/{type}/items/{key}/packaged') {
    return `/api/admin/config/types/${PACKAGED_ITEM.type}/items/${encodeURIComponent(PACKAGED_ITEM.key)}/packaged`;
  }
  const personal = /^\/api\/me\/(list-views|setting-values|ui-menus)\/\{id\}$/.exec(op.path);
  if (personal !== null) {
    const id = fixtures.personal[personal[1] as keyof Fixtures['personal']];
    return id === null ? null : op.path.replace('{id}', encodeURIComponent(id));
  }
  if (op.path === '/api/admin/config/applies/{id}') {
    return fixtures.applyId === null ? null : op.path.replace('{id}', encodeURIComponent(fixtures.applyId));
  }
  if (op.path === '/api/admin/search-reindexes/{id}') {
    return fixtures.reindexId === null ? null : op.path.replace('{id}', encodeURIComponent(fixtures.reindexId));
  }
  if (op.path === '/api/ui-views/{name}/render') {
    return fixtures.view === null ? null : op.path.replace('{name}', encodeURIComponent(fixtures.view.name));
  }
  if (op.path === '/api/ui/safe/views/{name}') return op.path.replace('{name}', encodeURIComponent(SAFE_VIEW));
  if (op.path === '/{slug}/user-delivery-work/{operationId}') {
    if (fixtures.work === null) return null;
    return op.path.replace('{slug}', encodeURIComponent(slugOf(admin))).replace('{operationId}', encodeURIComponent(fixtures.work.operationId));
  }
  const names = [...op.path.matchAll(/\{([^}]+)\}/g)].map((m) => m[1] ?? '');
  let path = op.path;
  for (const name of names) {
    let value: string | null = null;
    if (name === 'slug') value = slugOf(callerOf(op));
    else if (name === 'collection') value = fx?.accounts.name ?? null;
    else if (name === 'id' && path.includes(fx?.accounts.name ?? '\u0000')) value = fixtures.accountIds[0] ?? null;
    else if (name === 'id' && /\/tenants\/[^/]+\/setting-values$/.test(path.slice(0, path.indexOf('{id}') - 1))) {
      // A platform admin's view of tenant A's values: the one the fixture stored.
      value = fixtures.anySettingValueId;
    } else if (name === 'version') value = '1';
    else if (name === 'name') value = fx?.accounts.name ?? null;
    else if (name === 'type') value = 'collections';
    else if (name === 'userId') value = await firstId(request, callerOf(op), '/api/me', requiredMember());
    else if (name === 'tenantId') value = await tenantIdOf(request, admin);
    else {
      // Any other parameter: the first id of the list its path segment names (`/x/{p}` → GET `/x`),
      // with the parameters before it already resolved.
      const template = op.path.slice(0, op.path.indexOf(`{${name}}`) - 1);
      const parent = path.slice(0, path.indexOf(`{${name}}`) - 1);
      const caller = op.base === 'issuer' ? null : callerOf(op);
      if (caller !== null && OPERATIONS.some((o) => o.method === 'GET' && o.path === template)) {
        value = await firstId(request, caller, parent);
        // A config item's id is `<type>/<key>`; its path takes the key.
        if (value !== null && name === 'key' && template.endsWith('/items')) value = value.slice(value.indexOf('/') + 1);
      }
    }
    if (value === null) return null;
    path = path.replace(`{${name}}`, encodeURIComponent(value));
  }
  return path;
}

async function firstId(request: APIRequestContext, client: Client, path: string, as?: Client): Promise<string | null> {
  const caller = as ?? client;
  const answer = await send(request, caller, 'GET', `${caller.base}${path}`, { Accept: JSON_API });
  const data = (answer.body as { data?: unknown } | null)?.data;
  const first = Array.isArray(data) ? data[0] : data;
  const id = (first as { id?: unknown } | undefined)?.id;
  return typeof id === 'string' ? id : null;
}

/** The caller's tenant id: the `tenant` relationship of `GET /api/me`. */
async function tenantIdOf(request: APIRequestContext, client: Client): Promise<string | null> {
  const me = await call(request, client, 'GET', '/api/me');
  return me.status === 200 ? relatedId(resourceOf(me), 'tenant') : null;
}

/** Values for an operation's required implementation parameters (`_diff`'s versions). */
const REQUIRED_VALUES: Readonly<Record<string, string>> = { fromVersion: '1', toVersion: '1' };

/** Family parameters an operation requires though the OpenAPI lists them as a family (search's text). */
const REQUIRED_FAMILY: Readonly<Record<string, string>> = { search: 'filter%5Btext%5D=jac' };

/**
 * The URL of a resolved path: `/api/…` under the caller's base, `/{slug}/…` under the issuer base,
 * with the operation's required parameters (a parameter with no value here fails the case).
 */
function urlOf(op: Operation, path: string): string {
  const base = op.base === 'issuer' ? `${needIssuerBase()}${path}` : `${callerOf(op).base}${path}`;
  const required = op.parameters.filter((p) => p.required).map((p) => {
    const value = REQUIRED_VALUES[p.name];
    if (value === undefined) throw new Error(`${op.method} ${op.path}: add a value for the required parameter ${p.name}`);
    return `${encodeURIComponent(p.name)}=${encodeURIComponent(value)}`;
  });
  const family = REQUIRED_FAMILY[op.operationId];
  if (family !== undefined) required.push(family);
  return required.length === 0 ? base : `${base}?${required.join('&')}`;
}

/** `url` with one more query string part. */
function withQuery(url: string, query: string): string {
  return `${url}${url.includes('?') ? '&' : '?'}${query}`;
}

function contextOf(op: Operation): Context {
  return { slug: op.base === 'api' ? slugOf(callerOf(op)) : null };
}

function admits(op: Operation, family: string): boolean {
  return op.families.includes(family);
}

// ---------------------------------------------------------------------------------------------
// The checker (no stack)
// ---------------------------------------------------------------------------------------------

const SELF = '/acme/api/accounts/1';
const good = {
  jsonapi: { version: '1.1' },
  data: {
    type: 'accounts',
    id: '1',
    attributes: { name: 'A', settings: { theme: 'dark' } },
    relationships: { region: { data: { type: 'regions', id: '9' } } },
    links: { self: SELF },
  },
  included: [{ type: 'regions', id: '9', attributes: { name: 'R' }, links: { self: '/acme/api/regions/9' } }],
};
const goodError = {
  jsonapi: { version: '1.1' },
  errors: [{ status: '400', code: 'INVALID_QUERY', title: 'Bad Request', detail: 'x', source: { parameter: 'foo' }, meta: { requestId: 'r' } }],
};
const ok = (body: unknown, status = 200): Answer => ({ status, headers: { 'content-type': JSON_API }, body });
const ctx: Context = { slug: 'acme' };

function mutate(fn: (doc: Record<string, any>) => void, base: unknown = good): Record<string, unknown> {
  const doc = structuredClone(base) as Record<string, any>;
  fn(doc);
  return doc;
}

/**
 * The rows the Phase 2 item paths resolve to: the member's own list view, setting value and menu,
 * a view the member may render, a config apply, a search reindex and a user's identity work. Each
 * is made only when its operation is served; afterAll removes what can be removed.
 */
async function personalFixtures(request: APIRequestContext): Promise<void> {
  const served = (path: string) => SERVED.some((op) => op.path === path);
  const json = { Accept: JSON_API, 'Content-Type': JSON_API };
  const make = async (client: Client, path: string, body: unknown, status = 201): Promise<Answer> => {
    const answer = await send(request, client, 'POST', `${client.base}${path}`, json, JSON.stringify(body));
    expect(answer.status, `${path}: ${show(answer)}`).toBe(status);
    return answer;
  };
  const idOf = (answer: Answer): string => String((answer.body as { data?: { id?: unknown } }).data?.id ?? '');
  const fx = fixtures.records;
  if (fx !== null && served('/api/me/list-views/{id}')) {
    fixtures.personal['list-views'] = idOf(await make(requiredMember(), '/api/me/list-views', {
      data: {
        type: 'list-views',
        attributes: { name: `jac-view-${Date.now()}`, displayName: 'Conformance view', columns: ['name'] },
        relationships: { collectionId: { data: { type: 'collections', id: fx.accounts.id } } },
      },
    }));
  }
  if (served('/api/me/setting-values/{id}')) {
    fixtures.personal['setting-values'] = idOf(await make(requiredMember(), '/api/me/setting-values', {
      data: { type: 'setting-values', attributes: { key: 'ui.density', value: 'compact' } },
    }));
  }
  if (served('/api/me/ui-menus/{id}')) {
    fixtures.personal['ui-menus'] = idOf(await make(requiredMember(), '/api/me/ui-menus', {
      data: { type: 'ui-menus', attributes: { name: 'favorites', displayName: 'Favorites', items: [] } },
    }));
  }
  if (served('/api/ui-views/{name}/render')) {
    const name = `jac.view-${Date.now()}`;
    const definition = {
      schemaVersion: 1, state: {}, sources: {}, actions: {},
      nodes: [{ kind: 'component', id: 'heading', type: 'kn.page-header', componentVersion: '1.0.0', props: { title: 'Conformance' }, slots: {}, events: {} }],
    };
    const made = await make(admin, '/api/ui-views', {
      data: { type: 'ui-views', attributes: { name, displayName: 'Conformance view', active: true, published: true, requiredPermission: null, definition } },
    });
    fixtures.view = { id: idOf(made), name };
    const member = requiredMember();
    await eventually('the conformance view renders for the member', async () =>
      (await send(request, member, 'GET', `${member.base}/api/ui-views/${encodeURIComponent(name)}/render`, { Accept: JSON_API })).status === 200);
  }
  if (fx !== null && served('/api/admin/config/applies/{id}')) {
    // One applied change: the accounts collection's description, through a plan and its apply.
    const exported = await send(request, admin, 'POST', `${admin.base}/api/admin/config/exports`, json, JSON.stringify({ data: { type: 'config-exports', attributes: {} } }));
    expect(exported.status, show(exported)).toBe(200);
    const all = ((exported.body as { data?: { attributes?: { files?: Array<{ path: string; content: string }> } } }).data?.attributes?.files ?? [])
      .filter((file) => file.path !== 'config-tree.json')
      .map((file) => ({ path: file.path, content: file.content }));
    const files = all.map((file) => {
      if (!file.path.startsWith('collections/')) return file;
      const item = JSON.parse(file.content) as Record<string, unknown>;
      if (item.name !== fx.accounts.name) return file;
      return { path: file.path, content: `${JSON.stringify({ ...item, description: 'conformance apply' }, null, 2)}\n` };
    });
    const attributes = { environment: 'default', mode: 'merge', files };
    const planned = await send(request, admin, 'POST', `${admin.base}/api/admin/config/plans`, json, JSON.stringify({ data: { type: 'config-plans', attributes } }));
    expect(planned.status, show(planned)).toBe(200);
    const plan = (planned.body as { data: { attributes: { digest: string; touchesAdministrators?: boolean } } }).data.attributes;
    fixtures.applyId = idOf(await make(admin, '/api/admin/config/applies', {
      data: { type: 'config-applies', attributes: { ...attributes, planDigest: plan.digest, touchesAdministrators: plan.touchesAdministrators === true, allowDestructive: false } },
    }));
  }
  if (served('/api/admin/search-reindexes/{id}')) {
    fixtures.reindexId = idOf(await make(admin, '/api/admin/search-reindexes', { data: { type: 'search-reindexes', attributes: {} } }, 202));
  }
  if (served('/{slug}/user-delivery-work/{operationId}')) {
    const profiles = await call(request, admin, 'GET', `/api/profiles?filter%5Bname%5D%5Beq%5D=${encodeURIComponent('Standard User')}`);
    const profileId = (profiles.body as { data?: Array<{ id?: string }> }).data?.[0]?.id ?? '';
    const user = await make(admin, '/api/users', {
      data: {
        type: 'users',
        attributes: { email: `jac-work-${Date.now()}@example.com`, firstName: 'Conformance', lastName: 'Work' },
        relationships: { profileId: { data: { type: 'profiles', id: profileId } } },
      },
    });
    // Core's committed user carries its identity work in `data.meta` (spec p2/17).
    const work = (user.body as { data?: { meta?: { identityWork?: { id?: unknown } } } }).data?.meta?.identityWork?.id;
    expect(typeof work, show(user)).toBe('string');
    fixtures.work = { userId: idOf(user), operationId: String(work) };
  }
}

test.describe('P2.40 JSON:API conformance', forSlice('p2/40'), () => {
  test.describe('the checker', () => {
    test('conforming documents pass', () => {
      expect(checkAnswer(ok(good), ctx)).toEqual([]);
      expect(checkAnswer(ok(goodError, 400), ctx)).toEqual([]);
      const list = { jsonapi: { version: '1.1' }, data: [good.data], meta: { page: { number: 1 } }, links: { self: '/acme/api/accounts?page%5Bsize%5D=1', next: null } };
      expect(checkAnswer(ok(list), ctx)).toEqual([]);
      expect(checkAnswer({ status: 204, headers: {}, body: null }, ctx)).toEqual([]);
      // Rule 4: a resource may carry other links beside self.
      expect(checkAnswer(ok(mutate((d) => (d.data.links.history = '/acme/api/accounts/1/_history'))), ctx)).toEqual([]);
    });

    const faults: Array<[string, string, Answer]> = [
      ['top-level', '`metadata` at the top level', ok(mutate((d) => (d.metadata = {})))],
      ['top-level', 'data with errors', ok(mutate((d) => (d.errors = goodError.errors)))],
      ['top-level', 'included without data', ok(mutate((d) => delete d.data))],
      ['top-level', 'no jsonapi member', ok(mutate((d) => delete d.jsonapi))],
      ['fields-namespace', 'an attribute named id', ok(mutate((d) => (d.data.attributes.id = '1')))],
      ['fields-namespace', 'a name both attribute and relationship', ok(mutate((d) => (d.data.attributes.region = '9')))],
      ['reserved-member', '`links` inside an attribute value', ok(mutate((d) => (d.data.attributes.settings = { links: {} })))],
      ['resource', 'a resource without type', ok(mutate((d) => delete d.data.type))],
      ['relationship', 'a relationship without data, links or meta', ok(mutate((d) => (d.data.relationships.region = {})))],
      ['relationship', 'linkage without type', ok(mutate((d) => (d.data.relationships.region = { data: { id: '9' } })))],
      ['error-object', 'an error with an unknown member', ok(mutate((d) => (d.errors[0].hint = 'x'), goodError), 400)],
      ['error-object', 'two source kinds', ok(mutate((d) => (d.errors[0].source = { parameter: 'f', pointer: '/data' }), goodError), 400)],
      ['error-object', 'a numeric status', ok(mutate((d) => (d.errors[0].status = 400), goodError), 400)],
      ['links', 'a link relative to /api', ok(mutate((d) => (d.data.links.self = '/api/accounts/1')))],
      ['links', 'a raw bracket in a link', ok(mutate((d) => (d.data.links.self = '/acme/api/accounts?page[size]=1')))],
      ['links', 'a resource without links.self', ok(mutate((d) => delete d.data.links))],
      ['links', 'an extra resource link outside the tenant API', ok(mutate((d) => (d.data.links.history = '/api/accounts/1/_history')))],
      ['links', 'an extra resource link that is not a string', ok(mutate((d) => (d.data.links.history = { href: '/acme/api/accounts/1/_history' })))],
      ['media-type', 'application/json', { status: 200, headers: { 'content-type': 'application/json' }, body: good }],
      ['media-type', 'a media type parameter', { status: 200, headers: { 'content-type': `${JSON_API}; charset=utf-8` }, body: good }],
      ['duplicate', 'a duplicate included resource', ok(mutate((d) => d.included.push(d.included[0])))],
      ['linkage', 'an included resource no one links', ok(mutate((d) => (d.included[0].id = '8')))],
    ];
    for (const [rule, what, answer] of faults) {
      test(`${what} fails ${rule}`, () => {
        expect(checkAnswer(answer, ctx).map((v) => v.rule)).toContain(rule);
      });
    }

    test('a sparse fieldset with an extra field fails sparse', () => {
      const rules = checkDocument(ok(good), { slug: 'acme', sparse: { accounts: ['name'] } }).map((v) => v.rule);
      expect(rules).toContain('sparse');
    });

    test('implementation parameter names need a character outside a-z', () => {
      expect(isLegalImplementationName('foo')).toBe(false);
      expect(isLegalImplementationName('fromVersion')).toBe(true);
      expect(isLegalImplementationName('max-depth')).toBe(true);
      expect(familyOf('page[size]')).toBe('page');
      expect(familyOf('force')).toBeNull();
    });
  });

  test.describe.serial('every API operation', () => {
    test.beforeAll(async ({ request }) => {
      const user = requiredMember();
      fixtures.records = await createRecordFixture(request, admin, 'jac', {canRead: true, canCreate: true, canEdit: true, canDelete: true});
      // The declared member makes the positive list/get/aggregate probes. Grant only
      // READ on this owned fixture; no create/edit/delete bits or unrelated records.
      const grant = await grantOwnedRecordAccess(
        (method, path, body) => call(request, admin, method, path, body), eventually,
        sliceBuilt('p2/14'), fixtures.records.accounts, {canRead: true},
        (method, path, body) => call(request, user, method, path, body),
      );
      if (grant) fixtures.memberReadGrants.push(grant);
      const accounts = fixtures.records.accounts.name;
      if (sliceBuilt('p2/30')) {
        // Versions are written for a tracked collection (spec p2/30 R1): the accounts made below
        // have version 1, their creation.
        const tracked = await call(request, admin, 'PATCH', `/api/collections/${fixtures.records.accounts.id}`, {
          data: { type: 'collections', id: fixtures.records.accounts.id, attributes: { trackHistory: true } },
        });
        expect(tracked.status, JSON.stringify(tracked.body)).toBe(200);
      }
      for (const slug of ['jac-one', 'jac-two']) {
        const created = await createRecord(request, admin, accounts, { name: slug, slug });
        fixtures.accountIds.push(created.id);
      }
      if (OPERATIONS.some((o) => o.method === 'POST' && o.path === '/api/me/tokens')) {
        const owner = requiredMember();
        const expiresAt = new Date(Date.now() + 86_400_000).toISOString();
        const minted = await send(request, owner, 'POST', `${owner.base}/api/me/tokens`, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify({
          data: { type: 'personal-access-tokens', attributes: { name: `jac-${Date.now()}`, expiresAt } },
        }));
        const row = isRecord(minted.body) && isRecord(minted.body.data) ? minted.body.data : null;
        fixtures.tokenUrl = minted.headers.location ?? (row && typeof row.id === 'string'
          ? `${owner.base}/api/me/tokens/${encodeURIComponent(row.id)}` : null);
        const secret = row && isRecord(row.attributes) ? row.attributes.token : undefined;
        if (typeof secret === 'string' && secret) {
          registerRunSecret(secret); registerRunSecret(encodeURIComponent(secret));
        } else if (minted.status === 201) {
          markRunSecretCaptureIncomplete(); throw new Error('self-PAT fixture lacks its one-time token');
        }
        expect(minted.status).toBe(201);
      }
      const values = await send(request, admin, 'GET', `${admin.base}/api/admin/setting-values`, { Accept: JSON_API });
      expect(values.status, show(values)).toBe(200);
      // The nested item paths serve tenant-scope values only.
      const stored = ((values.body as { data?: { id?: string; attributes?: { scope?: string } }[] } | null)?.data ?? [])
        .filter((row) => row.attributes?.scope === 'tenant');
      if (Array.isArray((values.body as { data?: unknown } | null)?.data) && stored.length === 0) {
        const made = await send(request, admin, 'POST', `${admin.base}/api/admin/setting-values`, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify({
          data: { type: 'setting-values', attributes: { key: FIXTURE_SETTING.key, scope: 'tenant', value: FIXTURE_SETTING.value } },
        }));
        expect(made.status, show(made)).toBe(201);
        fixtures.settingValueId = (made.body as { data?: { id?: string } }).data?.id ?? null;
      }
      fixtures.anySettingValueId = fixtures.settingValueId ?? stored[0]?.id ?? null;
      await personalFixtures(request);
    });

    test.afterAll(async ({ request }) => {
      const failed: string[] = [];
      const cleanup = async (stage: string, action: () => Promise<void>): Promise<void> => {
        try { await action(); } catch { failed.push(stage); }
      };
      if (fixtures.tokenUrl !== null) await cleanup('self-PAT', async () => {
        const owner = requiredMember();
        expect((await send(request, owner, 'DELETE', new URL(fixtures.tokenUrl ?? '', owner.base).toString(), {Accept: JSON_API})).status).toBe(204);
      });
      for (const grant of fixtures.memberReadGrants.splice(0)) await cleanup('owned member READ', () =>
        releaseOwnedRecordAccess((method, path, body) => call(request, admin, method, path, body), eventually, grant));
      for (const [type, id] of Object.entries(fixtures.personal)) {
        if (id !== null) await cleanup(`personal ${type}`, async () => {
          const owner = requiredMember();
          expect((await send(request, owner, 'DELETE', `${owner.base}/api/me/${type}/${encodeURIComponent(id)}`, { Accept: JSON_API })).status).toBe(204);
        });
      }
      if (fixtures.view !== null) await cleanup('view', async () => {
        expect((await send(request, admin, 'DELETE', `${admin.base}/api/ui-views/${encodeURIComponent(fixtures.view?.id ?? '')}`, { Accept: JSON_API })).status).toBe(204);
      });
      if (fixtures.work !== null) await cleanup('work user', async () => {
        const id = fixtures.work?.userId ?? '';
        const off = await send(request, admin, 'PATCH', `${admin.base}/api/users/${encodeURIComponent(id)}`, { Accept: JSON_API, 'Content-Type': JSON_API },
          JSON.stringify({ data: { type: 'users', id, attributes: { status: 'INACTIVE' } } }));
        expect(off.status).toBe(200);
      });
      if (fixtures.settingValueId !== null) await cleanup('setting value', async () => {
        expect((await send(request, admin, 'DELETE', `${admin.base}/api/admin/setting-values/${fixtures.settingValueId}`, {Accept: JSON_API})).status).toBe(204);
      });
      await cleanup('owned records', () => deleteRecordFixture(request, admin, fixtures.records));
      if (failed.length) throw new Error(`JSON:API fixture cleanup failed: ${failed.join(', ')}`);
    });

    test('every listed operation is probed', async ({ request }) => {
      const unresolved: string[] = [];
      for (const op of SERVED) {
        if (op.base === 'issuer') continue;
        if ((await resolve(request, op)) === null) unresolved.push(`${op.method} ${op.path}`);
      }
      expect(unresolved, 'add a resolver for these path parameters').toEqual([]);
      for (const op of SERVED) {
        const bad = op.queryParameters.filter((p) => familyOf(p) === null && !isLegalImplementationName(p));
        expect(bad, `${op.method} ${op.path}: implementation parameters need a character outside a-z`).toEqual([]);
      }
    });

    for (const op of OPERATIONS) {
      // Tagged with the owning slice (`@p8-09` for p8/09), so a gate of an earlier phase counts an
      // operation of a later phase's slice as a later-phase case, not as a skipped gate case.
      test(`${op.method} ${op.path} (${op.operationId})`, { tag: `@${op.slice.replace('/', '-')}` }, async ({ request }) => {
        test.skip(!sliceBuilt(op.slice), `runs when ${op.slice} lands`);
        const path = await resolve(request, op);
        expect(path, `no resolver for ${op.path}`).not.toBeNull();
        const url = urlOf(op, path ?? '');
        const client = callerOf(op);
        const context = contextOf(op);
        const write: Record<string, string> = op.body ? { 'Content-Type': JSON_API } : {};
        const empty = op.body ? '{}' : undefined;

        // C1: a valid GET answers a JSON:API document.
        if (op.method === 'GET') {
          const answer = await send(request, client, 'GET', url, { Accept: JSON_API });
          expect(answer.status, show(answer)).toBe(op.success);
          const violations = checkAnswer(answer, context);
          expect(violations, describeViolations(violations)).toEqual([]);
        }

        // C2: every JSON:API instance of Accept with a foreign parameter is 406.
        expectRefusal(
          await send(request, client, op.method, url, { Accept: `${JSON_API}; charset=utf-8`, ...write }, empty),
          406,
          context,
          { header: 'Accept' },
          'NOT_ACCEPTABLE',
        );

        // C3: a profile parameter and a wildcard are served (no 406). `foo=1` makes the answer the
        // query check's 400, so no probe reaches a handler (a DELETE must not delete).
        for (const accept of [`${JSON_API}; profile="https://example.com/p"`, '*/*']) {
          const answer = await send(request, client, op.method, withQuery(url, 'foo=1'), { Accept: accept, ...write }, empty);
          expect(answer.status, `${accept}: ${show(answer)}`).not.toBe(406);
        }

        // C4: a body that is not application/vnd.api+json is 415.
        if (op.body) {
          for (const type of ['application/json', `${JSON_API}; charset=utf-8`, `${JSON_API}; ext="https://example.com/x"`, null]) {
            const headers: Record<string, string> = { Accept: JSON_API };
            if (type !== null) headers['Content-Type'] = type;
            expectRefusal(await send(request, client, op.method, url, headers, '{}'), 415, context, { header: 'Content-Type' }, 'UNSUPPORTED_MEDIA_TYPE');
          }
        }

        // C5: an unknown parameter is 400, whatever its shape (spec D4).
        for (const name of ['foo', 'fooBar']) {
          expectRefusal(
            await send(request, client, op.method, withQuery(url, `${name}=1`), { Accept: JSON_API, ...write }, empty),
            400,
            context,
            { parameter: name },
          );
        }

        // C6: a family the operation does not admit is 400.
        for (const [family, query] of [['include', 'include=x'], ['sort', 'sort=x'], ['page', 'page%5Bsize%5D=1']] as const) {
          if (admits(op, family)) continue;
          const answer = await send(request, client, op.method, withQuery(url, query), { Accept: JSON_API, ...write }, empty);
          expectRefusal(answer, 400, context);
        }

        // C9: a create of the wrong type is 409 and changes nothing. The probe asks about the
        // document, not about who may create: the declared member holds READ only on the owned
        // fixture, and a caller without create permission is refused (403) before the type is
        // looked at, so the admin, who may create, sends it.
        if (op.method === 'POST' && op.success === 201) {
          const writer = op.caller === 'member' ? admin : client;
          const body = JSON.stringify({ data: { type: WRONG_TYPE, attributes: {} } });
          expectRefusal(await send(request, writer, 'POST', url, { Accept: JSON_API, 'Content-Type': JSON_API }, body), 409, context, undefined, 'TYPE_CONFLICT');
        }

        // C10: an update whose type or id differs from the URL is 409; one without id is 400. As in
        // C9 the probe asks about the document: a member who holds READ only is refused (403)
        // before the document is looked at, so the admin sends the updates and the member reads.
        if (op.method === 'PATCH') {
          const writer = op.caller === 'member' ? admin : client;
          const current = await send(request, client, 'GET', url, { Accept: JSON_API });
          const data = (current.body as { data?: { type?: string; id?: string } } | null)?.data;
          expect(typeof data?.type, `GET ${url}: ${show(current)}`).toBe('string');
          const patch = (doc: unknown) => send(request, writer, 'PATCH', url, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify(doc));
          expectRefusal(await patch({ data: { type: WRONG_TYPE, id: data?.id, attributes: {} } }), 409, context, undefined, 'TYPE_CONFLICT');
          expectRefusal(await patch({ data: { type: data?.type, id: 'conformance-other-id', attributes: {} } }), 409, context, undefined, 'ID_CONFLICT');
          expectRefusal(await patch({ data: { type: data?.type, attributes: {} } }), 400, context);
        }

        // C11: a method the path does not list is 405 with Allow.
        if (op === SERVED.find((o) => o.path === op.path)) {
          const answer = await send(request, client, 'PUT', url, { Accept: JSON_API, 'Content-Type': JSON_API }, '{}');
          expectRefusal(answer, 405, context);
          expect(answer.headers.allow ?? '', show(answer)).not.toBe('');
        }
      });
    }

    test('C7 fields[TYPE] returns exactly the named fields', async ({ request }) => {
      const checked: string[] = [];
      for (const op of SERVED.filter((o) => o.method === 'GET' && admits(o, 'fields'))) {
        const path = await resolve(request, op);
        if (path === null) continue;
        const url = urlOf(op, path);
        const client = callerOf(op);
        const full = await send(request, client, 'GET', url, { Accept: JSON_API });
        const data = (full.body as { data?: unknown } | null)?.data;
        const first = (Array.isArray(data) ? data[0] : data) as { type?: string; attributes?: Record<string, unknown> } | undefined;
        const attribute = Object.keys(first?.attributes ?? {})[0];
        if (first?.type === undefined || attribute === undefined) continue;
        const query = `fields%5B${encodeURIComponent(first.type)}%5D=${encodeURIComponent(attribute)}`;
        const sparse = await send(request, client, 'GET', withQuery(url, query), { Accept: JSON_API });
        expect(sparse.status, show(sparse)).toBe(200);
        const violations = checkAnswer(sparse, { ...contextOf(op), sparse: { [first.type]: [attribute] } });
        expect(violations, `${op.method} ${op.path}\n${describeViolations(violations)}`).toEqual([]);
        checked.push(op.path);
      }
      expect(checked, 'the record list and get at least').toEqual(expect.arrayContaining(['/api/{collection}', '/api/{collection}/{id}']));
    });

    test('C8 pagination links resolve to the same collection', async ({ request }) => {
      for (const op of SERVED.filter((o) => o.method === 'GET' && admits(o, 'page'))) {
        const path = await resolve(request, op);
        if (path === null) continue;
        const client = callerOf(op);
        const first = withQuery(urlOf(op, path), 'page%5Bsize%5D=1');
        const page1 = await send(request, client, 'GET', first, { Accept: JSON_API });
        expect(page1.status, show(page1)).toBe(200);
        const links = (page1.body as { links?: Record<string, unknown> }).links ?? {};
        if (TOP_PAGE_ONLY.has(op.path)) {
          // One page only (search, spec p2/32 C3): no first or last, and self is this request.
          expect(typeof links.self, `${op.path} links.self`).toBe('string');
          expect(new URL(String(links.self), first).pathname, `${op.path} links.self`).toBe(new URL(first).pathname);
          continue;
        }
        for (const name of ['self', 'first', 'last']) {
          expect(typeof links[name], `${op.path} links.${name}`).toBe('string');
        }
        if (typeof links.next !== 'string') continue;
        const next = new URL(links.next, first).toString();
        const page2 = await send(request, client, 'GET', next, { Accept: JSON_API });
        const violations = checkAnswer(page2, contextOf(op));
        expect(violations, `${next}\n${describeViolations(violations)}`).toEqual([]);
        const prev = (page2.body as { links?: Record<string, unknown> }).links?.prev;
        expect(typeof prev, `${next} links.prev`).toBe('string');
        const back = await send(request, client, 'GET', new URL(String(prev), next).toString(), { Accept: JSON_API });
        expect((back.body as { data?: unknown }).data, 'prev of next is the first page').toEqual((page1.body as { data?: unknown }).data);
      }
    });

    test('C12 a 201 has Location equal to links.self, and a client id is 403', async ({ request }) => {
      const accounts = fixtures.records?.accounts.name ?? '';
      const url = `${admin.base}/api/${accounts}`;
      const created = await send(request, admin, 'POST', url, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify({
        data: { type: accounts, attributes: { name: 'jac-three', slug: 'jac-three' } },
      }));
      expect(created.status, show(created)).toBe(201);
      const self = (created.body as { data?: { links?: { self?: string } } }).data?.links?.self;
      expect(created.headers.location, show(created)).toBe(self);
      const withId = await send(request, admin, 'POST', url, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify({
        data: { type: accounts, id: wire('rec', '00000000-0000-4000-8000-000000000123'), attributes: { name: 'jac-four', slug: 'jac-four' } },
      }));
      expectRefusal(withId, 403, { slug: slugOf(admin) }, undefined, 'CLIENT_ID_UNSUPPORTED');
    });

    test('C13 included resources are linked and unique', async ({ request }) => {
      test.skip(!sliceBuilt('p2/03'), 'runs when p2/03 lands (include)');
      const accounts = fixtures.records?.accounts.name ?? '';
      const answer = await send(request, admin, 'GET', `${admin.base}/api/${accounts}?include=region`, { Accept: JSON_API });
      expect(answer.status, show(answer)).toBe(200);
      const violations = checkAnswer(answer, { slug: slugOf(admin), includeSent: true });
      expect(violations, describeViolations(violations)).toEqual([]);
      expect((answer.body as Record<string, unknown>).included, 'include sent: included is present').toBeDefined();
    });
  });
});
