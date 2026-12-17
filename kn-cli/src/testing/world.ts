/**
 * A fake of the routes kn-dev spec p5/21's commands call, on `FakePlatform.extra`: collection
 * definitions and the record routes of fake collections (every field type C9 names), `_search`,
 * `flows`, `flow-runs` (steps, a status script for `--wait`), `users`, the audit reads, settings,
 * `admin/tenants` with settings and values, the token routes and the three issuer routes. Every
 * request is in `rt.requests`, so a test asserts "no request". `answers` overrides one route.
 */

import { ISSUER_ROUTES } from '../http/issuer.ts';
import { FakePlatform, type FakeRuntime, fakeRuntime, ISSUER, jsonApi, SLUG, token } from './fakes.ts';
import { browserLogin } from './seed.ts';

export interface FakeField {
  name: string;
  type: string;
  required?: boolean;
  isRelationship?: boolean;
  systemMaintained?: boolean;
  writeOnly?: true;
  classification?: string | null;
  enum?: unknown[];
  reference?: { target: string };
}

export interface FakeCollection {
  name: string;
  displayField: string | null;
  readOnly?: boolean;
  kind?: string;
  fields: FakeField[];
}

export const ACCOUNTS: FakeCollection = {
  name: 'accounts',
  displayField: 'name',
  fields: [
    { name: 'createdAt', type: 'DATETIME', systemMaintained: true },
    { name: 'createdBy', type: 'LOOKUP', systemMaintained: true, isRelationship: true, reference: { target: 'users' } },
    { name: 'updatedAt', type: 'DATETIME', systemMaintained: true },
    { name: 'updatedBy', type: 'LOOKUP', systemMaintained: true, isRelationship: true, reference: { target: 'users' } },
    { name: 'name', type: 'STRING', required: true },
    { name: 'amount', type: 'INTEGER' },
    { name: 'big', type: 'LONG' },
    { name: 'ratio', type: 'DOUBLE' },
    { name: 'price', type: 'MONEY' },
    { name: 'share', type: 'PERCENT' },
    { name: 'done', type: 'BOOLEAN' },
    { name: 'meta', type: 'JSON' },
    { name: 'tags', type: 'ARRAY' },
    { name: 'stage', type: 'PICKLIST', enum: ['new', 'won'] },
    { name: 'owner', type: 'LOOKUP', isRelationship: true, reference: { target: 'users' } },
    { name: 'apiKey', type: 'STRING', writeOnly: true, classification: 'secret' },
    { name: 'code', type: 'AUTONUMBER', systemMaintained: true },
  ],
};

export const LOCKED: FakeCollection = {
  name: 'locked',
  displayField: null,
  readOnly: true,
  kind: 'data',
  fields: [{ name: 'label', type: 'STRING' }],
};

export const PICKLISTS: FakeCollection = {
  name: 'global-picklists',
  displayField: 'name',
  kind: 'config',
  fields: [{ name: 'name', type: 'STRING' }],
};

export interface FakeRecord {
  id: string;
  attributes: Record<string, unknown>;
  relationships: Record<string, unknown>;
  etag: number;
}

function error(status: number, code: string, detail = code): Response {
  return jsonApi({ errors: [{ status: String(status), code, detail }] }, status);
}

function page<T>(items: readonly T[], url: URL, base: string, size: number): { slice: T[]; next: string | null } {
  const number = Number(url.searchParams.get('page[number]') ?? '1');
  const requested = Number(url.searchParams.get('page[size]') ?? String(size));
  const slice = items.slice((number - 1) * requested, number * requested);
  const next = number * requested < items.length ? `${base}?page[number]=${number + 1}&page[size]=${requested}` : null;
  return { slice, next };
}

