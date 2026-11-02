/**
 * P2.40 — JSON:API 1.1 conformance of every API operation kn-protocol's OpenAPI lists (spec:
 * kn-dev/specs/p2/40-jsonapi-conformance.md → Conformance suite, §6).
 *
 * Kelta Next suite, every case `forSlice('p2/40')`. Generic: the operations come from
 * ../conformance/operations.json (kn-protocol's `generated/jsonapi-operations.json`, vendored), so
 * a route added to the OpenAPI is checked here without a case of its own. Its path parameters are
 * resolved by name below; a parameter with no resolver fails "every listed operation is probed".
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, MEMBER_TOKEN, PLATFORM_TOKEN,
 * OIDC_ISSUER_BASE for the two issuer routes). The cases create a record fixture (three user
 * collections) and remove it at the end; the type and id probes never write (spec rule 6).
 */
import { readFileSync } from 'node:fs';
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
import { admin, member, needIssuerBase, platform, WAITS, type Client } from '../support/tenancy';
import { createRecord, createRecordFixture, deleteRecordFixture, type RecordFixture } from '../support/records';

interface Operation {
  readonly file: string;
  readonly base: 'api' | 'issuer';
  readonly method: 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';
  readonly path: string;
  readonly operationId: string;
  readonly caller: 'member' | 'admin' | 'platform';
  readonly body: boolean;
  readonly queryParameters: readonly string[];
  readonly success: string | null;
}

const here = dirname(fileURLToPath(import.meta.url));
const OPERATIONS: readonly Operation[] = (
  JSON.parse(readFileSync(join(here, '..', 'conformance', 'operations.json'), 'utf8')) as { operations: Operation[] }
).operations;

/** The operations that are served (an OpenAPI entry may document a `405`-only method). */
const SERVED = OPERATIONS.filter((op) => op.success !== null);

const WRONG_TYPE = 'conformance-wrong-type';

function slugOf(client: Client): string {
  return new URL(client.base).pathname.split('/').filter((s) => s !== '').at(-1) ?? '';
}

function callerOf(op: Operation): Client {
  if (op.caller === 'platform') {
    if (platform === null) throw new Error(WAITS.platform);
    return platform;
  }
  if (op.caller === 'member') return member ?? admin;
  return admin;
}

// ---------------------------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------------------------

async function send(
  request: APIRequestContext,
  client: Client,
  method: string,
  url: string,
  headers: Record<string, string>,
  body?: string,
): Promise<Answer> {
  const response = await request.fetch(url, {
    method,
    headers: { Authorization: `Bearer ${client.token ?? ''}`, ...headers },
    data: body,
    failOnStatusCode: false,
  });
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
}

const fixtures: Fixtures = { records: null, accountIds: [], tokenUrl: null };

