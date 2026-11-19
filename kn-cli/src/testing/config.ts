/**
 * A fake of the config routes (kn-dev spec p5/20): the types list and schemas, the items list with
 * pages and filters, and the plan and apply of the items form. The plan compares each item with
 * the live one by top-level property, as spec p2/31 R12 replaces a whole item; its digest covers
 * the steps, so an apply of other items or deletes, or after another change, is `409 PLAN_STALE`.
 * An approval (kn-dev spec p5/15 C14) is recorded and answered with a fixed expiry.
 */
import { createHash } from 'node:crypto';

import { FakePlatform, fakeRuntime, jsonApi, SLUG } from './fakes.ts';
import { browserLogin } from './seed.ts';

export interface FakeType {
  name: string;
  readOnly?: boolean;
  naturalKey?: string[];
  displayField?: string;
  schema?: Record<string, unknown>;
}

export interface FakeStep {
  action: string;
  type: string;
  key: string;
  destructive: boolean;
  blocked: boolean;
  cascade: Array<{ type: string; key: string }>;
  changes: Array<{ pointer: string; before?: unknown; after?: unknown }>;
}

const PICKLIST_SCHEMA = {
  type: 'object',
  properties: {
    name: { type: 'string' },
    displayName: { type: ['string', 'null'] },
    sortOrder: { type: 'integer' },
    weight: { type: 'number' },
    restricted: { type: 'boolean' },
    colour: { type: 'string', enum: ['red', 'green'] },
    values: { type: 'array' },
    createdAt: { type: 'string', readOnly: true },
    file: { type: 'string' },
    dryRun: { type: 'boolean' },
  },
};

export const DEFAULT_TYPES: FakeType[] = [
  { name: 'global-picklists', naturalKey: ['name'], displayField: 'displayName', schema: PICKLIST_SCHEMA },
  { name: 'field-types', readOnly: true, naturalKey: ['key'], schema: { type: 'object', properties: {} } },
  { name: 'list', naturalKey: ['name'], schema: { type: 'object', properties: { name: { type: 'string' } } } },
];

function keyOf(type: FakeType, content: Record<string, unknown>): string {
  return (type.naturalKey ?? ['name']).map((part) => String(content[part] ?? '')).join('.');
}

/** The digest covers the steps, so a change between plan and apply moves it. */
function digestOf(steps: readonly FakeStep[]): string {
  return createHash('sha256').update(JSON.stringify(steps)).digest('hex');
}

/** When every approval the fake answers expires. */
export const APPROVAL_EXPIRES_AT = '2026-11-19T12:15:00Z';

export class FakeConfig {
  types: FakeType[];
  readonly items = new Map<string, Map<string, Record<string, unknown>>>();
  readonly plans: Array<Record<string, unknown>> = [];
  readonly applies: Array<Record<string, unknown>> = [];
  readonly approvals: Array<Record<string, unknown>> = [];
  /** The digest of each plan answered. */
  readonly digests: string[] = [];
  /** Cascade members a delete of `type/key` takes. */
  readonly cascades = new Map<string, Array<{ type: string; key: string }>>();
  pageSize = 1000;
  nextLink: ((page: number) => string) | null = null;
  blocked = false;
  /** Every update step is destructive (a replace, spec p2/31 R18). */
  destructiveUpdates = false;
  /** A destructive apply answers `403 DESTRUCTIVE_NEEDS_SESSION` (a PAT without an approval). */
  needsSession = false;
  /** Changes made between the plan and the apply. */
  beforeApply: (() => void) | null = null;
  /** Changes made between a read of the items and the plan. */
  afterRead: (() => void) | null = null;

  constructor(types: FakeType[] = DEFAULT_TYPES) {
    this.types = types;
  }

  put(type: string, content: Record<string, unknown>): void {
    const definition = this.types.find((t) => t.name === type);
    if (definition === undefined) throw new Error(`no type ${type}`);
    let items = this.items.get(type);
    if (items === undefined) {
      items = new Map();
      this.items.set(type, items);
    }
    items.set(keyOf(definition, content), content);
  }