export class FakeWorld {
  readonly collections = new Map<string, FakeCollection>();
  readonly records = new Map<string, FakeRecord[]>();
  readonly flows: Array<{ id: string; name: string; inputSchema?: Record<string, unknown> }> = [];
  readonly runs = new Map<string, { attributes: Record<string, unknown>; relationships: Record<string, unknown> }>();
  /** Statuses a run's polls answer in turn; the last repeats. */
  statusScript: string[] = [];
  readonly steps: Array<{ stateName: string; status: string }> = [];
  readonly users = [
    { id: 'usr_0TSGDS8uxt4S960m2jATon', email: 'ada@example.com', status: 'ACTIVE' },
    { id: 'usr_0TSGDS8uxt4S960m2jAToo', email: 'bob@example.com', status: 'ACTIVE' },
  ];
  readonly tenants = [
    { id: 'tnt_3iD3xbLBLwqsc5l9oVNwvy', slug: 'beta', name: 'Beta', status: 'ACTIVE', edition: 'free' },
  ];
  readonly quotas = [
    { key: 'quota.records.max', value: 100, category: 'quota', usage: { used: 3 } },
    { key: 'query.page-size.default', value: 50, category: 'query', usage: undefined },
  ];
  readonly tenantValues: Array<{ id: string; key: string; value: unknown }> = [];
  readonly tokens: Array<{ id: string; name: string; token: string; owner: string | null; expiresAt: string }> = [];
  readonly issued: Array<{ route: string; attributes: Record<string, unknown> }> = [];
  /** `METHOD /api/...` (or `POST /auth/<slug>/<route>`) → answer, before the fake's own. */
  readonly answers = new Map<string, (request: Request) => Response | Promise<Response>>();
  /** The next links of list routes, by path; a function of the next page number. */
  readonly nextLinks = new Map<string, (page: number) => string | null>();
  pageSize = 50;
  private seq = 0;

  constructor(collections: FakeCollection[] = [ACCOUNTS, LOCKED, PICKLISTS]) {
    for (const c of collections) {
      this.collections.set(c.name, c);
      this.records.set(c.name, []);
    }
  }

  id(): string {
    this.seq += 1;
    // A wire id (kn-dev spec p10/09 R1): the sequence in base 62, left-padded to 22 characters.
    const alphabet = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz';
    let value = this.seq;
    let body = '';
    while (body.length < 22) {
      body = alphabet[value % 62] + body;
      value = Math.floor(value / 62);
    }
    return `rec_${body}`;
  }

  put(collection: string, attributes: Record<string, unknown>): FakeRecord {
    const record: FakeRecord = { id: this.id(), attributes, relationships: {}, etag: 1 };
    this.records.get(collection)?.push(record);
    return record;
  }

  /** A record as the server serves it: no write-only field. */
  private recordResource(collection: string, r: FakeRecord) {
    const hidden = new Set(
      (this.collections.get(collection)?.fields ?? []).filter((f) => f.writeOnly === true).map((f) => f.name),
    );
    const attributes = Object.fromEntries(Object.entries(r.attributes).filter(([k]) => !hidden.has(k)));
    return { type: collection, id: r.id, attributes, relationships: r.relationships };
  }

  private list(url: URL, path: string, items: readonly unknown[]): Response {
    const linker = this.nextLinks.get(path);
    const number = Number(url.searchParams.get('page[number]') ?? '1');
    const paged = page(items, url, `/${SLUG}${path}`, this.pageSize);
    const next = linker === undefined ? paged.next : paged.next === null ? null : linker(number + 1);
    return jsonApi({ data: paged.slice, links: { next } });
  }

  install(platform: FakePlatform): void {
    platform.extra = async (request) => {
      const url = new URL(request.url);
      const issuerPrefix = new URL(ISSUER).pathname;
      let rest: string;
      if (url.pathname.startsWith(`/${SLUG}/api/`)) rest = url.pathname.slice(SLUG.length + 1);
      else if (ISSUER_ROUTES.some((r) => url.pathname === `${issuerPrefix}/${r}`) && request.method === 'POST')
        rest = url.pathname;
      else return new Response(null, { status: 599 });
      const override = this.answers.get(`${request.method} ${rest}`);
      if (override !== undefined) return override(request);
      if (!platform.authorized(request)) return error(401, 'UNAUTHENTICATED');
      const body =
        request.method === 'GET' || request.method === 'DELETE' ? null : await request.json().catch(() => null);
      const answer = await this.route(request, url, rest, body as { data?: Record<string, unknown> } | null);
      return answer ?? new Response(null, { status: 599 });
    };
  }