/** `{collection}` → the fixture's accounts; `{id}` after it → an account; the rest by their reads. */
async function resolve(request: APIRequestContext, op: Operation): Promise<string | null> {
  const fx = fixtures.records;
  const names = [...op.path.matchAll(/\{([^}]+)\}/g)].map((m) => m[1] ?? '');
  let path = op.path;
  for (const name of names) {
    let value: string | null = null;
    if (name === 'slug') value = slugOf(callerOf(op));
    else if (name === 'collection') value = fx?.accounts.name ?? null;
    else if (name === 'id' && path.includes(fx?.accounts.name ?? '\u0000')) value = fixtures.accountIds[0] ?? null;
    else if (name === 'version') value = '1';
    else if (name === 'name') value = fx?.accounts.name ?? null;
    else if (name === 'type') value = 'collections';
    else if (name === 'userId') value = await firstId(request, callerOf(op), '/api/me', member ?? admin);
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

/** The URL of a resolved path: `/api/…` under the caller's base, `/{slug}/…` under the issuer base. */
function urlOf(op: Operation, path: string): string {
  if (op.base === 'issuer') return `${needIssuerBase()}${path}`;
  return `${callerOf(op).base}${path}`;
}

function contextOf(op: Operation): Context {
  return { slug: op.base === 'api' ? slugOf(callerOf(op)) : null };
}

function admits(op: Operation, family: string): boolean {
  return op.queryParameters.some((p) => familyOf(p) === family);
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

test.describe('P2.40 JSON:API conformance', forSlice('p2/40'), () => {
  test.describe('the checker', () => {
    test('conforming documents pass', () => {
      expect(checkAnswer(ok(good), ctx)).toEqual([]);
      expect(checkAnswer(ok(goodError, 400), ctx)).toEqual([]);
      const list = { jsonapi: { version: '1.1' }, data: [good.data], meta: { page: { number: 1 } }, links: { self: '/acme/api/accounts?page%5Bsize%5D=1', next: null } };
      expect(checkAnswer(ok(list), ctx)).toEqual([]);
      expect(checkAnswer({ status: 204, headers: {}, body: null }, ctx)).toEqual([]);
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
      fixtures.records = await createRecordFixture(request, admin, 'jac');
      const accounts = fixtures.records.accounts.name;
      for (const slug of ['jac-one', 'jac-two']) {
        const created = await createRecord(request, admin, accounts, { name: slug, slug });
        fixtures.accountIds.push(created.id);
      }
      if (OPERATIONS.some((o) => o.method === 'POST' && o.path === '/api/me/tokens')) {
        const owner = member ?? admin;
        const expiresAt = new Date(Date.now() + 86_400_000).toISOString();
        const minted = await send(request, owner, 'POST', `${owner.base}/api/me/tokens`, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify({
          data: { type: 'personal-access-tokens', attributes: { name: `jac-${Date.now()}`, expiresAt } },
        }));
        expect(minted.status, show(minted)).toBe(201);
        fixtures.tokenUrl = minted.headers.location ?? null;
      }
    });

    test.afterAll(async ({ request }) => {
      if (fixtures.tokenUrl !== null) {
        const owner = member ?? admin;
        await send(request, owner, 'DELETE', new URL(fixtures.tokenUrl, owner.base).toString(), { Accept: JSON_API });
      }
      await deleteRecordFixture(request, admin, fixtures.records);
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

    for (const op of SERVED) {
      test(`${op.method} ${op.path} (${op.operationId})`, async ({ request }) => {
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
          expect(answer.status, show(answer)).toBe(Number(op.success));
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
          const answer = await send(request, client, op.method, `${url}${url.includes('?') ? '&' : '?'}foo=1`, { Accept: accept, ...write }, empty);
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
            await send(request, client, op.method, `${url}?${name}=1`, { Accept: JSON_API, ...write }, empty),
            400,
            context,
            { parameter: name },
          );
        }

        // C6: a family the operation does not admit is 400.
        for (const [family, query] of [['include', 'include=x'], ['sort', 'sort=x'], ['page', 'page%5Bsize%5D=1']] as const) {
          if (admits(op, family)) continue;
          const answer = await send(request, client, op.method, `${url}?${query}`, { Accept: JSON_API, ...write }, empty);
          expectRefusal(answer, 400, context);
        }

        // C9: a create of the wrong type is 409 and changes nothing.
        if (op.method === 'POST' && op.success === '201') {
          const body = JSON.stringify({ data: { type: WRONG_TYPE, attributes: {} } });
          expectRefusal(await send(request, client, 'POST', url, { Accept: JSON_API, 'Content-Type': JSON_API }, body), 409, context, undefined, 'TYPE_CONFLICT');
        }

        // C10: an update whose type or id differs from the URL is 409; one without id is 400.
        if (op.method === 'PATCH') {
          const current = await send(request, client, 'GET', url, { Accept: JSON_API });
          const data = (current.body as { data?: { type?: string; id?: string } } | null)?.data;
          expect(typeof data?.type, `GET ${url}: ${show(current)}`).toBe('string');
          const patch = (doc: unknown) => send(request, client, 'PATCH', url, { Accept: JSON_API, 'Content-Type': JSON_API }, JSON.stringify(doc));
          expectRefusal(await patch({ data: { type: WRONG_TYPE, id: data?.id, attributes: {} } }), 409, context, undefined, 'TYPE_CONFLICT');
          expectRefusal(await patch({ data: { type: data?.type, id: 'conformance-other-id', attributes: {} } }), 409, context, undefined, 'ID_CONFLICT');
          expectRefusal(await patch({ data: { type: data?.type, attributes: {} } }), 400, context);
        }

        // C11: a method the path does not list is 405 with Allow.
        const listed = OPERATIONS.filter((o) => o.path === op.path).map((o) => o.method);
        if (!listed.includes('PUT') && op === OPERATIONS.find((o) => o.path === op.path && o.success !== null)) {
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
        const sparse = await send(request, client, 'GET', `${url}?${query}`, { Accept: JSON_API });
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
        const first = `${urlOf(op, path)}?page%5Bsize%5D=1`;
        const page1 = await send(request, client, 'GET', first, { Accept: JSON_API });
        expect(page1.status, show(page1)).toBe(200);
        const links = (page1.body as { links?: Record<string, unknown> }).links ?? {};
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
        data: { type: accounts, id: '00000000-0000-4000-8000-000000000123', attributes: { name: 'jac-four', slug: 'jac-four' } },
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