  private typeResource(type: FakeType, withSchema: boolean) {
    return {
      type: 'config-types',
      id: type.name,
      attributes: {
        name: type.name,
        displayName: type.name,
        package: 'core',
        readOnly: type.readOnly === true,
        naturalKey: type.naturalKey ?? ['name'],
        naturalKeySeparator: '.',
        displayField: type.displayField ?? null,
        ...(withSchema ? { schema: type.schema ?? { type: 'object' } } : {}),
      },
    };
  }

  plan(attributes: Record<string, unknown>): { digest: string; steps: FakeStep[]; touchesAdministrators: boolean } {
    const steps: FakeStep[] = [];
    const entries = (attributes.items ?? []) as Array<{ configType: string; content: Record<string, unknown> }>;
    for (const { configType, content } of entries) {
      const type = this.types.find((t) => t.name === configType);
      if (type === undefined) continue;
      const key = keyOf(type, content);
      const live = this.items.get(configType)?.get(key);
      if (live === undefined) {
        steps.push({
          action: 'create',
          type: configType,
          key,
          destructive: false,
          blocked: this.blocked,
          cascade: [],
          changes: [{ pointer: '', after: content }],
        });
        continue;
      }
      const names = [...new Set([...Object.keys(live), ...Object.keys(content)])].sort();
      const changes = names
        .filter((name) => JSON.stringify(live[name]) !== JSON.stringify(content[name]))
        .map((name) => ({
          pointer: `/${name}`,
          ...(name in live ? { before: live[name] } : {}),
          ...(name in content ? { after: content[name] } : {}),
        }));
      if (changes.length > 0) {
        steps.push({
          action: 'update',
          type: configType,
          key,
          destructive: this.destructiveUpdates,
          blocked: this.blocked,
          cascade: [],
          changes,
        });
      }
    }
    for (const { type, key } of (attributes.deletes ?? []) as Array<{ type: string; key: string }>) {
      steps.push({
        action: 'delete',
        type,
        key,
        destructive: true,
        blocked: this.blocked,
        cascade: this.cascades.get(`${type}/${key}`) ?? [],
        changes: [],
      });
    }
    return { digest: digestOf(steps), steps, touchesAdministrators: false };
  }