  private async route(
    request: Request,
    url: URL,
    rest: string,
    body: { data?: Record<string, unknown> } | null,
  ): Promise<Response | null> {
    const m = request.method;
    const attrs = (body?.data?.attributes ?? {}) as Record<string, unknown>;
    const issuerPrefix = new URL(ISSUER).pathname;
    if (rest.startsWith(`${issuerPrefix}/`)) {
      const route = rest.slice(issuerPrefix.length + 1);
      this.issued.push({ route, attributes: attrs });
      if (route === 'claim-links') {
        return jsonApi(
          {
            data: {
              type: 'claim-links',
              id: this.id(),
              attributes: { ...attrs, url: `${ISSUER}/claim#${token('cl')}`, expiresAt: '2026-12-01T00:00:00Z' },
            },
          },
          201,
        );
      }
      return jsonApi(
        { data: { type: route, id: this.id(), attributes: { state: 'PENDING', expiresAt: '2026-12-01T00:00:00Z' } } },
        202,
      );
    }
    const def = /^\/api\/collection-definitions\/([^/]+)$/.exec(rest);
    if (def !== null && m === 'GET') {
      const c = this.collections.get(decodeURIComponent(def[1] as string));
      if (c === undefined) return error(404, 'NOT_FOUND');
      return jsonApi({
        data: {
          type: 'collection-definitions',
          id: c.name,
          attributes: {
            name: c.name,
            displayField: c.displayField,
            readOnly: c.readOnly === true,
            kind: c.kind ?? 'data',
            fields: c.fields.map((f) => ({
              required: false,
              isRelationship: false,
              systemMaintained: false,
              ...f,
            })),
          },
        },
      });
    }
    if (rest === '/api/_search' && m === 'GET') {
      const text = url.searchParams.get('filter[text]') ?? '';
      const hits = (this.records.get('accounts') ?? [])
        .filter((r) => String(r.attributes.name ?? '').includes(text))
        .map((r) => ({ type: 'accounts', id: r.id, meta: { label: r.attributes.name }, links: { self: '/x' } }));
      return jsonApi({ data: hits, links: {} });
    }
    if (rest === '/api/flows' && m === 'GET') {
      const name = url.searchParams.get('filter[name][eq]');
      return jsonApi({
        data: this.flows.filter((f) => f.name === name).map((f) => ({ type: 'flows', id: f.id, attributes: f })),
      });
    }
    const flow = /^\/api\/flows\/([^/]+)$/.exec(rest);
    if (flow !== null && m === 'GET') {
      const f = this.flows.find((x) => x.id === flow[1]);
      return f === undefined ? error(404, 'NOT_FOUND') : jsonApi({ data: { type: 'flows', id: f.id, attributes: f } });
    }
    if (rest === '/api/flow-runs' && m === 'POST') {
      const id = this.id();
      const run = {
        attributes: { status: 'QUEUED', ...attrs },
        relationships: (body?.data?.relationships ?? {}) as Record<string, unknown>,
      };
      this.runs.set(id, run);
      return jsonApi({ data: { type: 'flow-runs', id, ...run } }, 201);
    }
    if (rest === '/api/flow-runs' && m === 'GET') {
      return this.list(
        url,
        rest,
        [...this.runs].map(([id, r]) => ({ type: 'flow-runs', id, ...r })),
      );
    }
    const steps = /^\/api\/flow-runs\/([^/]+)\/steps$/.exec(rest);
    if (steps !== null && m === 'GET') {
      return this.list(
        url,
        rest,
        this.steps.map((s, i) => ({ type: 'flow-run-steps', id: `step-${i}`, attributes: s })),
      );
    }
    const run = /^\/api\/flow-runs\/([^/]+)$/.exec(rest);
    if (run !== null) {
      const r = this.runs.get(run[1] as string);
      if (r === undefined) return error(404, 'NOT_FOUND');
      if (m === 'GET') {
        if (this.statusScript.length > 0) {
          r.attributes.status = this.statusScript.length > 1 ? this.statusScript.shift() : this.statusScript[0];
          if (r.attributes.status === 'FAILED') r.attributes.error = { error: 'Acc.Boom' };
          if (r.attributes.status === 'SUCCEEDED') r.attributes.output = { ok: 'passed' };
          if (r.attributes.status === 'WAITING') r.attributes.waiting = { kind: 'timer' };
        }
        return jsonApi({ data: { type: 'flow-runs', id: run[1], ...r } });
      }
      if (m === 'PATCH') {
        if (['SUCCEEDED', 'FAILED', 'CANCELLED'].includes(String(r.attributes.status)))
          return error(409, 'FLOW_RUN_FINAL');
        r.attributes.status = 'CANCELLED';
        return jsonApi({ data: { type: 'flow-runs', id: run[1], ...r } });
      }
    }
    if (rest === '/api/users' && m === 'GET') {
      const email = url.searchParams.get('filter[email][eq]');
      return jsonApi({
        data: this.users
          .filter((u) => email === null || u.email === email)
          .map((u) => ({ type: 'users', id: u.id, attributes: u })),
      });
    }
    if (
      (rest === '/api/audit-events' || rest === '/api/admin/audit-events' || rest === '/api/admin/config/audit') &&
      m === 'GET'
    ) {
      const rows = [0, 1, 2, 3, 4].map((i) => ({
        type: 'audit-events',
        id: `ev-${i}`,
        attributes: { category: 'sign-in', eventType: 'tenant.created', occurredAt: `2026-11-0${9 - i}T00:00:00Z` },
      }));
      return this.list(url, rest, rows);
    }
    if (rest === '/api/admin/settings' && m === 'GET') return jsonApi({ data: this.settingRows(url) });
    if (rest === '/api/admin/tenants' && m === 'GET') {
      const slug = url.searchParams.get('filter[slug][eq]');
      return jsonApi({
        data: this.tenants
          .filter((t) => slug === null || t.slug === slug)
          .map((t) => ({ type: 'tenants', id: t.id, attributes: t })),
      });
    }
    if (rest === '/api/admin/tenants' && m === 'POST') {
      const id = this.id();
      return jsonApi({ data: { type: 'tenants', id, attributes: attrs }, meta: { adminUserId: this.id() } }, 201);
    }
    const tenant = /^\/api\/admin\/tenants\/([^/]+)(\/.*)?$/.exec(rest);
    if (tenant !== null) return this.tenantRoute(request, url, tenant[1] as string, tenant[2] ?? '', body);
    if ((rest === '/api/me/tokens' || /^\/api\/admin\/users\/[^/]+\/tokens$/.test(rest)) && m === 'POST') {
      const owner = rest === '/api/me/tokens' ? null : (rest.split('/')[4] as string);
      const minted = {
        id: this.id(),
        name: String(attrs.name),
        token: token('klt'),
        owner,
        expiresAt: String(attrs.expiresAt),
      };
      this.tokens.push(minted);
      return jsonApi(
        { data: { type: 'personal-access-tokens', id: minted.id, attributes: { ...attrs, token: minted.token } } },
        201,
      );
    }
    if (/^\/api\/admin\/users\/[^/]+\/tokens$/.test(rest) && m === 'GET') {
      const owner = rest.split('/')[4];
      return jsonApi({
        data: this.tokens
          .filter((t) => t.owner === owner)
          .map((t) => ({ type: 'personal-access-tokens', id: t.id, attributes: { name: t.name } })),
      });
    }
    if (/^\/api\/admin\/users\/[^/]+\/tokens\/[^/]+$/.test(rest) && m === 'DELETE')
      return new Response(null, { status: 204 });
    return this.recordRoute(request, url, rest, body);
  }

