import { waitForOwnedDefinition } from '../../support/owned-definition';
/**
 * P2.08 — one builder per writable config type (kn-dev spec p2/08 → Adding a config type, step
 * 4). A builder prepares what a valid create of its type needs (the items it references) and
 * returns a fresh valid body each time. A slice that makes a type writable adds its builder here;
 * `config-types.spec.ts › every writable config type has a builder` fails until it does.
 *
 * Bodies are flat: a by-id reference holds the target's UUID, and the validator cases send it as
 * a relationship (spec p2/40 D6), as the type's schema says (`x-kn-ref` with `by: "id"`).
 */
import { createHash } from 'node:crypto';
import { at, formPdf } from '../../automation/support/forms';
import { registerGeneratedSecret } from '../../support/credential-results';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';
import { withCollectionPrefix } from '../../support/wire';
import { expect, type APIRequestContext } from '@playwright/test';
import { call, resourceOf, resourcesOf, show, uniqueName } from './api';

export interface Prepared {
  /** A valid `attributes` object for `POST /api/<type>`; a new natural key on every call. */
  body(): Record<string, unknown>;
  /** Deletes what `prepare` made and every item of the type this run created through it. */
  cleanup(): Promise<void>;
}

export interface Builder {
  /** null when the stack offers nothing to build on (the case then skips, saying why). */
  prepare(request: APIRequestContext): Promise<Prepared | null>;
}

const THEME_LIGHT = {
  bg: '#ffffff', surface: '#ffffff', muted: '#f1f1f1', accent: '#ececec', fg: '#111111', 'muted-fg': '#444444', border: '#777777',
  'input-border': '#777777', primary: '#1a4d8f', 'primary-hover': '#163f75', 'primary-fg': '#ffffff', danger: '#a11212',
  'danger-fg': '#ffffff', success: '#1b6e2c', warning: '#7a4b00', ring: '#1a4d8f',
};
const THEME_DARK = {
  bg: '#111111', surface: '#1b1b1b', muted: '#262626', accent: '#2c2c2c', fg: '#f5f5f5', 'muted-fg': '#c4c4c4', border: '#8a8a8a',
  'input-border': '#8a8a8a', primary: '#9cc3f5', 'primary-hover': '#b6d3f8', 'primary-fg': '#111111', danger: '#f5a3a3',
  'danger-fg': '#111111', success: '#9bdcaa', warning: '#f2c777', ring: '#9cc3f5',
};

const ownedCollections = new WeakMap<APIRequestContext, Map<string, { id: string; name: string; fields: Record<string, string> }>>();