  install(platform: FakePlatform): void {
    platform.extra = async (request) => {
      const url = new URL(request.url);
      const rest = url.pathname.startsWith(`/${SLUG}/api/admin/config/`)
        ? url.pathname.slice(`/${SLUG}/api/admin/config`.length)
        : null;
      if (rest === null) return new Response(null, { status: 599 });
      if (rest === '/types' && request.method === 'GET') {
        return jsonApi({ data: this.types.map((t) => this.typeResource(t, false)) });
      }
      const one = /^\/types\/([^/]+)$/.exec(rest);
      if (one !== null && request.method === 'GET') {
        const type = this.types.find((t) => t.name === decodeURIComponent(one[1] as string));
        if (type === undefined) return jsonApi({ errors: [{ status: '404', code: 'NOT_FOUND' }] }, 404);
        return jsonApi({ data: this.typeResource(type, true) });
      }
      const list = /^\/types\/([^/]+)\/items$/.exec(rest);
      if (list !== null && request.method === 'GET') return this.list(decodeURIComponent(list[1] as string), url);
      if (rest === '/plans' && request.method === 'POST') {
        const attributes = (JSON.parse(await request.text()) as { data: { attributes: Record<string, unknown> } }).data
          .attributes;
        this.plans.push(attributes);
        this.afterRead?.();
        const plan = this.plan(attributes);
        this.digests.push(plan.digest);
        return jsonApi({
          data: {
            type: 'config-plans',
            id: plan.digest,
            attributes: {
              ...plan,
              empty: plan.steps.length === 0,
              destructive: plan.steps.some((s) => s.destructive),
              blocked: plan.steps.some((s) => s.blocked),
            },
          },
        });
      }
      if (rest === '/applies' && request.method === 'POST') {
        const attributes = (JSON.parse(await request.text()) as { data: { attributes: Record<string, unknown> } }).data
          .attributes;
        this.applies.push(attributes);
        this.beforeApply?.();
        const plan = this.plan(attributes);
        if (plan.digest !== attributes.planDigest) {
          return jsonApi({ errors: [{ status: '409', code: 'PLAN_STALE', detail: 'the plan moved' }] }, 409);
        }
        if (this.needsSession && plan.steps.some((s) => s.destructive)) {
          return jsonApi(
            { errors: [{ status: '403', code: 'DESTRUCTIVE_NEEDS_SESSION', detail: 'a PAT needs an approval' }] },
            403,
          );
        }
        if (plan.steps.length === 0) return jsonApi({ data: null, meta: { outcome: 'no-changes' } });
        for (const entry of (attributes.items ?? []) as Array<{
          configType: string;
          content: Record<string, unknown>;
        }>) {
          this.put(entry.configType, entry.content);
        }
        for (const { type, key } of (attributes.deletes ?? []) as Array<{ type: string; key: string }>) {
          this.items.get(type)?.delete(key);
        }
        return jsonApi(
          {
            data: {
              type: 'config-applies',
              id: 'apply-1',
              attributes: { outcome: 'applied', planDigest: plan.digest },
            },
          },
          201,
        );
      }
      if (rest === '/approvals' && request.method === 'POST') {
        const attributes = (JSON.parse(await request.text()) as { data: { attributes: Record<string, unknown> } }).data
          .attributes;
        this.approvals.push(attributes);
        return jsonApi(
          {
            data: {
              type: 'config-approvals',
              id: 'approval-1',
              attributes: { planDigest: attributes.planDigest, expiresAt: APPROVAL_EXPIRES_AT },
            },
          },
          201,
        );
      }
      return new Response(null, { status: 599 });
    };
  }

  private list(name: string, url: URL): Response {
    const type = this.types.find((t) => t.name === name);
    if (type === undefined) return jsonApi({ errors: [{ status: '404', code: 'NOT_FOUND' }] }, 404);
    const key = url.searchParams.get('filter[key]');
    const provenance = url.searchParams.get('filter[provenance]');
    const all = [...(this.items.get(name) ?? new Map()).entries()]
      .filter(([k]) => key === null || k === key)
      .filter(() => provenance === null || provenance === 'tenant')
      .sort(([a], [b]) => (a < b ? -1 : 1));
    const number = Number(url.searchParams.get('page[number]') ?? '1');
    const page = all.slice((number - 1) * this.pageSize, number * this.pageSize);
    const pages = Math.max(1, Math.ceil(all.length / this.pageSize));
    const next =
      number < pages
        ? (this.nextLink?.(number + 1) ??
          `/${SLUG}/api/admin/config/types/${name}/items?page[number]=${number + 1}&page[size]=${this.pageSize}`)
        : null;
    return jsonApi({
      data: page.map(([k, content]) => ({
        type: 'config-items',
        id: `${name}/${k}`,
        attributes: {
          configType: name,
          key: k,
          provenance: 'tenant',
          modified: false,
          personal: false,
          inTree: true,
          deleted: false,
          content,
        },
      })),
      links: { next },
    });
  }
}

/** A signed-in runtime whose platform serves `config`; output and requests cleared. */
export async function configWorld(types?: FakeType[]) {
  const platform = new FakePlatform();
  const config = new FakeConfig(types);
  config.install(platform);
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  return { platform, config, rt };
}

/** The config requests a run sent, as `METHOD path`. */
export function configRequests(rt: { requests: Array<{ method: string; url: string }> }): string[] {
  return rt.requests
    .map((r) => ({ method: r.method, url: new URL(r.url) }))
    .filter((r) => r.url.pathname.includes('/api/admin/config/'))
    .map((r) => `${r.method} ${r.url.pathname.replace(`/${SLUG}`, '')}`);
}
