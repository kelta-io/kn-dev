/**
 * P2.03 — `include` on list and get: compound documents with relationship paths, the inverse
 * (to-many) relationships, their limits, and the access stage for included resources (kn-dev spec
 * specs/p2/03-query-breadth.md → Inverse name contract, Resource contract, Include contract,
 * Access contract; inventory rows `core.query.includes`, `core.query.sub-resources`).
 *
 * Kelta Next suite. The four former `@contract` cases of kn-acceptance's
 * api/tests/records/include.spec.ts are the first four cases here, with Kelta Next's shape: the
 * has-many path is the inverse name `contacts`, not the child collection's name (spec C1, C2).
 * Every case checks which resources `included` holds by `type` and `id`, and their linkage; never
 * their order (spec D12).
 *
 * Every describe takes `forSlice('p2/03')` (../support/slices.ts): tagged `@p2-03`, skipped until the
 * stack has built the slice. Until then `include` answers 400 (list-query.spec.ts › include is 400
 * in Phase 1, which skips exactly when these run).
 *
 * Fixture (this file's own; ./support/records.ts's helpers), five user collections:
 *   regions    name;
 *   companies  name;
 *   accounts   name, slug (required, unique, the display field), region (LOOKUP → regions);
 *   contacts   account (MASTER_DETAIL → accounts, inverseName `contacts`),
 *              company (LOOKUP → companies), firstName;
 *   notes      contact (MASTER_DETAIL → contacts, inverseName `notes`), body.
 * Seed: reg-1, reg-2; co-1; acme (reg-1), beta (no region), gamma (reg-2); con-1 (acme, co-1),
 * con-2 (acme, no company), con-3 (beta, co-1); note-1 and note-2 on con-1, note-3 on con-3.
 *
 * Environment: ../support/records.ts's; MEMBER_TOKEN for the access case; ALLOW_MUTATION=1 for the
 * limit case, which lowers tenant A's `query.include.max-resources` and removes the value after.
 * The depth case needs tenant A at the default `query.include.max-depth` (3).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type FixtureCall } from '../../support/owned-record-access';
import { eventually } from '../support/collections';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  expectError,
  gateOnRecordSlices,
  isRecord,
  memberA,
  postField,
  resourceOf,
  setDisplayField,
  show,
  targetOf,
  tenantA,
  uniqueName,
  type ApiResult,
  type Client,
  type Resource,
  type UserCollection,
} from '../support/records';
import { forSlice, sliceBuilt } from '../support/slices';
import { admin, ALLOW_MUTATION, need, ownTenantId, platform, removeTenantSettingValue, WAITS, writeTenantSettingValue } from '../support/tenancy';

// ==================== Fixture ====================

interface IncludeFixture {
  readonly regions: UserCollection;
  readonly companies: UserCollection;
  readonly accounts: UserCollection;
  readonly contacts: UserCollection;
  readonly notes: UserCollection;
}

type Seed = Record<string, Resource>;

async function createIncludeFixture(request: APIRequestContext, prefix: string): Promise<IncludeFixture> {
  const regions = await createNamedCollection(request, tenantA, `${prefix}_regions`, [{ name: 'name', type: 'STRING' }], true, {canRead: true, canCreate: true});
  const companies = await createNamedCollection(request, tenantA, `${prefix}_companies`, [{ name: 'name', type: 'STRING' }], true, {canRead: true, canCreate: true});
  const accounts = await createNamedCollection(request, tenantA, `${prefix}_accounts`, [
    { name: 'name', type: 'STRING' },
    { name: 'slug', type: 'STRING', required: true, uniqueConstraint: true },
    { name: 'region', type: 'LOOKUP', relationshipName: 'Region', relationships: targetOf(regions.id) },
  ], true, {canRead: true, canCreate: true});
  await setDisplayField(request, tenantA, accounts, 'slug');
  const contacts = await createNamedCollection(request, tenantA, `${prefix}_contacts`, [
    {
      name: 'account',
      type: 'MASTER_DETAIL',
      relationshipName: 'Contacts',
      inverseName: 'contacts',
      relationships: targetOf(accounts.id),
    },
    { name: 'company', type: 'LOOKUP', relationshipName: 'Company', relationships: targetOf(companies.id) },
    { name: 'firstName', type: 'STRING' },
  ], true, {canRead: true, canCreate: true, canDelete: true});
  const notes = await createNamedCollection(request, tenantA, `${prefix}_notes`, [
    { name: 'contact', type: 'MASTER_DETAIL', relationshipName: 'Notes', inverseName: 'notes', relationships: targetOf(contacts.id) },
    { name: 'body', type: 'STRING' },
  ], true, {canRead: true, canCreate: true});
  return { regions, companies, accounts, contacts, notes };
}

async function seedIncludeFixture(request: APIRequestContext, fx: IncludeFixture): Promise<Seed> {
  const seed: Seed = {};
  const to = (field: string, type: string, id: string) => ({ [field]: { data: { type, id } } });
  seed['reg-1'] = await createRecord(request, tenantA, fx.regions.name, { name: 'North' });
  seed['reg-2'] = await createRecord(request, tenantA, fx.regions.name, { name: 'South' });
  seed['co-1'] = await createRecord(request, tenantA, fx.companies.name, { name: 'Initech' });
  seed.acme = await createRecord(request, tenantA, fx.accounts.name, { name: 'Acme', slug: 'acme' },
    to('region', fx.regions.name, seed['reg-1'].id));
  seed.beta = await createRecord(request, tenantA, fx.accounts.name, { name: 'Beta', slug: 'beta' });
  seed.gamma = await createRecord(request, tenantA, fx.accounts.name, { name: 'Gamma', slug: 'gamma' },
    to('region', fx.regions.name, seed['reg-2'].id));
  seed['con-1'] = await createRecord(request, tenantA, fx.contacts.name, { firstName: 'Ann' }, {
    ...to('account', fx.accounts.name, seed.acme.id),
    ...to('company', fx.companies.name, seed['co-1'].id),
  });
  seed['con-2'] = await createRecord(request, tenantA, fx.contacts.name, { firstName: 'Bob' },
    to('account', fx.accounts.name, seed.acme.id));
  seed['con-3'] = await createRecord(request, tenantA, fx.contacts.name, { firstName: 'Cid' }, {
    ...to('account', fx.accounts.name, seed.beta.id),
    ...to('company', fx.companies.name, seed['co-1'].id),
  });
  for (const [label, contact] of [['note-1', 'con-1'], ['note-2', 'con-1'], ['note-3', 'con-3']] as const) {
    seed[label] = await createRecord(request, tenantA, fx.notes.name, { body: label },
      to('contact', fx.contacts.name, seed[contact].id));
  }
  return seed;
}

async function deleteIncludeFixture(request: APIRequestContext, fx: IncludeFixture | null): Promise<void> {
  if (fx === null) {
    return;
  }
  for (const collection of [fx.notes, fx.contacts, fx.accounts, fx.companies, fx.regions]) {
    await deleteCollection(request, tenantA, collection);
  }
}

// ==================== Document helpers ====================

/** `type:id` of a resource or identifier. */
function keyOf(value: unknown): string {
  return isRecord(value) ? `${String(value.type)}:${String(value.id)}` : String(value);
}