/** POST /api/collections with a new user collection; returns its id. */
export async function createCollection(request: APIRequestContext, name = uniqueName()): Promise<string> {
  const created = await withCollectionPrefix(name, (idPrefix) => call(request, 'POST', '/api/collections', {
    data: { type: 'collections', attributes: { name, displayName: `Acc ${name}`, idPrefix } },
  }));
  expect(created.status, `create collection ${name}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  const owned = { id, name, fields: {} };
  if (!ownedCollections.has(request)) ownedCollections.set(request, new Map());
  ownedCollections.get(request)!.set(id, owned);
  await waitForOwnedDefinition((path, timeout) => call(request, 'GET', path, undefined, undefined, timeout), owned);
  return id;
}

/** POST /api/fields on `collectionId`; returns its id. */
export async function createField(
  request: APIRequestContext,
  collectionId: string,
  attributes: Record<string, unknown>,
  relationships?: Record<string, unknown>,
): Promise<string> {
  const owned = ownedCollections.get(request)?.get(collectionId);
  if (!owned) throw new Error('createField requires a collection owned by this fixture');
  // `type` is the attribute `fieldType` and `collectionId` a relationship (spec p2/40 D6, A4).
  const { type: fieldType, ...rest } = attributes;
  const data: Record<string, unknown> = {
    type: 'fields',
    attributes: { displayName: String(attributes.name), ...rest, ...(fieldType === undefined ? {} : { fieldType }) },
    relationships: { collectionId: { data: { type: 'collections', id: collectionId } }, ...relationships },
  };
  const created = await call(request, 'POST', '/api/fields', { data });
  expect(created.status, `create field ${String(attributes.name)}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  owned.fields[String(attributes.name)] = id;
  await waitForOwnedDefinition((path, timeout) => call(request, 'GET', path, undefined, undefined, timeout), owned, owned.fields);
  return id;
}

/** Deletes a collection, confirmed; any status is accepted (cleanup). */
export async function dropCollection(request: APIRequestContext, id: string): Promise<void> {
  await call(request, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
}

/**
 * Two user collections that reference each other the ways the graph cases need (spec p2/08 →
 * The `metadata-contract/` suite): `a` has a field `title` that is its display field (an optional
 * edge inside a cycle: deferred), and `b` has a LOOKUP field `ref` to `a` (a restrict edge).
 */
export interface LinkedPair {
  readonly a: { readonly id: string; readonly name: string; readonly titleId: string };
  readonly b: { readonly id: string; readonly name: string; readonly refId: string };
}

export async function createLinkedPair(request: APIRequestContext): Promise<LinkedPair> {
  const aName = uniqueName();
  const aId = await createCollection(request, aName);
  const titleId = await createField(request, aId, { name: 'title', type: 'STRING' });
  const display = await call(request, 'PATCH', `/api/collections/${aId}`, {
    data: { type: 'collections', id: aId, attributes: {}, relationships: { displayFieldId: { data: { type: 'fields', id: titleId } } } },
  });
  expect(display.status, `set the display field of ${aName}: ${show(display)}`).toBe(200);
  const bName = uniqueName();
  const bId = await createCollection(request, bName);
  const refId = await createField(
    request,
    bId,
    { name: 'ref', type: 'LOOKUP' },
    { referenceCollectionId: { data: { type: 'collections', id: aId } } },
  );
  return { a: { id: aId, name: aName, titleId }, b: { id: bId, name: bName, refId } };
}

/** Deletes a pair, the referencing collection first. */
export async function dropLinkedPair(request: APIRequestContext, pair: LinkedPair): Promise<void> {
  await dropCollection(request, pair.b.id);
  await dropCollection(request, pair.a.id);
}

/** Deletes every `acc_p208_` user collection this run's builders made, newest first. */
async function dropCollectionsNamed(request: APIRequestContext, prefix: string): Promise<void> {
  const list = await call(request, 'GET', `/api/collections?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
  if (list.status !== 200) return;
  for (const r of resourcesOf(list).reverse()) await dropCollection(request, r.id);
}

/** Deletes every item of `type` whose `attribute` starts with `prefix`; each delete must succeed. */
async function dropNamed(request: APIRequestContext, type: string, attribute: string, prefix: string): Promise<void> {
  const made = await call(request, 'GET', `/api/${type}?filter[${attribute}][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
  expect(made.status, show(made)).toBe(200);
  for (const row of resourcesOf(made)) {
    const dropped = await call(request, 'DELETE', `/api/${type}/${row.id}`);
    expect(dropped.status, show(dropped)).toBe(204);
  }
}

/** Currencies are permanent catalog entries; the fixture deactivates its own code. */
export async function deactivateCurrency(request: APIRequestContext, id: string): Promise<void> {
  const changed = await call(request, 'PATCH', `/api/currencies/${id}`, {
    data: { type: 'currencies', id, attributes: { active: false } },
  });
  expect(changed.status, show(changed)).toBe(200);
  expect(resourceOf(changed).attributes.active).toBe(false);
}

/** A 1 by 1 RGBA PNG (kn-dev spec p6/12 C9's sniff reads its IHDR). */
const PNG_1X1 =
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';

const fieldName = (): string => `f_${Math.random().toString(36).slice(2, 10)}`;

/**
 * Tenant-scope setting definitions with a simple schema and a valid value (kn-core's
 * `platform/setting-definitions.json`). The builder takes the first one the tenant has no value
 * for, so it never changes a value someone set.
 */
const SETTING_CANDIDATES: readonly [string, unknown][] = [
  ['users.locale.default', 'en_US'],
  ['users.timezone.default', 'UTC'],
  ['query.page-size.default', 50],
];

/** POST /api/profiles with a new custom profile; returns its id (spec p2/04). */
async function createProfile(request: APIRequestContext, name = uniqueName('Acc p204 profile')): Promise<string> {
  const created = await call(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } });
  expect(created.status, `create profile ${name}: ${show(created)}`).toBe(201);
  return resourceOf(created).id;
}

/** Deletes a profile and, with it, its grants; any status is accepted (cleanup). */
async function dropProfile(request: APIRequestContext, id: string): Promise<void> {
  await call(request, 'DELETE', `/api/profiles/${id}`);
}

const OIDC_CLIENT_ID = 'kelta-acceptance';

/**
 * Spec p5/06: an inactive `oidc-client` credential with no secret, bound to a new issuer under the
 * reserved `.invalid` TLD (RFC 2606), which no resolver answers and no egress list holds.
 */
async function createOidcFixture(request: APIRequestContext): Promise<{ issuer: string; credential: string; cleanup(): Promise<void> }> {
  const credential = uniqueName('acc-p506-credential').replaceAll('_', '-').toLowerCase();
  const issuer = `https://${credential}.invalid/realms/acceptance`;
  const created = await call(request, 'POST', '/api/credentials', {
    data: { type: 'credentials', attributes: { name: credential, displayName: 'Acceptance OIDC client', credentialType: 'oidc-client',
      active: false, properties: { issuer, clientId: OIDC_CLIENT_ID } } },
  });
  expect(created.status, `create credential ${credential}: ${show(created)}`).toBe(201);
  const id = resourceOf(created).id;
  return {
    issuer,
    credential,
    async cleanup() {
      const dropped = await call(request, 'DELETE', `/api/credentials/${id}`);
      expect(dropped.status, show(dropped)).toBe(204);
    },
  };
}

/** Fresh lower-case natural keys for config types with simple independent definitions. */
function namedPrepared(
  request: APIRequestContext,
  type: string,
  attribute: string,
  prefix: string,
  attributes: Record<string, unknown>,
  cleanup?: () => Promise<void>,
): Prepared {
  let next = 0;
  return {
    body: () => ({ ...structuredClone(attributes), [attribute]: `${prefix}-${next++}` }),
    async cleanup() {
      await dropNamed(request, type, attribute, prefix);
      await cleanup?.();
    },
  };
}

const dashedName = (prefix: string): string => uniqueName(prefix).replaceAll('_', '-');

async function requireAnalyticsDisabled(request: APIRequestContext): Promise<void> {
  const base = process.env.PLATFORM_BASE_URL?.replace(/\/+$/, '');
  const token = process.env.PLATFORM_TOKEN;
  if (!base || !token) throw new Error('analytics schema fixture needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
  const answer = await request.get(`${base}/api/admin/settings/analytics.enabled`, {
    headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.api+json' },
    failOnStatusCode: false,
  });
  expect(answer.status(), 'read the effective platform analytics setting').toBe(200);
  const body = await answer.json();
  expect(body.data.attributes.value, 'analytics publication is disabled on the disposable stack').toBe(false);
}

export const builders: Readonly<Record<string, Builder>> = {
  'analytics-schemas': {
    async prepare(request) {
      await requireAnalyticsDisabled(request);
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      await createField(request, collectionId, { name: 'title', type: 'STRING' });
      const prefix = uniqueName('p208_analytics');
      let next = 0;
      return {
        body: () => ({ name: `${prefix}_${next++}`, version: 1, displayName: 'Acceptance declaration',
          views: [{ name: 'rows', collection, description: 'Rows', columns: [{ field: 'title', description: 'Title' }] }], policy: {} }),
        async cleanup() {
          await dropNamed(request, 'analytics-schemas', 'name', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  'channel-providers': {
    async prepare(request) {
      return namedPrepared(request, 'channel-providers', 'name', dashedName('p208-channel'),
        { channel: 'in-app', kind: 'native', native: 'inbox', enabled: false });
    },
  },
  connectors: {
    async prepare(request) {
      const api = await builders.apis.prepare(request);
      if (api === null) throw new Error('connector fixture needs an API definition');
      const body = api.body();
      const made = await call(request, 'POST', '/api/apis', { data: { type: 'apis', attributes: body } });
      expect(made.status, show(made)).toBe(201);
      return namedPrepared(request, 'connectors', 'name', dashedName('p208-connector'),
        { displayName: 'Acceptance API connector', kind: 'api', api: body.name, enabled: false }, () => api.cleanup());
    },
  },
  currencies: {
    async prepare(request) {
      // A currency code is permanent (p10/03 R11); create only unused synthetic codes.
      const existing = await call(request, 'GET', '/api/currencies?filter[code][starts]=XQ&page[size]=200');
      expect(existing.status, show(existing)).toBe(200);
      const taken = new Set(resourcesOf(existing).map(row => String(row.attributes.code)));
      const available = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'].map(letter => `XQ${letter}`).filter(code => !taken.has(code));
      const attempted = new Set<string>();
      return {
        body() {
          const code = available.shift();
          if (code === undefined) throw new Error('fixture currency code range exhausted');
          attempted.add(code);
          return { code, name: 'Acceptance currency', exponent: 2, active: true };
        },
        async cleanup() {
          const rows = await call(request, 'GET', '/api/currencies?filter[code][starts]=XQ&page[size]=200');
          expect(rows.status, show(rows)).toBe(200);
          for (const row of resourcesOf(rows).filter(row => attempted.has(String(row.attributes.code)) && row.attributes.active === true)) {
            await deactivateCurrency(request, row.id);
          }
        },
      };
    },
  },
  'decision-tables': {
    async prepare(request) {
      return namedPrepared(request, 'decision-tables', 'name', dashedName('p208-decision'), {
        inputs: [{ name: 'amount', type: 'NUMBER', required: true }], outputs: [{ name: 'level', type: 'NUMBER' }],
        rows: [{ when: 'true', then: { level: 1 } }],
      });
    },
  },
  'erasure-reasons': {
    async prepare(request) {
      return namedPrepared(request, 'erasure-reasons', 'key', dashedName('p208-reason'), { displayName: 'Acceptance reason' });
    },
  },
  'erasure-rules': {
    async prepare(request) {
      const pair = await createLinkedPair(request);
      const fields = ['ref'];
      for (let i = 0; i < 12; i++) {
        const name = `subject_${i}`;
        await createField(request, pair.b.id, { name, type: 'LOOKUP' },
          { referenceCollectionId: { data: { type: 'collections', id: pair.a.id } } });
        fields.push(name);
      }
      return {
        body() {
          const field = fields.shift();
          if (field === undefined) throw new Error('fixture erasure rule fields exhausted');
          return { collectionId: pair.b.id, referenceField: field, action: 'include' };
        },
        async cleanup() {
          const rows = await call(request, 'GET', `/api/erasure-rules?filter[collectionId][eq]=${pair.b.id}`);
          expect(rows.status, show(rows)).toBe(200);
          for (const row of resourcesOf(rows)) {
            const removed = await call(request, 'DELETE', `/api/erasure-rules/${row.id}`);
            expect(removed.status, show(removed)).toBe(204);
          }
          await dropLinkedPair(request, pair);
        },
      };
    },
  },
  lifecycles: {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      await createField(request, collectionId, { name: 'stage', type: 'PICKLIST',
        picklist: { values: [{ value: 'draft' }, { value: 'sent' }], restricted: true } });
      return namedPrepared(request, 'lifecycles', 'name', dashedName('p208-lifecycle'), {
        collection, field: 'stage', initialState: 'draft', states: [{ name: 'draft' }, { name: 'sent', final: true }],
        transitions: [{ name: 'send', from: ['draft'], to: 'sent' }],
      }, () => dropCollection(request, collectionId));
    },
  },
  'llm-models': {
    async prepare(request) {
      const prefix = dashedName('p208-model');
      const host = `${prefix}.example.com`;
      const origin = `https://${host}`;
      const approved = await call(request, 'POST', '/api/egress-hosts', {
        data: { type: 'egress-hosts', attributes: { host, description: 'Acceptance fixture host' } },
      });
      expect(approved.status, show(approved)).toBe(201);
      const credential = `${prefix}-credential`;
      const secret = `${prefix}-synthetic-token`;
      registerGeneratedSecret(secret);
      const made = await call(request, 'POST', '/api/credentials', { data: { type: 'credentials', attributes: {
        name: credential, credentialType: 'bearer-token', properties: { baseUrl: origin }, secret: { token: secret },
      } } });
      expect(made.status, 'create synthetic model credential').toBe(201);
      expect(made.text.includes(secret), 'credential is not returned').toBe(false);
      return namedPrepared(request, 'llm-models', 'name', prefix,
        { displayName: 'Acceptance model', protocol: 'chat-completions', baseUrl: origin, model: 'fixture', credential, active: false },
        async () => {
          const deleted = await call(request, 'DELETE', `/api/credentials/${resourceOf(made).id}`);
          expect(deleted.status, show(deleted)).toBe(204);
          const removed = await call(request, 'DELETE', `/api/egress-hosts/${resourceOf(approved).id}`);
          expect(removed.status, show(removed)).toBe(204);
        });
    },
  },
  'llm-prompts': {
    async prepare(request) {
      return namedPrepared(request, 'llm-prompts', 'name', dashedName('p208-prompt'), { version: 1, user: 'Fixture prompt', status: 'DRAFT' });
    },
  },
  'llm-recordings': {
    async prepare(request) {
      const hashes: string[] = [];
      return {
        body() {
          const hash = createHash('sha256').update(uniqueName('p208_recording')).digest('hex');
          hashes.push(hash);
          return { requestHash: hash, protocol: 'messages', providerModel: 'fixture', response: '{"answer":"imported"}', source: 'IMPORTED' };
        },
        async cleanup() {
          for (const hash of hashes) await dropNamed(request, 'llm-recordings', 'requestHash', hash);
        },
      };
    },
  },
  'notification-categories': {
    async prepare(request) {
      return namedPrepared(request, 'notification-categories', 'key', dashedName('p208-category'),
        { displayName: 'Acceptance category', mandatory: false, urgent: false });
    },
  },
  'reach-relations': {
    async prepare(request) {
      const subject = uniqueName();
      const collection = uniqueName();
      const subjectId = await createCollection(request, subject);
      const collectionId = await createCollection(request, collection);
      const users = await call(request, 'GET', '/api/collections?filter[name][eq]=users');
      expect(users.status, show(users)).toBe(200);
      const userCollection = resourcesOf(users)[0];
      expect(userCollection, 'users collection').toBeDefined();
      await createField(request, collectionId, { name: 'who', type: 'LOOKUP' },
        { referenceCollectionId: { data: { type: 'collections', id: userCollection.id } } });
      await createField(request, collectionId, { name: 'subject', type: 'LOOKUP' },
        { referenceCollectionId: { data: { type: 'collections', id: subjectId } } });
      const scoped = await call(request, 'PATCH', `/api/collections/${collectionId}`, { data: {
        type: 'collections', id: collectionId, attributes: { treeScope: 'tenant' },
      } });
      expect(scoped.status, show(scoped)).toBe(200);
      return namedPrepared(request, 'reach-relations', 'name', dashedName('p208-reach'),
        { collection, userField: 'who', subjectField: 'subject' }, async () => {
          await dropCollection(request, collectionId);
          await dropCollection(request, subjectId);
        });
    },
  },
  'retention-policies': {
    async prepare(request) {
      const collectionId = await createCollection(request);
      await createField(request, collectionId, { name: 'closedOn', type: 'DATE' });
      return namedPrepared(request, 'retention-policies', 'name', dashedName('p208-retention'),
        { collectionId, basisField: 'closedOn', retainDays: 365, action: 'anonymize', active: false },
        () => dropCollection(request, collectionId));
    },
  },
  'seal-rules': {
    async prepare(request) {
      const collectionId = await createCollection(request);
      return namedPrepared(request, 'seal-rules', 'name', dashedName('p208-seal'),
        { collectionId, condition: 'false', errorMessage: 'Fixture', operations: ['update'] },
        () => dropCollection(request, collectionId));
    },
  },
  'snapshot-specs': {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      return namedPrepared(request, 'snapshot-specs', 'name', dashedName('p208-snapshot'), {
        params: [{ name: 'invoice', type: 'uuid', required: true }], records: [{ collection, id: { param: 'invoice' } }],
      }, () => dropCollection(request, collectionId));
    },
  },
  'ui-record-actions': {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      await createField(request, collectionId, { name: 'status', type: 'STRING' });
      return namedPrepared(request, 'ui-record-actions', 'name', `tenant.${dashedName('p208-action')}`, {
        collection, label: 'Acceptance record action', kind: 'update', config: { set: { status: 'covered' } }, active: false,
      }, () => dropCollection(request, collectionId));
    },
  },
  'ui-view-templates': {
    async prepare(request) {
      return namedPrepared(request, 'ui-view-templates', 'name', `tenant.${dashedName('p208-template')}`, {
        label: 'Acceptance view template', kind: 'view', definition: {
          schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [{ kind: 'component', id: 'records',
            type: 'kn.record-list', componentVersion: '1.7.0', props: { collection: { $fill: 'collection' } }, slots: {}, events: {} }],
        },
      });
    },
  },

  // P2/15 and P2/07 add writable tenant CONFIG collections. Exercise their actual
  // ordinary record contracts in the generic P2/08 validator/graph jobs too.
  'global-picklists': {
    async prepare(request) {
      const prefix = uniqueName('acc_p208_picklist');
      let n = 0;
      return {
        body: () => ({ name: `${prefix}_${n++}`, displayName: 'Acceptance picklist', restricted: true,
          values: [{ value: 'open', label: 'Open', active: true }] }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/global-picklists?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/global-picklists/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  // Kn-dev spec p9/01: a node type that sits directly under the root. Its natural key is a
  // lower-case name of letters, digits and hyphens.
  'org-node-types': {
    async prepare(request) {
      const prefix = uniqueName('acc-p901-type').toLowerCase().replaceAll('_', '-');
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance node type', allowedParents: ['root'] }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/org-node-types?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/org-node-types/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  // Kn-dev spec p9/11 R1: a cap on child nodes of one type. The quota names a node type
  // (`onDelete: restrict`), so the quota goes before the type.
  'node-quotas': {
    async prepare(request) {
      const typePrefix = uniqueName('acc-p911-type').toLowerCase().replaceAll('_', '-');
      const type = await call(request, 'POST', '/api/org-node-types', {
        data: { type: 'org-node-types', attributes: { name: typePrefix, displayName: 'Acceptance node type', allowedParents: ['root'] } },
      });
      expect(type.status, show(type)).toBe(201);
      const prefix = uniqueName('acc-p911-quota').toLowerCase().replaceAll('_', '-').slice(0, 50);
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, label: 'Acceptance node quota', meter: 'nodes',
          nodeTypes: [typePrefix], entitlement: 'acc.nodes', default: 5, active: false }),
        async cleanup() {
          await dropNamed(request, 'node-quotas', 'name', prefix);
          await dropNamed(request, 'org-node-types', 'name', typePrefix);
        },
      };
    },
  },
  // Kn-dev spec p9/12: a template of a new node of one type. It names its node type.
  'org-node-templates': {
    async prepare(request) {
      const typePrefix = uniqueName('acc-p912-type').toLowerCase().replaceAll('_', '-');
      const type = await call(request, 'POST', '/api/org-node-types', {
        data: { type: 'org-node-types', attributes: { name: typePrefix, displayName: 'Acceptance node type', allowedParents: ['root'] } },
      });
      expect(type.status, show(type)).toBe(201);
      const prefix = uniqueName('acc-p912-template').toLowerCase().replaceAll('_', '-').slice(0, 50);
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance node template', nodeType: typePrefix }),
        async cleanup() {
          await dropNamed(request, 'org-node-templates', 'name', prefix);
          await dropNamed(request, 'org-node-types', 'name', typePrefix);
        },
      };
    },
  },
  'ui-menus': {
    async prepare(request) {
      const prefix = uniqueName('acc-p222').toLowerCase().replaceAll('_', '-');
      let n = 0;
      return {
        // This case verifies metadata writes, not navigation. Keep the temporary app menu hidden
        // so an interrupted cleanup cannot replace the normal menu in a later gate suite.
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance menu', enabled: false,
          items: [{ key: 'home', route: 'core.app.home' }] }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/ui-menus?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/ui-menus/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  'ui-routes': {
    async prepare(request) {
      const prefix = uniqueName('acc-p233').toLowerCase().replaceAll('_', '-');
      let n = 0;
      return {
        body: () => {
          const key = `${prefix}-${n++}`;
          return { name: `tenant.${key}`, path: `/${key}`, area: 'app', chrome: 'app', title: 'Acceptance route',
            target: { kind: 'external', url: 'https://example.com/' } };
        },
        async cleanup() {
          const made = await call(request, 'GET', `/api/ui-routes?filter[name][starts]=${encodeURIComponent(`tenant.${prefix}`)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/ui-routes/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  'ui-themes': {
    async prepare(request) {
      const prefix = uniqueName('acc-p223').toLowerCase().replaceAll('_', '-');
      let n = 0;
      return {
        // Near-black on near-white and the reverse: every contrast pair passes (spec p2/23).
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance theme',
          tokens: { light: THEME_LIGHT, dark: THEME_DARK } }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/ui-themes?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/ui-themes/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  'message-templates': {
    async prepare(request) {
      const prefix = uniqueName('acc_p208_template');
      let n = 0;
      return {
        body: () => ({ key: `${prefix}_${n++}`, locale: 'en', name: 'Acceptance template',
          subject: 'Acceptance message', html: '<p>Acceptance message</p>',
          variables: { type: 'object', properties: {} } }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/message-templates?filter[key][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          expect(made.status, show(made)).toBe(200);
          for (const row of resourcesOf(made)) {
            const dropped = await call(request, 'DELETE', `/api/message-templates/${row.id}`);
            expect(dropped.status, show(dropped)).toBe(204);
          }
        },
      };
    },
  },
  collections: {
    async prepare(request) {
      const prefix = uniqueName('acc_p208_c');
      // P10/09 R7–R11: every create needs an available immutable ID prefix. Each validator
      // body is either refused or immediately removed, so this preparation can reuse its choice.
      const prefixes = await packagePrefixes(request, undefined, (r, _client, method, path) => call(r, method, path), [prefix]);
      const idPrefix = packagePrefix(prefixes, prefix);
      let n = 0;
      return {
        body: () => ({ name: `${prefix}_${n++}`, displayName: 'Acc p208', idPrefix }),
        cleanup: () => dropCollectionsNamed(request, prefix),
      };
    },
  },
  // Spec p2/28's shared saved views, on a collection of their own; they go with it.
  'list-views': {
    async prepare(request) {
      const collectionId = await createCollection(request);
      await createField(request, collectionId, { name: 'title', type: 'STRING' });
      // `name` is `^[a-z][a-z0-9-]*$` (kn-core metadata/system/collections/list-views.json).
      const prefix = uniqueName('acc-p228-view').replaceAll('_', '-');
      let n = 0;
      return {
        body: () => ({ collectionId, name: `${prefix}-${n++}`, displayName: 'Acc p228 view', columns: ['title'] }),
        cleanup: () => dropCollection(request, collectionId),
      };
    },
  },
  // Spec p2/26's rules, on a collection of their own; they go with it.
  'validation-rules': {
    async prepare(request) {
      const collectionId = await createCollection(request);
      await createField(request, collectionId, { name: 'amount', type: 'INTEGER' });
      const prefix = uniqueName('acc_p226_rule');
      let n = 0;
      return {
        body: () => ({ collectionId, name: `${prefix}_${n++}`, errorConditionFormula: 'amount < 0',
          errorMessage: 'Acceptance rule', errorField: 'amount' }),
        cleanup: () => dropCollection(request, collectionId),
      };
    },
  },
  // Spec p2/41's types. A tenant-made message key starts `tenant.` (kn-core ui_messages.rs).
  'ui-messages': {
    async prepare(request) {
      const prefix = `tenant.${uniqueName('acc-p241-message').replaceAll('_', '-')}`;
      let n = 0;
      return {
        body: () => ({ key: `${prefix}-${n++}`, locale: 'en', area: 'app', text: 'Acceptance message' }),
        cleanup: () => dropNamed(request, 'ui-messages', 'key', prefix),
      };
    },
  },
  'ui-setup-categories': {
    async prepare(request) {
      // `name` is `^[a-zA-Z][a-zA-Z0-9]*$`. A category no route names is in no manifest.
      const prefix = `accP241${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
      let n = 0;
      return {
        body: () => ({ name: `${prefix}n${n++}`, displayName: 'Acceptance category', group: 'core' }),
        cleanup: () => dropNamed(request, 'ui-setup-categories', 'name', prefix),
      };
    },
  },
  // Spec p4/13's member quotas: inactive, on a collection of their own, so no write is counted.
  'member-quotas': {
    async prepare(request) {
      const collection = uniqueName('acc_p413_mq');
      const collectionId = await createCollection(request, collection);
      const prefix = uniqueName('acc-p413-mq').replaceAll('_', '-').toLowerCase().slice(0, 50);
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, label: 'Acceptance quota', collection,
          entitlement: 'acc.items', default: 5, appliesTo: ['INTERNAL'], active: false }),
        cleanup: async () => {
          await dropNamed(request, 'member-quotas', 'name', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  // Spec p2/42's trees: one level on a collection of their own. A tree names its collection
  // `onDelete: restrict`, so the trees go before the collection.
  'ui-hierarchies': {
    async prepare(request) {
      const collection = uniqueName('acc_p242_tree');
      const collectionId = await createCollection(request, collection);
      await createField(request, collectionId, { name: 'title', type: 'STRING' });
      const prefix = uniqueName('acc-p242-tree').replaceAll('_', '-').toLowerCase().slice(0, 50);
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance tree',
          levels: [{ key: 'root', collection, label: 'title' }] }),
        cleanup: async () => {
          await dropNamed(request, 'ui-hierarchies', 'name', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  // Inactive, so no shell shows it while it exists; the target is a slot-placeable component.
  'ui-slot-assignments': {
    async prepare(request) {
      const prefix = `tenant.${uniqueName('acc-p241-slot').replaceAll('_', '-')}`;
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, slot: 'shell.overlay', active: false,
          target: { kind: 'component', ref: 'kn.action-button', params: { label: 'Acceptance', route: 'core.app.home' } } }),
        cleanup: () => dropNamed(request, 'ui-slot-assignments', 'name', prefix),
      };
    },
  },
  // Spec p3/02: an inactive manual flow of two states; nothing starts it.
  flows: {
    async prepare(request) {
      // `name` is `^[a-z][a-z0-9-]{0,62}$` (kn-core metadata/system/collections/flows.json).
      const prefix = uniqueName('acc-p302-flow').toLowerCase().replaceAll('_', '-');
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance flow', trigger: { type: 'manual', config: {} },
          definition: { startAt: 'Prepare', states: {
            Prepare: { type: 'pass', result: { ok: true }, next: 'Done' }, Done: { type: 'succeed' } } } }),
        cleanup: () => dropNamed(request, 'flows', 'name', prefix),
      };
    },
  },
  // Spec p3/02 C11: a tenant writes only subflow tools, keyed `tenant.`, naming a flow with an
  // input schema; the tools go before the flow they name.
  'flow-tools': {
    async prepare(request) {
      const flow = uniqueName('acc-p302-sub').toLowerCase().replaceAll('_', '-');
      const made = await call(request, 'POST', '/api/flows', { data: { type: 'flows', attributes: {
        name: flow, displayName: 'Acceptance subflow', trigger: { type: 'manual', config: {} },
        inputSchema: { type: 'object', properties: {} },
        definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } } } } });
      expect(made.status, `create flow ${flow}: ${show(made)}`).toBe(201);
      const prefix = `tenant.${flow}`;
      let n = 0;
      return {
        body: () => ({ key: `${prefix}.t${n++}`, displayName: 'Acceptance tool', kind: 'flow', flow }),
        async cleanup() {
          await dropNamed(request, 'flow-tools', 'key', prefix);
          const dropped = await call(request, 'DELETE', `/api/flows/${resourceOf(made).id}`);
          expect(dropped.status, show(dropped)).toBe(204);
        },
      };
    },
  },
  // An unpublished draft: only validation runs, and nothing renders it (spec p2/29).
  'ui-views': {
    async prepare(request) {
      const prefix = `acc.${uniqueName('p241-view').replaceAll('_', '-')}`;
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance view', published: false,
          definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [
            { kind: 'component', id: 'heading', type: 'kn.page-header', componentVersion: '1.0.0', props: { title: 'Acceptance' }, slots: {}, events: {} },
          ] } }),
        cleanup: () => dropNamed(request, 'ui-views', 'name', prefix),
      };
    },
  },
  fields: {
    async prepare(request) {
      const collectionId = await createCollection(request);
      return {
        body: () => ({ collectionId, name: fieldName(), displayName: 'Acc p208 field', fieldType: 'STRING' }),
        cleanup: () => dropCollection(request, collectionId),
      };
    },
  },
  // Spec p2/05's tenant field types: a new `CUSTOM_` key on every call.
  'field-types': {
    async prepare(request) {
      const prefix = `CUSTOM_P208_${Math.random().toString(36).slice(2, 10).toUpperCase()}`;
      let n = 0;
      return {
        body: () => ({ key: `${prefix}_${n++}`, displayName: 'Acc p208 field type', storageType: 'string' }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/field-types?filter[key][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          if (made.status !== 200) return;
          for (const r of resourcesOf(made)) await call(request, 'DELETE', `/api/field-types/${r.id}`);
        },
      };
    },
  },
  'setting-values': {
    async prepare(request) {
      for (const [key, value] of SETTING_CANDIDATES) {
        const existing = await call(request, 'GET', `/api/setting-values?filter[key][eq]=${encodeURIComponent(key)}`);
        expect(existing.status, show(existing)).toBe(200);
        if (resourcesOf(existing).length > 0) continue;
        return {
          // The natural key is (scope, key): one valid create per candidate. The cases that create
          // delete it again before the next body.
          body: () => ({ scope: 'tenant', key, value }),
          async cleanup() {
            const made = await call(request, 'GET', `/api/setting-values?filter[key][eq]=${encodeURIComponent(key)}`);
            if (made.status !== 200) return;
            for (const r of resourcesOf(made)) await call(request, 'DELETE', `/api/setting-values/${r.id}`);
          },
        };
      }
      return null;
    },
  },
  // Spec p5/06: a provider on an unreachable issuer (its discovery records an error and nothing
  // else happens), naming an inactive `oidc-client` credential with no secret. `issuer` is unique
  // per tenant, and each case deletes what it created before the next body, so one issuer serves
  // every body of a prepare.
  'oidc-providers': {
    async prepare(request) {
      const fixture = await createOidcFixture(request);
      const prefix = uniqueName('acc-p506-provider').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance provider', issuer: fixture.issuer,
          clientId: OIDC_CLIENT_ID, credential: fixture.credential, linkRule: 'never', emailTrust: 'claim' }),
        async cleanup() {
          await dropNamed(request, 'oidc-providers', 'name', prefix);
          await fixture.cleanup();
        },
      };
    },
  },
  // Spec p5/02 allows one row per kind and serves only `password`, so its builder had no second
  // valid create; p5/06 (review finding 1 of p5/02): a disabled `oidc` row on a provider fixture
  // (above). One row per (`oidc`, provider), and each case deletes its row before the next body,
  // so one provider serves every body of a prepare.
  'auth-methods': {
    async prepare(request) {
      const fixture = await createOidcFixture(request);
      const provider = uniqueName('acc-p506-idp').replaceAll('_', '-').toLowerCase();
      const created = await call(request, 'POST', '/api/oidc-providers', {
        data: { type: 'oidc-providers', attributes: { name: provider, displayName: 'Acceptance provider', issuer: fixture.issuer,
          clientId: OIDC_CLIENT_ID, credential: fixture.credential, linkRule: 'never', emailTrust: 'claim' } },
      });
      expect(created.status, `create provider ${provider}: ${show(created)}`).toBe(201);
      const providerId = resourceOf(created).id;
      const prefix = uniqueName('acc-p506-method').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, kind: 'oidc', provider, position: 900, enabled: false, userTypes: ['INTERNAL'] }),
        async cleanup() {
          await dropNamed(request, 'auth-methods', 'name', prefix);
          const dropped = await call(request, 'DELETE', `/api/oidc-providers/${providerId}`);
          expect(dropped.status, show(dropped)).toBe(204);
          await fixture.cleanup();
        },
      };
    },
  },
  profiles: {
    async prepare(request) {
      const prefix = uniqueName('Acc p204 profile');
      let n = 0;
      return {
        body: () => ({ name: `${prefix} ${n++}`, description: 'Acc p204' }),
        async cleanup() {
          const made = await call(request, 'GET', `/api/profiles?filter[name][starts]=${encodeURIComponent(prefix)}&page[size]=200`);
          if (made.status !== 200) return;
          for (const r of resourcesOf(made)) await dropProfile(request, r.id);
        },
      };
    },
  },
  // Spec p2/04's grants: one custom profile (and a collection with a field) per prepare. The
  // natural key is (profile, target): the same on every call, as for setting-values, since the
  // cases that create delete it again before the next body. A profile's delete deletes its grants.
  'profile-system-permissions': {
    async prepare(request) {
      const profileId = await createProfile(request);
      return {
        body: () => ({ profileId, permissionName: 'API_ACCESS' }),
        cleanup: () => dropProfile(request, profileId),
      };
    },
  },
  'profile-object-permissions': {
    async prepare(request) {
      const profileId = await createProfile(request);
      const collectionId = await createCollection(request);
      return {
        body: () => ({ profileId, collectionId, canRead: true }),
        async cleanup() {
          await dropProfile(request, profileId);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  'profile-field-permissions': {
    async prepare(request) {
      const profileId = await createProfile(request);
      const collectionId = await createCollection(request);
      const fieldId = await createField(request, collectionId, { name: fieldName(), type: 'STRING' });
      return {
        body: () => ({ profileId, fieldId, visibility: 'HIDDEN' }),
        async cleanup() {
          await dropProfile(request, profileId);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  // Spec p3/01's scheduled jobs: inactive, so no slot runs while one exists. `name` is
  // `^[a-z][a-z0-9-]{0,62}$`; the one job type of the slice is the job-runs retention.
  'scheduled-jobs': {
    async prepare(request) {
      const prefix = uniqueName('acc-p301-job').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, jobType: 'core.job-runs.retention', cron: '17 3 * * *', active: false }),
        cleanup: () => dropNamed(request, 'scheduled-jobs', 'name', prefix),
      };
    },
  },
  // Spec p3/05: a credential of the seeded tenant type `github-token`, with no secret. A body
  // never carries `secret`, so no value can reach a report, and a PAT needs no consent (C10).
  // `name` is `^[a-z0-9][a-z0-9._-]{0,99}$`.
  credentials: {
    async prepare(request) {
      const prefix = uniqueName('acc-p305-credential').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance credential', credentialType: 'github-token',
          active: false, properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' } }),
        cleanup: () => dropNamed(request, 'credentials', 'name', prefix),
      };
    },
  },
  // Spec p5/08: an inactive confidential code-flow app with one loopback redirect URI, so no
  // service principal is made (only client_credentials makes one) and kn-identity never offers
  // it. A create needs a signed-in session (C3a): API_TOKEN is the admin's OIDC access token.
  // `name` is `^[a-z0-9][a-z0-9._-]{0,99}$`.
  'connected-apps': {
    async prepare(request) {
      const prefix = uniqueName('acc-p508-app').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance app', clientType: 'confidential',
          grantTypes: ['authorization_code'], redirectUris: ['http://127.0.0.1:53682/p508/callback'], scopes: ['openid'],
          active: false }),
        cleanup: () => dropNamed(request, 'connected-apps', 'name', prefix),
      };
    },
  },
  // Spec p6/10 C2: an approved host of its own per body. Port 443 is the default.
  'egress-hosts': {
    async prepare(request) {
      const prefix = uniqueName('acc-p610-host').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ host: `${prefix}-${n++}.example.com`, description: 'Acceptance host' }),
        cleanup: () => dropNamed(request, 'egress-hosts', 'host', prefix),
      };
    },
  },
  // Spec p6/10 C1: an API's baseUrl host must be approved, so prepare approves one; the APIs go
  // before it (deleting a host an API names is 409 IN_USE). `name` is `^[a-z][a-z0-9-]{0,39}$`.
  apis: {
    async prepare(request) {
      const host = `${uniqueName('acc-p610-apihost').replaceAll('_', '-').toLowerCase()}.example.com`;
      const approved = await call(request, 'POST', '/api/egress-hosts', {
        data: { type: 'egress-hosts', attributes: { host, description: 'Acceptance API host' } },
      });
      expect(approved.status, show(approved)).toBe(201);
      const prefix = uniqueName('acc-p610-api').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance API', baseUrl: `https://${host}`,
          operations: [{ key: 'get-item', displayName: 'Get item', method: 'GET', path: '/items' }] }),
        async cleanup() {
          await dropNamed(request, 'apis', 'name', prefix);
          const dropped = await call(request, 'DELETE', `/api/egress-hosts/${resourceOf(approved).id}`);
          expect(dropped.status, show(dropped)).toBe(204);
        },
      };
    },
  },
  // Kn-dev spec p6/12 C9: a 1 by 1 PNG, sniffed at save. `key` is
  // `^[a-z][a-z0-9-]{0,62}(\.[a-z][a-z0-9-]{0,62})?$`.
  'document-assets': {
    async prepare(request) {
      const prefix = uniqueName('acc-p612-asset').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ key: `${prefix}-${n++}`, label: 'Acceptance logo', mediaType: 'image/png', content: PNG_1X1 }),
        cleanup: () => dropNamed(request, 'document-assets', 'key', prefix),
      };
    },
  },
  // Kn-dev spec p6/12 C5: an inactive template of one text paragraph on a collection of its
  // own (`collection` is a restricting reference by name, so the templates go first).
  'document-templates': {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      const prefix = uniqueName('acc-p612-template').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ key: `${prefix}-${n++}`, label: 'Acceptance template', collection, active: false,
          body: [{ type: 'paragraph', content: [{ type: 'text', text: 'Acceptance' }] }] }),
        async cleanup() {
          await dropNamed(request, 'document-templates', 'key', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  // Spec p6/17: an inactive form backed by the same synthetic PDF as the form-document
  // acceptance suite. Its signer path resolves to a user lookup on an owned collection.
  'form-templates': {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      const users = await call(request, 'GET', '/api/collections?filter[name][eq]=users');
      expect(users.status, show(users)).toBe(200);
      const userCollection = resourcesOf(users)[0];
      expect(userCollection, 'users collection').toBeDefined();
      await createField(request, collectionId, { name: 'signerUser', type: 'LOOKUP' },
        { referenceCollectionId: { data: { type: 'collections', id: userCollection.id } } });
      return namedPrepared(request, 'form-templates', 'key', dashedName('p208-form'), {
        label: 'Acceptance form', collection, active: false, keepDays: 0,
        source: formPdf({ textFields: ['name'], checkboxes: [] }), signer: 'signerUser',
        fields: [{ name: 'name', label: 'Name', type: 'text', required: true, place: at(100) }],
        signature: { statement: 'I confirm these answers.', place: at(320) },
      }, () => dropCollection(request, collectionId));
    },
  },
  // Spec p3/11: an inactive approval process on a collection of its own, one step whose
  // approver is the submitter's manager (no user or field to create). `name` is
  // `^[a-z0-9][a-z0-9._-]{0,99}$`; `collection` is the collection's name (by key, restrict), so
  // the processes go before the collection.
  'approval-processes': {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      const prefix = uniqueName('acc-p311-process').replaceAll('_', '-').toLowerCase();
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance process', collection, active: false,
          steps: [{ name: 'Review', approvers: [{ submitterManager: true }] }] }),
        async cleanup() {
          await dropNamed(request, 'approval-processes', 'name', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
  // Spec p8/09: a metric summing a collection of its own over a date-time field. `name` is
  // `^[a-z][a-z0-9_-]*$`; `collection` and every field name are references by key (R6), so the
  // metrics go before the collection.
  metrics: {
    async prepare(request) {
      const collection = uniqueName();
      const collectionId = await createCollection(request, collection);
      await createField(request, collectionId, { name: 'amount', type: 'INTEGER' });
      await createField(request, collectionId, { name: 'happenedAt', type: 'DATETIME' });
      await createField(request, collectionId, { name: 'stage', type: 'STRING' });
      const prefix = uniqueName('acc-p809-metric').replaceAll('_', '-');
      let n = 0;
      return {
        body: () => ({ name: `${prefix}-${n++}`, displayName: 'Acceptance metric', collection,
          measure: { kind: 'sum', field: 'amount' }, timeField: 'happenedAt', dimensions: [{ field: 'stage' }],
          format: { kind: 'number' }, goodDirection: 'up', defaultRange: '30d' }),
        async cleanup() {
          await dropNamed(request, 'metrics', 'name', prefix);
          await dropCollection(request, collectionId);
        },
      };
    },
  },
};