  private settingRows(url: URL) {
    const category = url.searchParams.get('filter[category][eq]');
    return this.quotas
      .filter((q) => category === null || q.category === category)
      .map((q) => {
        const own = this.tenantValues.find((v) => v.key === q.key);
        return {
          type: 'effective-settings',
          id: q.key,
          attributes: {
            key: q.key,
            value: own === undefined ? q.value : own.value,
            source: { scope: own === undefined ? 'platform' : 'tenant' },
            definition: { category: q.category },
          },
          ...(q.usage === undefined ? {} : { meta: { usage: q.usage } }),
          links: { self: `/x/${q.key}` },
        };
      });
  }

  private tenantRoute(
    request: Request,
    url: URL,
    id: string,
    sub: string,
    body: { data?: Record<string, unknown> } | null,
  ): Response {
    const t = this.tenants.find((x) => x.id === id);
    if (t === undefined) return error(404, 'NOT_FOUND');
    const m = request.method;
    const attrs = (body?.data?.attributes ?? {}) as Record<string, unknown>;
    if (sub === '' && m === 'GET') return jsonApi({ data: { type: 'tenants', id, attributes: t } });
    if (sub === '' && m === 'PATCH') {
      Object.assign(t, attrs);
      return jsonApi({ data: { type: 'tenants', id, attributes: t } });
    }
    if (sub === '/settings' && m === 'GET') return jsonApi({ data: this.settingRows(url) });
    const one = /^\/settings\/([^/]+)$/.exec(sub);
    if (one !== null && m === 'GET') {
      const row = this.settingRows(new URL('http://x/')).find((r) => r.id === decodeURIComponent(one[1] as string));
      return row === undefined ? error(404, 'NOT_FOUND') : jsonApi({ data: row });
    }
    if (sub === '/setting-values' && m === 'GET') {
      const key = url.searchParams.get('filter[key]');
      return jsonApi({
        data: this.tenantValues
          .filter((v) => key === null || v.key === key)
          .map((v) => ({
            type: 'setting-values',
            id: v.id,
            attributes: { key: v.key, scope: 'tenant', value: v.value },
          })),
      });
    }
    if (sub === '/setting-values' && m === 'POST') {
      const value = { id: this.id(), key: String(attrs.key), value: attrs.value };
      this.tenantValues.push(value);
      return jsonApi({ data: { type: 'setting-values', id: value.id, attributes: attrs } }, 201);
    }
    const value = /^\/setting-values\/([^/]+)$/.exec(sub);
    if (value !== null) {
      const at = this.tenantValues.findIndex((v) => v.id === value[1]);
      if (at === -1) return error(404, 'NOT_FOUND');
      if (m === 'PATCH') {
        (this.tenantValues[at] as { value: unknown }).value = attrs.value;
        return jsonApi({ data: { type: 'setting-values', id: value[1], attributes: { value: attrs.value } } });
      }
      if (m === 'DELETE') {
        this.tenantValues.splice(at, 1);
        return new Response(null, { status: 204 });
      }
    }
    return error(404, 'NOT_FOUND');
  }