/** The `included` member: it must be an array (spec C5). */
function includedOf(result: ApiResult): Record<string, unknown>[] {
  const included = result.body.included;
  expect(Array.isArray(included), `included in ${show(result)}`).toBe(true);
  return (included as unknown[]).filter(isRecord);
}

/** The `type:id` keys of `included`, sorted, duplicates kept (spec C6 checks them). */
function includedKeys(result: ApiResult): string[] {
  return includedOf(result).map(keyOf).sort();
}

/** The primary data as an array of resources. */
function primaryOf(result: ApiResult): Record<string, unknown>[] {
  const data = result.body.data;
  return (Array.isArray(data) ? data : [data]).filter(isRecord);
}

/** A resource's relationship object, or undefined. */
function relationshipOf(resource: Record<string, unknown>, name: string): Record<string, unknown> | undefined {
  const relationships = resource.relationships;
  const entry = isRecord(relationships) ? relationships[name] : undefined;
  return isRecord(entry) ? entry : undefined;
}

/** A to-one linkage as `type:id`, or null. */
function linkOf(resource: Record<string, unknown>, name: string): string | null {
  const data = relationshipOf(resource, name)?.data;
  return isRecord(data) ? keyOf(data) : null;
}

/** A to-many linkage as sorted `type:id` keys; undefined when the relationship has no `data`. */
function linksOf(resource: Record<string, unknown>, name: string): string[] | undefined {
  const relationship = relationshipOf(resource, name);
  if (relationship === undefined || !('data' in relationship)) {
    return undefined;
  }
  const data = relationship.data;
  expect(Array.isArray(data), `${name} data is an array`).toBe(true);
  return (data as unknown[]).map(keyOf).sort();
}

/** Every included resource is linked from the primary data or another included resource (full linkage). */
function expectFullLinkage(result: ApiResult): void {
  const linked = new Set<string>();
  for (const resource of [...primaryOf(result), ...includedOf(result)]) {
    const relationships = resource.relationships;
    if (!isRecord(relationships)) {
      continue;
    }
    for (const entry of Object.values(relationships)) {
      const data = isRecord(entry) ? entry.data : undefined;
      for (const identifier of Array.isArray(data) ? data : [data]) {
        if (isRecord(identifier)) {
          linked.add(keyOf(identifier));
        }
      }
    }
  }
  for (const key of includedKeys(result)) {
    expect(linked.has(key), `${key} is linked`).toBe(true);
  }
}

/** Each `(type, id)` once across `data` and `included` (spec C6). */
function expectOnce(result: ApiResult): void {
  const keys = [...primaryOf(result).map(keyOf), ...includedOf(result).map(keyOf)];
  expect(keys.length, `duplicates in ${keys.join(', ')}`).toBe(new Set(keys).size);
}

/** An include error: 400, the code, and `source.parameter` `include` (or `parameter`). */
function expectQueryError(result: ApiResult, code: string, parameter = 'include'): void {
  const error = expectError(result, 400, code);
  expect(error.source?.parameter, show(result)).toBe(parameter);
}

// ==================== Cases ====================