  private recordRoute(
    request: Request,
    url: URL,
    rest: string,
    body: { data?: Record<string, unknown> } | null,
  ): Response | null {
    const match = /^\/api\/([^/]+)(?:\/([^/]+))?$/.exec(rest);
    if (match === null) return null;
    const name = decodeURIComponent(match[1] as string);
    const c = this.collections.get(name);
    if (c === undefined) return null;
    const records = this.records.get(name) ?? [];
    const m = request.method;
    const data = body?.data ?? {};
    const writes = m === 'POST' || m === 'PATCH' || m === 'DELETE';
    if (writes && c.readOnly === true) return error(403, 'READ_ONLY_COLLECTION');
    if (match[2] === undefined) {
      if (m === 'GET')
        return this.list(
          url,
          rest,
          records.map((r) => this.recordResource(name, r)),
        );
      if (m === 'POST') {
        const record = this.put(name, (data.attributes ?? {}) as Record<string, unknown>);
        record.relationships = (data.relationships ?? {}) as Record<string, unknown>;
        return jsonApi({ data: this.recordResource(name, record) }, 201);
      }
      return null;
    }
    const id = decodeURIComponent(match[2]);
    const at = records.findIndex((r) => r.id === id);
    const record = records[at];
    if (record === undefined) return error(404, 'NOT_FOUND');
    if (m === 'GET') return jsonApi({ data: this.recordResource(name, record) });
    if (m === 'PATCH') {
      const ifMatch = request.headers.get('if-match');
      if (ifMatch !== null && ifMatch !== `"${record.etag}"`) return error(409, 'STALE_WRITE');
      Object.assign(record.attributes, data.attributes ?? {});
      Object.assign(record.relationships, data.relationships ?? {});
      record.etag += 1;
      return jsonApi({ data: this.recordResource(name, record) });
    }
    if (m === 'DELETE') {
      records.splice(at, 1);
      return new Response(null, { status: 204 });
    }
    return null;
  }
}

/** A signed-in runtime whose platform serves the world; output and requests cleared. */
export async function world(collections?: FakeCollection[]) {
  const platform = new FakePlatform();
  const fake = new FakeWorld(collections);
  fake.install(platform);
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  clear(rt);
  return { platform, fake, rt };
}

/** A runtime with an environment connection holding `value` (a PAT when it starts with `klt_`). */
export function envWorld(value = token('klt')) {
  const platform = new FakePlatform();
  const fake = new FakeWorld();
  fake.install(platform);
  platform.pats.set('env', { id: 'env-pat', token: value });
  const rt = fakeRuntime({
    handler: platform.handler,
    env: { KN_BASE_URL: `https://kelta.example/${SLUG}`, KN_API_TOKEN: value },
  });
  return { platform, fake, rt, value };
}

export function clear(rt: FakeRuntime): void {
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
}

/** The requests a run sent, as `METHOD path?query` without the tenant prefix. */
export function sent(rt: FakeRuntime): string[] {
  return rt.requests.map((r) => {
    const u = new URL(r.url);
    return `${r.method} ${u.pathname.replace(`/${SLUG}/api/`, '/api/')}${u.search}`;
  });
}

/** The parsed body of the last request to `path`. */
export function bodyOf(rt: FakeRuntime, method: string, path: string): Record<string, unknown> {
  const found = [...rt.requests].reverse().find((r) => r.method === method && new URL(r.url).pathname.endsWith(path));
  if (found === undefined) throw new Error(`no ${method} ${path}`);
  return JSON.parse(found.body) as Record<string, unknown>;
}

/** The JSON error document a failed run printed. */
export function errorOf(rt: FakeRuntime): {
  code?: string;
  status?: string;
  detail?: string;
  meta?: Record<string, unknown>;
} {
  return (
    (JSON.parse(rt.captured.err.trim().split('\n').pop() ?? '{}') as { errors: Array<Record<string, never>> })
      .errors[0] ?? {}
  );
}