test.describe('P2.03 record include', forSlice('p2/03'), () => {
  gateOnRecordSlices();

  let fx: IncludeFixture | null = null;
  let seed: Seed = {};

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(240_000);
    const context = await playwright.request.newContext();
    try {
      fx = await createIncludeFixture(context, uniqueName('acc_p203i'));
      seed = await seedIncludeFixture(context, fx);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      await deleteIncludeFixture(context, fx);
    } finally {
      await context.dispose();
    }
  });

  function fixture(): IncludeFixture {
    if (fx === null) {
      throw new Error('fixture not created');
    }
    return fx;
  }

  /** `type:id` of a seeded record. */
  function key(collection: UserCollection, label: string): string {
    return `${collection.name}:${seed[label].id}`;
  }

  async function get(request: APIRequestContext, path: string, client: Client = tenantA): Promise<ApiResult> {
    const reply = await call(request, client, 'GET', path);
    expect(reply.status, `${path}: ${show(reply)}`).toBe(200);
    return reply;
  }

  // ---- The ported former @contract cases (R1–R3) ----

  test('list include by field name', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=region`);
    expect(includedKeys(reply)).toEqual([key(f.regions, 'reg-1'), key(f.regions, 'reg-2')].sort());
    expectFullLinkage(reply);
    for (const account of primaryOf(reply)) {
      const link = linkOf(account, 'region');
      if (link !== null) {
        expect(includedKeys(reply), `${String(account.id)} names ${link}`).toContain(link);
      }
    }
  });

  test('list include has-many', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=contacts`);
    expect(includedKeys(reply)).toEqual(
      [key(f.contacts, 'con-1'), key(f.contacts, 'con-2'), key(f.contacts, 'con-3')].sort(),
    );
    // Each account's to-many `contacts` lists exactly its children (spec C2, C4).
    const children: Record<string, string[]> = {
      [seed.acme.id]: [key(f.contacts, 'con-1'), key(f.contacts, 'con-2')].sort(),
      [seed.beta.id]: [key(f.contacts, 'con-3')],
      [seed.gamma.id]: [],
    };
    for (const account of primaryOf(reply)) {
      expect(linksOf(account, 'contacts'), `contacts of ${String(account.id)}`).toEqual(children[String(account.id)]);
    }
    // Each included child points back at its account.
    const parents = new Map([
      [seed['con-1'].id, key(f.accounts, 'acme')],
      [seed['con-2'].id, key(f.accounts, 'acme')],
      [seed['con-3'].id, key(f.accounts, 'beta')],
    ]);
    for (const contact of includedOf(reply)) {
      expect(linkOf(contact, 'account'), `account of ${String(contact.id)}`).toBe(parents.get(String(contact.id)));
    }
  });

  test('get include by field name', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}/${seed.acme.id}?include=region`);
    expect(includedKeys(reply)).toEqual([key(f.regions, 'reg-1')]);
    expect(linkOf(primaryOf(reply)[0], 'region')).toBe(key(f.regions, 'reg-1'));
  });

  test('get include has-many', async ({ request }) => {
    const f = fixture();
    // By display value as well as by id (spec p1/08 R6).
    for (const id of [seed.acme.id, 'acme']) {
      const reply = await get(request, `/api/${f.accounts.name}/${id}?include=contacts`);
      expect(includedKeys(reply)).toEqual([key(f.contacts, 'con-1'), key(f.contacts, 'con-2')].sort());
      expect(linksOf(primaryOf(reply)[0], 'contacts')).toEqual(includedKeys(reply));
      for (const contact of includedOf(reply)) {
        expect(linkOf(contact, 'account'), `account of ${String(contact.id)}`).toBe(key(f.accounts, 'acme'));
      }
    }
  });

  // ---- Paths, linkage, once (R2, R4, C4–C6) ----

  test('createdBy includes the user once', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=createdBy,updatedBy,contacts.createdBy`);
    expectOnce(reply);
    expectFullLinkage(reply);
    const users = includedOf(reply).filter((resource) => resource.type === 'users');
    // One admin seeded everything: one user, named by every createdBy.
    expect(users.length, show(reply)).toBe(1);
    for (const account of primaryOf(reply)) {
      expect(linkOf(account, 'createdBy')).toBe(keyOf(users[0]));
    }
  });

  test('a two-level has-many path includes both levels', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=contacts.notes`);
    expect(includedKeys(reply)).toEqual(
      [
        key(f.contacts, 'con-1'), key(f.contacts, 'con-2'), key(f.contacts, 'con-3'),
        key(f.notes, 'note-1'), key(f.notes, 'note-2'), key(f.notes, 'note-3'),
      ].sort(),
    );
    expectFullLinkage(reply);
    const byId = new Map(includedOf(reply).map((resource) => [String(resource.id), resource]));
    expect(linksOf(byId.get(seed['con-1'].id) ?? {}, 'notes')).toEqual([key(f.notes, 'note-1'), key(f.notes, 'note-2')].sort());
    expect(linksOf(byId.get(seed['con-2'].id) ?? {}, 'notes')).toEqual([]);
  });

  test('a has-many then to-one path', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=contacts.company`);
    // co-1 is named by two contacts and appears once.
    expect(includedKeys(reply)).toEqual(
      [key(f.contacts, 'con-1'), key(f.contacts, 'con-2'), key(f.contacts, 'con-3'), key(f.companies, 'co-1')].sort(),
    );
    expectOnce(reply);
    expectFullLinkage(reply);
  });

  test('a path back to the primary adds nothing', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=contacts.account`);
    // Every account a contact names is already in `data`.
    expect(includedOf(reply).filter((resource) => resource.type === f.accounts.name)).toEqual([]);
    expectOnce(reply);
  });

  test('included is empty, not absent', async ({ request }) => {
    const f = fixture();
    const none = await get(request, `/api/${f.accounts.name}?filter[slug][eq]=nobody&include=contacts`);
    expect(none.body.data, show(none)).toEqual([]);
    expect(includedOf(none)).toEqual([]);
    // beta has no region: a null linkage, nothing included.
    const beta = await get(request, `/api/${f.accounts.name}/${seed.beta.id}?include=region`);
    expect(includedOf(beta)).toEqual([]);
    expect(relationshipOf(primaryOf(beta)[0], 'region')?.data).toBeNull();
    // An empty value names no path (spec Include contract step 1).
    expect(includedOf(await get(request, `/api/${f.accounts.name}?include=`))).toEqual([]);
  });

  // ---- Errors (C1, C3, C10, C11) ----

  test('a collection name is not a relationship', async ({ request }) => {
    const f = fixture();
    // Today `include=<collection>` found a has-many or belongs-to collection by name (spec C1).
    for (const name of [f.regions.name, f.contacts.name, 'users']) {
      expectQueryError(await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=${name}`), 'INVALID_QUERY');
    }
  });

  test('an unknown relationship is 400', async ({ request }) => {
    const f = fixture();
    for (const include of ['bogus', 'bogus,contacts', 'contacts.bogus', 'name']) {
      const reply = await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=${include}`);
      expectQueryError(reply, 'INVALID_QUERY');
    }
    const one = await call(request, tenantA, 'GET', `/api/${f.accounts.name}/${seed.acme.id}?include=contacts.bogus`);
    expectQueryError(one, 'INVALID_QUERY');
    expect(expectError(one, 400, 'INVALID_QUERY').detail).toBe(
      `Unknown relationship 'bogus' on '${f.contacts.name}' in include path 'contacts.bogus'`,
    );
  });

  test('an empty segment is 400', async ({ request }) => {
    const f = fixture();
    for (const include of ['contacts..notes', 'contacts,,region', '.contacts', 'contacts.']) {
      const reply = await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=${include}`);
      expectQueryError(reply, 'INVALID_QUERY');
    }
  });

  test('a path deeper than the limit is 400', async ({ request }) => {
    const f = fixture();
    // Four segments; query.include.max-depth is 3 by default.
    const reply = await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=contacts.notes.contact.account`);
    expectQueryError(reply, 'INVALID_QUERY');
    // Three is served.
    await get(request, `/api/${f.accounts.name}?include=contacts.notes.contact`);
  });

  test('include is refused on a write', async ({ request }) => {
    const f = fixture();
    const body = { data: { type: f.regions.name, attributes: { name: 'West' } } };
    const created = await call(request, tenantA, 'POST', `/api/${f.regions.name}?include=createdBy`, { body });
    expectQueryError(created, 'INVALID_QUERY');
    const none = await call(request, tenantA, 'GET', `/api/${f.regions.name}?filter[name][eq]=West`);
    expect(none.body.data, show(none)).toEqual([]);
  });

  test('fields applies to included resources', async ({ request }) => {
    const f = fixture();
    const reply = await get(request, `/api/${f.accounts.name}?include=contacts&fields[${f.contacts.name}]=firstName`);
    for (const contact of includedOf(reply)) {
      expect(Object.keys(isRecord(contact.attributes) ? contact.attributes : {})).toEqual(['firstName']);
      expect(relationshipOf(contact, 'account'), 'account left out by the fieldset').toBeUndefined();
    }
    // A type that is not in the document (spec D11).
    const stray = await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=region&fields[${f.notes.name}]=body`);
    expectQueryError(stray, 'INVALID_QUERY', `fields[${f.notes.name}]`);
  });

  // ---- System collections, child records (R8, R10, C13) ----

  test('a system collection includes its seeded to-many', async ({ request }) => {
    const f = fixture();
    // Core's package: fields.collectionId has inverseName `fields` (spec seed table).
    const reply = await get(request, `/api/collections/${f.accounts.id}?include=fields`);
    const included = includedOf(reply);
    expect(included.length, show(reply)).toBeGreaterThan(0);
    expect(new Set(included.map((resource) => resource.type))).toEqual(new Set(['fields']));
    const ids = new Set(included.map((resource) => String(resource.id)));
    for (const id of Object.values(f.accounts.fieldIds)) {
      expect(ids.has(id), `field ${id} of accounts`).toBe(true);
    }
    expectFullLinkage(reply);
  });

  test('a to-many has data only when included', async ({ request }) => {
    const f = fixture();
    const plain = await get(request, `/api/${f.accounts.name}/${seed.acme.id}`);
    const contacts = relationshipOf(primaryOf(plain)[0], 'contacts');
    expect(contacts, show(plain)).toBeDefined();
    expect('data' in (contacts ?? {}), 'no data without include').toBe(false);
    expect(isRecord(contacts?.links) && typeof contacts.links.related === 'string').toBe(true);
  });

  test('the related link lists the children', async ({ request }) => {
    const f = fixture();
    const account = primaryOf(await get(request, `/api/${f.accounts.name}/${seed.acme.id}`))[0];
    const links = relationshipOf(account, 'contacts')?.links;
    const related = isRecord(links) ? String(links.related) : '';
    // Path-absolute with the slug (spec p2/40 D8): resolve it against the tenant's base.
    const basePath = new URL(tenantA.base).pathname.replace(/\/$/, '');
    expect(related.startsWith(`${basePath}/api/${f.contacts.name}?`), related).toBe(true);
    const children = await get(request, related.slice(basePath.length));
    expect(primaryOf(children).map((resource) => String(resource.id)).sort()).toEqual(
      [seed['con-1'].id, seed['con-2'].id].sort(),
    );
    // A child is created with the reference set, and the same filter finds it (the cut child create).
    const added = await createRecord(request, tenantA, f.contacts.name, { firstName: 'Dee' }, {
      account: { data: { type: f.accounts.name, id: seed.acme.id } },
    });
    try {
      const after = await get(request, related.slice(basePath.length));
      expect(primaryOf(after).map((resource) => String(resource.id))).toContain(added.id);
    } finally {
      await call(request, tenantA, 'DELETE', `/api/${f.contacts.name}/${added.id}`);
    }
  });

  // ---- Access (R6, D4) ----

  test('an include the caller may not read is left out', async ({ request }) => {
    // `users` has readPermission [VIEW_ALL_DATA, MODIFY_ALL_DATA, MANAGE_USERS] (spec p1/08 Q9); a
    // Standard User holds none, the admin does.
    if (sliceBuilt('p2/14')) expect(memberA, 'selected P2 fixture requires MEMBER_TOKEN').not.toBeNull();
    else test.skip(memberA === null, WAITS.member);
    const member = memberA as Client;
    const f = fixture();
    const path = `/api/${f.accounts.name}?include=createdBy,region`;
    const asAdmin = await get(request, path);
    expect(includedOf(asAdmin).some((resource) => resource.type === 'users'), show(asAdmin)).toBe(true);
    const transport = (client: Client): FixtureCall => (method, path, body) =>
      call(request, client, method, path, body === undefined ? {} : {body});
    const grants: string[] = [];
    try {
      // Only the positive user-collection read is granted; users/setup denials stay intact.
      for (const collection of [f.accounts, f.regions]) {
        const grant = await grantOwnedRecordAccess(transport(tenantA), eventually, sliceBuilt('p2/14'), collection,
          {canRead: true}, transport(member));
        if (grant !== undefined) grants.push(grant);
      }
      const asMember = await get(request, path, member);
      // The denied path is dropped, the readable one stays, and the request is not 403.
      expect(includedOf(asMember).filter((resource) => resource.type === 'users')).toEqual([]);
      expect(includedKeys(asMember)).toEqual([key(f.regions, 'reg-1'), key(f.regions, 'reg-2')].sort());
      // The to-one linkage is the record's own field value.
      for (const account of primaryOf(asMember)) {
        expect(linkOf(account, 'createdBy'), String(account.id)).not.toBeNull();
      }
      // A direct read of the user is what the include would not serve.
      const creator = relationshipOf(primaryOf(asMember)[0], 'createdBy')?.data;
      const userId = isRecord(creator) ? String(creator.id) : '';
      expect((await call(request, member, 'GET', `/api/users/${userId}`)).status).toBe(403);
    } finally {
      for (const grant of grants.reverse()) await releaseOwnedRecordAccess(transport(tenantA), eventually, grant);
    }
  });

  // ---- Limits (C7) ----

  test('past max-resources the include is refused', async ({ request }) => {
    test.skip(!ALLOW_MUTATION, WAITS.mutation);
    const f = fixture();
    const setting = 'query.include.max-resources';
    // A `platform`-exposure limit: the platform admin sets tenant A's value (spec p1/04).
    const operator = need(platform, WAITS.platform);
    const tenantId = await ownTenantId(request, admin);
    const set = await writeTenantSettingValue(request, operator, tenantId, setting, 2);
    expect([200, 201], JSON.stringify(set.body)).toContain(set.status);
    try {
      // Three contacts are more than 2: refused whole, never truncated.
      await eventually(`${setting} = 2 is served`, async () => {
        const reply = await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=contacts`);
        return reply.status === 400;
      });
      expectQueryError(await call(request, tenantA, 'GET', `/api/${f.accounts.name}?include=contacts`), 'INCLUDE_TOO_LARGE');
      // Two regions fit.
      expect(includedKeys(await get(request, `/api/${f.accounts.name}?include=region`)).length).toBe(2);
    } finally {
      await removeTenantSettingValue(request, operator, tenantId, setting);
    }
  });
});

// ==================== Inverse names ====================

test.describe('P2.03 inverse names', forSlice('p2/03'), () => {
  gateOnRecordSlices();

  const created: UserCollection[] = [];

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    try {
      for (const id of created.reverse()) {
        await deleteCollection(context, tenantA, id);
      }
    } finally {
      await context.dispose();
    }
  });

  async function pair(request: APIRequestContext): Promise<{ parent: UserCollection; child: UserCollection }> {
    const prefix = uniqueName('acc_p203n');
    const parent = await createNamedCollection(request, tenantA, `${prefix}_parents`, [{ name: 'title', type: 'STRING' }], true, {canRead: true});
    created.push(parent);
    const child = await createNamedCollection(request, tenantA, `${prefix}_children`, [{ name: 'label', type: 'STRING' }], true, {canRead: true});
    created.push(child);
    return { parent, child };
  }

  function expectInverseError(reply: ApiResult, pointer = '/data/attributes/inverseName'): void {
    const error = expectError(reply, 400, 'VALIDATION_FAILED');
    expect(error.source?.pointer, show(reply)).toBe(pointer);
  }

  test('only on a reference field', async ({ request }) => {
    const { child } = await pair(request);
    expectInverseError(await postField(request, tenantA, child.id, { name: 'note', type: 'STRING', inverseName: 'children' }));
  });

  test('unique on the target', async ({ request }) => {
    const { parent, child } = await pair(request);
    // `title` is a field of the parent.
    expectInverseError(await postField(request, tenantA, child.id, {
      name: 'parent', type: 'LOOKUP', inverseName: 'title', relationships: targetOf(parent.id),
    }));
    // Reserved names are refused as field names are.
    expectInverseError(await postField(request, tenantA, child.id, {
      name: 'parent', type: 'LOOKUP', inverseName: 'links', relationships: targetOf(parent.id),
    }));
    // One inverse name per target: a second reference may not take it.
    const first = await postField(request, tenantA, child.id, {
      name: 'parent', type: 'LOOKUP', inverseName: 'children', relationships: targetOf(parent.id),
    });
    expect(first.status, show(first)).toBe(201);
    expectInverseError(await postField(request, tenantA, child.id, {
      name: 'otherParent', type: 'LOOKUP', inverseName: 'children', relationships: targetOf(parent.id),
    }));
  });

  test('a target field cannot take an inverse name', async ({ request }) => {
    const { parent, child } = await pair(request);
    const reference = await postField(request, tenantA, child.id, {
      name: 'parent', type: 'LOOKUP', inverseName: 'children', relationships: targetOf(parent.id),
    });
    expect(reference.status, show(reference)).toBe(201);
    expectInverseError(await postField(request, tenantA, parent.id, { name: 'children', type: 'STRING' }), '/data/attributes/name');
  });

  test('not on a reference to a system collection', async ({ request }) => {
    const { child } = await pair(request);
    const users = await call(request, tenantA, 'GET', '/api/collections?filter[name][eq]=users');
    const usersId = String(primaryOf(users)[0]?.id);
    expectInverseError(await postField(request, tenantA, child.id, {
      name: 'owner', type: 'LOOKUP', inverseName: 'ownedChildren', relationships: targetOf(usersId),
    }));
    // Without an inverse name the reference is fine.
    const plain = await postField(request, tenantA, child.id, { name: 'owner', type: 'LOOKUP', relationships: targetOf(usersId) });
    expect(plain.status, show(plain)).toBe(201);
    expect(resourceOf(plain).attributes.inverseName ?? null).toBeNull();
  });
});
