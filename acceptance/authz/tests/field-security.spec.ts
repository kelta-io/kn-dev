/**
 * P2.24 executable contract.
 * A<n> in a case name's comment is the fixture of specs/p2/24-field-security-contract.md §10.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import { Socket } from '../../platform/support/realtime';
import {
  admin, call, collectionId, createCollection, createProfile, deactivateUser, deleteCollection, errorsOf,
  eventually, expectError, grantField, grantObject, grantSystem, isRecord, mePermissions, patch, post, remove,
  resourceOf, resourcesOf, show, token, userOn, type ApiResult, type Client,
} from '../support/authz';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

/** A reply's bytes, less the one value that differs per request. */
function bytes(body: unknown): string {
  return JSON.stringify(body, (key, value: unknown) => (key === 'requestId' ? undefined : value));
}

interface Options {
  /** The caller's object grant; default read, create and edit. */
  readonly crud?: Parameters<typeof grantObject>[3];
  /** Further system permissions. */
  readonly system?: readonly string[];
  /** Further attributes of the seeded record. */
  readonly seed?: Readonly<Record<string, unknown>>;
  /** Runs before the caller signs in: fields and grants the case needs. */
  readonly before?: (collection: Awaited<ReturnType<typeof createCollection>>, profile: string) => Promise<void>;
}

async function fixture(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, options: Options = {}) {
  const collection = await createCollection(request, ['title', 'hidden', 'fixed']);
  const profile = await createProfile(request);
  let userId: string | undefined;
  try {
    await grantSystem(request, profile, 'API_ACCESS');
    for (const permission of options.system ?? []) await grantSystem(request, profile, permission);
    await grantObject(request, profile, collection.id, options.crud ?? { canRead: true, canCreate: true, canEdit: true });
    await grantField(request, profile, collection.fieldIds.hidden!, 'HIDDEN');
    const readOnly = await grantField(request, profile, collection.fieldIds.fixed!, 'READ_ONLY');
    await options.before?.(collection, profile);
    const user = await userOn(playwright, request, profile, 'p2/24 field-security caller');
    userId = user.userId;
    // The report leaves out a collection the caller cannot read, so a write-only caller waits on a refusal.
    await eventually('field restrictions reach the caller', async () => {
      if (options.crud !== undefined && options.crud.canRead !== true) {
        return (await post(request, user.client, collection.name, { hidden: 'must-not-exist' })).status === 403;
      }
      const fields = (await mePermissions(request, user.client)).fieldPermissions[collection.name];
      return fields?.hidden === 'HIDDEN' && fields.fixed === 'READ_ONLY';
    });
    const seeded = await post(request, admin, collection.name, { title: 'control', hidden: 'private-control', fixed: 'fixed-control', ...options.seed });
    expect(seeded.status, show(seeded)).toBe(201);
    return {
      collection, profile, ...user, readOnly, id: resourceOf(seeded).id,
      async cleanup() {
        await deactivateUser(request, user.userId);
        await deleteCollection(request, collection.id);
        await remove(request, admin, 'profiles', profile);
      },
    };
  } catch (error) {
    if (userId !== undefined) await deactivateUser(request, userId);
    await deleteCollection(request, collection.id);
    await remove(request, admin, 'profiles', profile);
    throw error;
  }
}

test.describe('field security', forSlice('p2/24'), () => {
  test('hidden attributes are omitted on get, list and sparse reads while read-only remains readable', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const base = `/api/${f.collection.name}`;
      for (const path of [`${base}/${f.id}`, base, `${base}?fields[${f.collection.name}]=title,hidden,fixed`]) {
        const reply = await call(request, f.client, 'GET', path);
        expect(reply.status, show(reply)).toBe(200);
        const data = Array.isArray(reply.body.data) ? reply.body.data : [reply.body.data];
        expect(data.length).toBeGreaterThan(0);
        for (const row of data) {
          expect(row.attributes).not.toHaveProperty('hidden');
          expect(row.attributes).toMatchObject({ title: 'control', fixed: 'fixed-control' });
        }
      }
      const control = await call(request, admin, 'GET', `${base}/${f.id}`);
      expect(control.status, show(control)).toBe(200);
      expect(resourceOf(control).attributes.hidden).toBe('private-control');
    } finally { await f.cleanup(); }
  });

  test('a patch containing a hidden or read-only field fails as a whole', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const allowed = await patch(request, f.client, f.collection.name, f.id, { title: 'allowed-control' });
      expect(allowed.status, show(allowed)).toBe(200);
      expect(resourceOf(allowed).attributes).toMatchObject({ title: 'allowed-control', fixed: 'fixed-control' });
      expect(resourceOf(allowed).attributes).not.toHaveProperty('hidden');
      for (const key of ['hidden', 'fixed']) {
        const reply = await patch(request, f.client, f.collection.name, f.id, { title: 'must-not-commit', [key]: 'forbidden' });
        expect(reply.status, show(reply)).toBe(403);
        expect(reply.body).not.toHaveProperty('data');
        const stored = await call(request, admin, 'GET', `/api/${f.collection.name}/${f.id}`);
        expect(stored.status, show(stored)).toBe(200);
        expect(resourceOf(stored).attributes).toMatchObject({ title: 'allowed-control', hidden: 'private-control', fixed: 'fixed-control' });
      }
    } finally { await f.cleanup(); }
  });

  test('a create containing a restricted field never commits its allowed sibling', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const allowed = await post(request, f.client, f.collection.name, { title: 'allowed-create' });
      expect(allowed.status, show(allowed)).toBe(201);
      expect(resourceOf(allowed).attributes.title).toBe('allowed-create');
      expect(resourceOf(allowed).attributes).not.toHaveProperty('hidden');
      const created = await post(request, f.client, f.collection.name, { title: 'must-not-exist', fixed: 'forbidden' });
      expect(created.status, show(created)).toBe(403);
      const listed = await call(request, admin, 'GET', `/api/${f.collection.name}?filter[title][eq]=must-not-exist`);
      expect(listed.status, show(listed)).toBe(200);
      expect(listed.body.data).toEqual([]);
    } finally { await f.cleanup(); }
  });

  test('hidden predicates and sort directions are uniformly refused before values are evaluated', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      for (const query of ['filter[hidden][eq]=private-control', 'filter[hidden][eq]=does-not-match', 'sort=hidden', 'sort=-hidden']) {
        const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}?${query}`);
        expect(reply.status, show(reply)).toBe(403);
        expect(reply.body).not.toHaveProperty('data');
        expect(JSON.stringify(reply.body)).not.toContain('private-control');
      }
      const readable = await call(request, f.client, 'GET', `/api/${f.collection.name}?filter[fixed][eq]=fixed-control`);
      expect(readable.status, show(readable)).toBe(200);
      expect(Array.isArray(readable.body.data) ? readable.body.data.length : -1).toBe(1);
    } finally { await f.cleanup(); }
  });

  test('a field grant change affects the current caller without a new login', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const before = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect(before.status, show(before)).toBe(200);
      expect(resourceOf(before).attributes.fixed).toBe('fixed-control');
      const changed = await patch(request, admin, 'profile-field-permissions', f.readOnly, { visibility: 'HIDDEN' });
      expect(changed.status, show(changed)).toBe(200);
      // A17, contract §4 P5: the first read after the commit is projected or 503, never the old set.
      const first = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect([200, 503], show(first)).toContain(first.status);
      if (first.status === 200) expect(resourceOf(first).attributes).not.toHaveProperty('fixed');
      await eventually('changed field projection is served', async () => {
        const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
        expect([200, 503], show(reply)).toContain(reply.status);
        if (reply.status === 200) expect(resourceOf(reply).attributes).not.toHaveProperty('fixed');
        return reply.status === 200;
      });
    } finally { await f.cleanup(); }
  });

  test('hidden predicates answer the same bytes for a match, a miss and an ill-typed query', async ({ playwright, request }) => {
    // A1, A2
    const f = await fixture(playwright, request);
    try {
      const base = `/api/${f.collection.name}`;
      const match = await call(request, f.client, 'GET', `${base}?filter[hidden][eq]=private-control`);
      const miss = await call(request, f.client, 'GET', `${base}?filter[hidden][eq]=does-not-match`);
      expectError(match, 403, 'FORBIDDEN');
      expect(bytes(miss.body)).toBe(bytes(match.body));
      expect(parameterOf(match)).toBe('filter[hidden][eq]');
      expectError(await call(request, f.client, 'GET', `${base}?filter[hidden][nosuchop]=x`), 403, 'FORBIDDEN');
      expectError(await call(request, f.client, 'GET', `${base}?filter[nosuchfield][eq]=x`), 400, 'INVALID_QUERY');
    } finally { await f.cleanup(); }
  });

  test('aggregates refuse hidden inputs and keep read-only ones', async ({ playwright, request }) => {
    // A3
    const f = await fixture(playwright, request);
    try {
      const base = `/api/${f.collection.name}/_aggregate`;
      for (const query of ['groupBy=hidden', 'minOf=hidden', 'maxOf=hidden', 'filter[hidden][eq]=private-control']) {
        const reply = await call(request, f.client, 'GET', `${base}?${query}`);
        expectError(reply, 403, 'FORBIDDEN');
        expect(reply.body).not.toHaveProperty('data');
      }
      const readable = await call(request, f.client, 'GET', `${base}?groupBy=fixed`);
      expect(readable.status, show(readable)).toBe(200);
    } finally { await f.cleanup(); }
  });

  test('a caller without READ gets a structural write response and one refusal for every other name', async ({ playwright, request }) => {
    // A4, A5, R11
    const f = await fixture(playwright, request, {
      crud: { canCreate: true, canEdit: true },
      before: async (collection) => {
        const computed = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'computed', displayName: 'Computed', fieldType: 'FORMULA',
          formula: { expression: "title + '!'", returnType: 'TEXT' },
        });
        expect(computed.status, show(computed)).toBe(201);
        const fixedOnce = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'fixedOnce', displayName: 'Fixed once', fieldType: 'STRING', immutable: true,
        });
        expect(fixedOnce.status, show(fixedOnce)).toBe(201);
      },
    });
    try {
      const created = await post(request, f.client, f.collection.name, { title: 'write-only' });
      expect(created.status, show(created)).toBe(201);
      expectStructural(created);
      const edited = await patch(request, f.client, f.collection.name, f.id, { title: 'write-only-edit' });
      expect(edited.status, show(edited)).toBe(200);
      expectStructural(edited);
      const details = new Set<string>();
      for (const key of ['hidden', 'fixed', 'nosuchattribute', 'createdAt', 'computed']) {
        const reply = await post(request, f.client, f.collection.name, { title: 'must-not-exist', [key]: 'x' });
        expectError(reply, 403, 'FORBIDDEN');
        expect(errorsOf(reply)[0]?.source?.pointer).toBe(`/data/attributes/${key}`);
        details.add(String(errorsOf(reply)[0]?.detail));
      }
      expect(details.size).toBe(1);
      expectError(await patch(request, f.client, f.collection.name, f.id, { fixedOnce: 'a guess' }), 403, 'FORBIDDEN');
    } finally { await f.cleanup(); }
  });

  test('hidden relationships vanish in both directions and traversal is refused', async ({ playwright, request }) => {
    // A6, A7, A8
    const parent = await createCollection(request, ['label', 'parentSecret']);
    const f = await fixture(playwright, request, {
      before: async (child, profile) => {
        await grantObject(request, profile, parent.id, { canRead: true });
        await grantField(request, profile, parent.fieldIds.parentSecret!, 'HIDDEN');
        const link = await post(request, admin, 'fields', {
          collectionId: child.id, name: 'owner', displayName: 'Owner', fieldType: 'LOOKUP',
          referenceCollectionId: parent.id, inverseName: 'members',
        });
        expect(link.status, show(link)).toBe(201);
        await grantField(request, profile, resourceOf(link).id, 'HIDDEN');
        const open = await post(request, admin, 'fields', {
          collectionId: child.id, name: 'seenOwner', displayName: 'Seen', fieldType: 'LOOKUP',
          referenceCollectionId: parent.id, inverseName: 'seenMembers',
        });
        expect(open.status, show(open)).toBe(201);
      },
    });
    try {
      const made = await post(request, admin, parent.name, { label: 'a parent', parentSecret: 'parent-private' });
      expect(made.status, show(made)).toBe(201);
      const parentId = resourceOf(made).id;
      for (const name of ['owner', 'seenOwner']) {
        const linked = await call(request, admin, 'PATCH', `/api/${f.collection.name}/${f.id}`, {
          data: { type: f.collection.name, id: f.id, relationships: { [name]: { data: { type: parent.name, id: parentId } } } },
        });
        expect(linked.status, show(linked)).toBe(200);
      }
      const child = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}?include=seenOwner`);
      expect(child.status, show(child)).toBe(200);
      expect(relationsOf(child)).not.toContain('owner');
      expect(JSON.stringify(child.body)).not.toContain('parent-private');
      const fromParent = await call(request, f.client, 'GET', `/api/${parent.name}/${parentId}`);
      expect(fromParent.status, show(fromParent)).toBe(200);
      const relations = relationsOf(fromParent);
      expect(relations).toContain('seenMembers');
      expect(relations).not.toContain('members');
      for (const [path, parameter] of [
        [`/api/${f.collection.name}/${f.id}?include=owner`, 'include'],
        [`/api/${parent.name}/${parentId}?include=members`, 'include'],
        [`/api/${parent.name}/${parentId}?include=seenMembers.owner`, 'include'],
        [`/api/${f.collection.name}?filter[owner][eq]=${parentId}`, `filter[owner][eq]`],
      ] as const) {
        const reply = await call(request, f.client, 'GET', path);
        expectError(reply, 403, 'FORBIDDEN');
        expect(parameterOf(reply)).toBe(parameter);
      }
      const written = await call(request, f.client, 'PATCH', `/api/${f.collection.name}/${f.id}`, {
        data: { type: f.collection.name, id: f.id, relationships: { owner: { data: null } } },
      });
      expectError(written, 403, 'FORBIDDEN');
      expect(errorsOf(written)[0]?.source?.pointer).toBe('/data/relationships/owner');
    } finally {
      await f.cleanup();
      await deleteCollection(request, parent.id);
    }
  });

  test('sending the stored, a null or a different value is the same refusal', async ({ playwright, request }) => {
    // A9, A10
    const f = await fixture(playwright, request);
    try {
      for (const [key, stored] of [['hidden', 'private-control'], ['fixed', 'fixed-control']] as const) {
        const replies = [];
        for (const value of [stored, null, 'different']) {
          replies.push(await patch(request, f.client, f.collection.name, f.id, { [key]: value }));
        }
        for (const reply of replies) {
          expectError(reply, 403, 'FORBIDDEN');
          expect(bytes(reply.body)).toBe(bytes(replies[0]?.body));
        }
        const missing = await patch(request, f.client, f.collection.name, wire('rec', '019a3d6e-5f00-7c3a-9b1e-4d2f8a6c0000'), { [key]: 'x' });
        expectError(missing, 403, 'FORBIDDEN');
      }
    } finally { await f.cleanup(); }
  });

  test('a required field the caller may not write refuses the create without naming it', async ({ playwright, request }) => {
    // A11
    const f = await fixture(playwright, request, {
      before: async (collection, profile) => {
        const required = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'mandatory', displayName: 'Mandatory', fieldType: 'STRING', required: true,
        });
        expect(required.status, show(required)).toBe(201);
        await grantField(request, profile, resourceOf(required).id, 'HIDDEN');
      },
      seed: { mandatory: 'private-mandatory' },
    });
    try {
      const reply = await post(request, f.client, f.collection.name, { title: 'must-not-exist' });
      expectError(reply, 403, 'FORBIDDEN');
      expect(errorsOf(reply)[0]?.source).toBeUndefined();
      expect(JSON.stringify(reply.body)).not.toContain('mandatory');
    } finally { await f.cleanup(); }
  });

  test('a system-maintained value is refused whatever it is and whoever sends it', async ({ playwright, request }) => {
    // A12, Q3
    const f = await fixture(playwright, request, {
      before: async (collection, profile) => {
        for (const name of ['stamp', 'hiddenStamp']) {
          const field = await post(request, admin, 'fields', {
            collectionId: collection.id, name, displayName: name, fieldType: 'STRING', systemMaintained: true,
          });
          expect(field.status, show(field)).toBe(201);
          if (name === 'hiddenStamp') await grantField(request, profile, resourceOf(field).id, 'HIDDEN');
        }
      },
    });
    try {
      const read = await call(request, admin, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect(read.status, show(read)).toBe(200);
      const equal = resourceOf(read).attributes.stamp ?? null;
      for (const client of [admin, f.client]) {
        for (const value of [null, equal, 'different']) {
          expectError(await post(request, client, f.collection.name, { title: 'must-not-exist', stamp: value }), 400, 'systemMaintained', 'stamp');
          expectError(await patch(request, client, f.collection.name, f.id, { stamp: value }), 400, 'systemMaintained', 'stamp');
        }
      }
      expectError(await patch(request, f.client, f.collection.name, f.id, { hiddenStamp: null }), 403, 'FORBIDDEN');
      const stored = await call(request, admin, 'GET', `/api/${f.collection.name}?filter[title][eq]=must-not-exist`);
      expect(resourcesOf(stored)).toEqual([]);
    } finally { await f.cleanup(); }
  });

  test('a formula over a hidden input is absent, directly and through another formula', async ({ playwright, request }) => {
    // A13
    const f = await fixture(playwright, request, {
      before: async (collection) => {
        for (const [name, expression] of [['leak', "hidden + '!'"], ['leakAgain', "leak + '?'"], ['open', "title + '!'"]] as const) {
          const field = await post(request, admin, 'fields', {
            collectionId: collection.id, name, displayName: name, fieldType: 'FORMULA', formula: { expression, returnType: 'TEXT' },
          });
          expect(field.status, show(field)).toBe(201);
        }
      },
    });
    try {
      const reply = await call(request, f.client, 'GET', `/api/${f.collection.name}/${f.id}`);
      expect(reply.status, show(reply)).toBe(200);
      const body = JSON.stringify(reply.body);
      expect(resourceOf(reply).attributes).toHaveProperty('open');
      for (const name of ['leak', 'leakAgain']) expect(resourceOf(reply).attributes).not.toHaveProperty(name);
      expect(body).not.toContain('private-control');
      for (const query of ['filter[leak][eq]=private-control!', 'sort=leakAgain']) {
        expectError(await call(request, f.client, 'GET', `/api/${f.collection.name}?${query}`), 403, 'FORBIDDEN');
      }
    } finally { await f.cleanup(); }
  });

  test('definitions leave a hidden field out unless the caller governs field grants', async ({ playwright, request }) => {
    // A14, C6
    const definitions = await collectionId(request, 'collections');
    const fields = await collectionId(request, 'fields');
    const f = await fixture(playwright, request, {
      before: async (_collection, profile) => {
        await grantObject(request, profile, definitions, { canRead: true });
        await grantObject(request, profile, fields, { canRead: true });
      },
    });
    try {
      const path = `/api/collection-definitions/${f.collection.name}?include=fieldRecords`;
      const view = await call(request, f.client, 'GET', path);
      const whole = await call(request, admin, 'GET', path);
      expect(view.status, show(view)).toBe(200);
      expect(whole.status, show(whole)).toBe(200);
      expect(JSON.stringify(view.body)).not.toContain('"hidden"');
      expect(JSON.stringify(whole.body)).toContain('"hidden"');
      expect(resourceOf(view).attributes.schemaHash).not.toBe(resourceOf(whole).attributes.schemaHash);
      const rows = await call(request, f.client, 'GET', `/api/fields?filter[collectionId][eq]=${f.collection.id}`);
      expect(rows.status, show(rows)).toBe(200);
      const names = resourcesOf(rows).map((row) => row.attributes.name);
      expect(names).toContain('fixed');
      expect(names).not.toContain('hidden');
    } finally { await f.cleanup(); }
  });

  test('a collection read outside the scope takes no field grant', async ({ request }) => {
    // A15, R13
    const profile = await createProfile(request);
    try {
      for (const [name, attribute] of [['profile-field-permissions', 'visibility'], ['message-templates', 'subject'], ['global-picklists', 'values']] as const) {
        const target = await collectionId(request, name);
        const rows = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${target}&filter[name][eq]=${attribute}`);
        expect(rows.status, show(rows)).toBe(200);
        const field = resourcesOf(rows)[0];
        expect(field, show(rows)).toBeDefined();
        const refused = await post(request, admin, 'profile-field-permissions', { profileId: profile, fieldId: field!.id, visibility: 'HIDDEN' });
        expectError(refused, 400, 'fieldGrantsClosed');
      }
    } finally { await remove(request, admin, 'profiles', profile); }
  });

  test('a customizer cannot change a field hidden from it', async ({ playwright, request }) => {
    // A16
    const fields = await collectionId(request, 'fields');
    const definitions = await collectionId(request, 'collections');
    const fieldTypes = await collectionId(request, 'field-types');
    const f = await fixture(playwright, request, {
      system: ['CUSTOMIZE_APPLICATION', 'VIEW_SETUP'],
      before: async (_collection, profile) => {
        // The `fields` hooks read types and global picklists: a customizer needs READ on them (§7).
        await grantObject(request, profile, fieldTypes, { canRead: true });
        await grantObject(request, profile, fields, { canRead: true, canCreate: true, canEdit: true });
        await grantObject(request, profile, definitions, { canRead: true, canEdit: true });
      },
    });
    try {
      expectError(await patch(request, f.client, 'fields', f.collection.fieldIds.hidden!, { uniqueConstraint: true }), 403, 'FORBIDDEN');
      expectError(await patch(request, f.client, 'collections', f.collection.id, { uniqueConstraints: [{ fields: ['title', 'hidden'] }] }), 403, 'FORBIDDEN');
      for (const key of ['private-control', 'no-such-option']) {
        const probe = await post(request, f.client, 'fields', {
          collectionId: f.collection.id, name: 'probe', displayName: 'Probe', fieldType: 'PICKLIST',
          picklist: { values: [{ value: 'x' }], dependency: { field: 'hidden', mapping: { [key]: ['x'] } } },
        });
        expectError(probe, 403, 'FORBIDDEN');
      }
      const visible = await patch(request, f.client, 'fields', f.collection.fieldIds.title!, { description: 'a customizer may edit this' });
      expect(visible.status, show(visible)).toBe(200);
    } finally { await f.cleanup(); }
  });

  test('the other member of a key with a hidden member cannot test it', async ({ playwright, request }) => {
    // A18: the admin seeds equal hidden values, because a null member never conflicts
    const f = await fixture(playwright, request, {
      before: async (collection) => {
        const unique = await patch(request, admin, 'collections', collection.id, { uniqueConstraints: [{ fields: ['title', 'hidden'] }] });
        expect(unique.status, show(unique)).toBe(200);
      },
    });
    try {
      const other = await post(request, admin, f.collection.name, { title: 'other', hidden: 'private-control' });
      expect(other.status, show(other)).toBe(201);
      const conflict = await patch(request, f.client, f.collection.name, resourceOf(other).id, { title: 'control' });
      const free = await patch(request, f.client, f.collection.name, resourceOf(other).id, { title: 'free' });
      expectError(conflict, 403, 'FORBIDDEN');
      expectError(free, 403, 'FORBIDDEN');
      expect(bytes(conflict.body)).toBe(bytes(free.body));
    } finally { await f.cleanup(); }
  });

  test('an update only of hidden fields does not reach a restricted subscriber', async ({ playwright, request }) => {
    // A19, R10
    const f = await fixture(playwright, request);
    const socket = await Socket.subscribed(f.client.base, f.client.token!, f.collection.name);
    try {
      const unseen = await patch(request, admin, f.collection.name, f.id, { hidden: 'changed-private' });
      expect(unseen.status, show(unseen)).toBe(200);
      const barrier = await post(request, admin, f.collection.name, { title: 'barrier' });
      expect(barrier.status, show(barrier)).toBe(201);
      await socket.next('the later visible event', (m) => m.type === 'record.changed' && m.recordId === resourceOf(barrier).id);
      expect(socket.received((m) => m.type === 'record.changed' && m.recordId === f.id)).toHaveLength(0);
      const seen = await patch(request, admin, f.collection.name, f.id, { title: 'visible-change' });
      expect(seen.status, show(seen)).toBe(200);
      const event = await socket.next('the visible update', (m) => m.type === 'record.changed' && m.recordId === f.id);
      expect(Object.keys(event).sort()).toEqual(['changeType', 'collection', 'recordId', 'timestamp', 'type']);
    } finally {
      socket.close();
      await f.cleanup();
    }
  });

  test('a caller who cannot read updatedAt gets no ETag and no precondition', async ({ playwright, request }) => {
    // A20, R12
    const f = await fixture(playwright, request, {
      crud: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
      before: async (collection, profile) => {
        const rows = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${collection.id}&filter[name][eq]=updatedAt`);
        expect(rows.status, show(rows)).toBe(200);
        const updatedAt = resourcesOf(rows)[0];
        expect(updatedAt, show(rows)).toBeDefined();
        await grantField(request, profile, updatedAt!.id, 'HIDDEN');
      },
    });
    try {
      const headers = auth(f.client);
      const url = `${f.client.base}/api/${f.collection.name}/${f.id}`;
      const adminEtag = (await request.get(`${admin.base}/api/${f.collection.name}/${f.id}`, { headers: auth(admin) })).headers().etag ?? '';
      expect(adminEtag).not.toBe('');
      const read = await request.get(url, { headers });
      expect(read.status()).toBe(200);
      expect(read.headers().etag).toBeUndefined();
      expect((await request.get(url, { headers: { ...headers, 'If-None-Match': adminEtag } })).status()).toBe(200);
      const write = (extra: Record<string, string>) => request.patch(url, {
        headers: { ...headers, ...extra, 'Content-Type': 'application/vnd.api+json' },
        data: { data: { type: f.collection.name, id: f.id, attributes: { title: 'guarded' } } },
      });
      expect((await write({ 'If-Match': adminEtag })).status()).toBe(403);
      expect((await write({ 'If-Match': '"guess"' })).status()).toBe(403);
      expect((await write({})).status()).toBe(200);
      expect((await request.delete(url, { headers: { ...headers, 'If-Match': adminEtag } })).status()).toBe(403);
    } finally { await f.cleanup(); }
  });

  test('a dependent picklist cannot probe a hidden controller', async ({ playwright, request }) => {
    // A22, write closure
    const definitions = await collectionId(request, 'collections');
    const fields = await collectionId(request, 'fields');
    let dependentId = '';
    const f = await fixture(playwright, request, {
      before: async (collection, profile) => {
        await grantObject(request, profile, definitions, { canRead: true });
        await grantObject(request, profile, fields, { canRead: true });
        const controller = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'controller', displayName: 'Controller', fieldType: 'PICKLIST',
          picklist: { values: [{ value: 'red' }, { value: 'blue' }] },
        });
        expect(controller.status, show(controller)).toBe(201);
        await grantField(request, profile, resourceOf(controller).id, 'HIDDEN');
        const dependent = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'dependent', displayName: 'Dependent', fieldType: 'PICKLIST',
          picklist: {
            values: [{ value: 'warm' }, { value: 'cold' }],
            dependency: { field: 'controller', mapping: { red: ['warm'], blue: ['cold'] } },
          },
        });
        expect(dependent.status, show(dependent)).toBe(201);
        dependentId = resourceOf(dependent).id;
      },
    });
    try {
      const set = await patch(request, admin, f.collection.name, f.id, { controller: 'red' });
      expect(set.status, show(set)).toBe(200);
      const replies = [];
      for (const value of ['warm', 'cold']) replies.push(await patch(request, f.client, f.collection.name, f.id, { dependent: value }));
      for (const reply of replies) expectError(reply, 403, 'FORBIDDEN');
      expect(bytes(replies[0]?.body)).toBe(bytes(replies[1]?.body));
      const view = await call(request, f.client, 'GET', `/api/collection-definitions/${f.collection.name}`);
      expect(view.status, show(view)).toBe(200);
      expect(JSON.stringify(view.body)).not.toContain('mapping');
      expect((await call(request, f.client, 'GET', `/api/fields/${dependentId}`)).status).toBe(404);
    } finally { await f.cleanup(); }
  });

  test('a controller cannot probe a hidden dependent', async ({ playwright, request }) => {
    // A22, the other direction
    const f = await fixture(playwright, request, {
      before: async (collection, profile) => {
        const controller = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'controller', displayName: 'Controller', fieldType: 'PICKLIST',
          picklist: { values: [{ value: 'red' }, { value: 'blue' }] },
        });
        expect(controller.status, show(controller)).toBe(201);
        const dependent = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'dependent', displayName: 'Dependent', fieldType: 'PICKLIST',
          picklist: {
            values: [{ value: 'warm' }, { value: 'cold' }],
            dependency: { field: 'controller', mapping: { red: ['warm'], blue: ['cold'] } },
          },
        });
        expect(dependent.status, show(dependent)).toBe(201);
        await grantField(request, profile, resourceOf(dependent).id, 'HIDDEN');
      },
    });
    try {
      const set = await patch(request, admin, f.collection.name, f.id, { controller: 'red', dependent: 'warm' });
      expect(set.status, show(set)).toBe(200);
      const replies = [];
      for (const value of ['red', 'blue']) replies.push(await patch(request, f.client, f.collection.name, f.id, { controller: value }));
      for (const reply of replies) expectError(reply, 403, 'FORBIDDEN');
      expect(bytes(replies[0]?.body)).toBe(bytes(replies[1]?.body));
    } finally { await f.cleanup(); }
  });

  test('a record cannot be found by a hidden display field', async ({ playwright, request }) => {
    // A24
    const f = await fixture(playwright, request, {
      before: async (collection, profile) => {
        const key = await post(request, admin, 'fields', {
          collectionId: collection.id, name: 'code', displayName: 'Code', fieldType: 'STRING', required: true, uniqueConstraint: true,
        });
        expect(key.status, show(key)).toBe(201);
        await grantField(request, profile, resourceOf(key).id, 'HIDDEN');
        const display = await call(request, admin, 'PATCH', `/api/collections/${collection.id}`, {
          data: { type: 'collections', id: collection.id, relationships: { displayFieldId: { data: { type: 'fields', id: resourceOf(key).id } } } },
        });
        expect(display.status, show(display)).toBe(200);
      },
      seed: { code: 'private-code' },
    });
    try {
      const control = await call(request, admin, 'GET', `/api/${f.collection.name}/private-code`);
      expect(control.status, show(control)).toBe(200);
      const found = await call(request, f.client, 'GET', `/api/${f.collection.name}/private-code`);
      const missed = await call(request, f.client, 'GET', `/api/${f.collection.name}/no-such-code`);
      expect(found.status, show(found)).toBe(404);
      expect(missed.status, show(missed)).toBe(404);
    } finally { await f.cleanup(); }
  });

  test('a field a system validator reads can be hidden and then cannot be tested', async ({ playwright, request }) => {
    // A25, stored-value closure
    const users = await collectionId(request, 'users');
    const found = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${users}&filter[name][eq]=email`);
    expect(found.status, show(found)).toBe(200);
    const email = resourcesOf(found)[0];
    expect(email, show(found)).toBeDefined();
    const f = await fixture(playwright, request, {
      system: ['MANAGE_USERS'],
      before: async (_collection, profile) => {
        await grantObject(request, profile, users, { canRead: true, canEdit: true });
        await grantField(request, profile, email!.id, 'HIDDEN');
      },
    });
    try {
      const otherEmail = `acc-p224-${token()}@example.com`;
      const other = await post(request, admin, 'users', { email: otherEmail, userType: 'INTERNAL', status: 'ACTIVE', profileId: f.profile });
      expect(other.status, show(other)).toBe(201);
      try {
        const taken = await patch(request, f.client, 'users', f.userId, { username: otherEmail });
        const free = await patch(request, f.client, 'users', f.userId, { username: 'no.such.user@example.com' });
        expectError(taken, 403, 'FORBIDDEN');
        expectError(free, 403, 'FORBIDDEN');
        expect(bytes(taken.body)).toBe(bytes(free.body));
      } finally { await deactivateUser(request, resourceOf(other).id); }
    } finally { await f.cleanup(); }
  });

  test('hiding a copied field takes away the email log', async ({ playwright, request }) => {
    // A26, R15
    const users = await collectionId(request, 'users');
    const found = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${users}&filter[name][eq]=email`);
    expect(found.status, show(found)).toBe(200);
    const email = resourcesOf(found)[0];
    expect(email, show(found)).toBeDefined();
    const f = await fixture(playwright, request, { system: ['VIEW_EMAIL_LOG'] });
    try {
      const log = '/api/notify/email-messages';
      const before = await call(request, f.client, 'GET', log);
      expect(before.status, show(before)).toBe(200);
      await grantField(request, f.profile, email!.id, 'HIDDEN');
      const first = await call(request, f.client, 'GET', log);
      expect([403, 503], show(first)).toContain(first.status);
      expect((await mePermissions(request, f.client)).systemPermissions.VIEW_EMAIL_LOG).not.toBe(true);
    } finally { await f.cleanup(); }
  });

  test('the history of a hidden field\'s definition row is closed', async ({ playwright, request }) => {
    // A23, D3
    const fields = await collectionId(request, 'fields');
    const f = await fixture(playwright, request, {
      system: ['VIEW_SETUP'],
      before: async (_collection, profile) => { await grantObject(request, profile, fields, { canRead: true }); },
    });
    try {
      const secret = 'default-private-value';
      const row = `/api/fields/${f.collection.fieldIds.hidden}`;
      const edited = await patch(request, admin, 'fields', f.collection.fieldIds.hidden!, { defaultValue: secret });
      expect(edited.status, show(edited)).toBe(200);
      for (const path of [row, `${row}/_history`, `${row}/_history/1`, `${row}/_diff?fromVersion=1&toVersion=2`]) {
        const reply = await call(request, f.client, 'GET', path);
        expect(reply.status, show(reply)).toBe(404);
        expect(JSON.stringify(reply.body)).not.toContain(secret);
      }
    } finally { await f.cleanup(); }
  });

  test('history omits a hidden attribute and a restricted caller cannot revert', async ({ playwright, request }) => {
    // A21, R10
    const definitions = await collectionId(request, 'collections');
    const found = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${definitions}&filter[name][eq]=description`);
    expect(found.status, show(found)).toBe(200);
    const description = resourcesOf(found)[0];
    expect(description, show(found)).toBeDefined();
    const f = await fixture(playwright, request, {
      system: ['VIEW_SETUP', 'CUSTOMIZE_APPLICATION'],
      before: async (_collection, profile) => {
        await grantObject(request, profile, definitions, { canRead: true, canEdit: true });
        await grantField(request, profile, description!.id, 'HIDDEN');
      },
    });
    try {
      const secret = 'history-private-description';
      const edited = await patch(request, admin, 'collections', f.collection.id, { description: secret });
      expect(edited.status, show(edited)).toBe(200);
      const path = `/api/collections/${f.collection.id}`;
      const history = await call(request, f.client, 'GET', `${path}/_history`);
      expect(history.status, show(history)).toBe(200);
      expect(JSON.stringify(history.body)).not.toContain(secret);
      expect(JSON.stringify(history.body)).not.toContain('"description"');
      const reverted = await call(request, f.client, 'POST', `${path}/_revert`, { data: { type: 'metadata-reverts', attributes: { version: 1 } } });
      expectError(reverted, 403, 'FORBIDDEN');
      const stored = await call(request, admin, 'GET', path);
      expect(resourceOf(stored).attributes.description).toBe(secret);
    } finally { await f.cleanup(); }
  });
});

function expectStructural(reply: ApiResult): void {
  const data = reply.body.data;
  expect(isRecord(data), show(reply)).toBe(true);
  if (!isRecord(data)) return;
  expect(Object.keys(data).sort()).toEqual(['id', 'links', 'type']);
}

/** The `source.parameter` of the first error: `ApiError` types only `pointer`. */
function parameterOf(reply: ApiResult): unknown {
  const errors = reply.body.errors;
  const first: unknown = Array.isArray(errors) ? errors[0] : undefined;
  return isRecord(first) && isRecord(first.source) ? first.source.parameter : undefined;
}

function relationsOf(reply: ApiResult): string[] {
  const data = reply.body.data;
  return isRecord(data) && isRecord(data.relationships) ? Object.keys(data.relationships) : [];
}

function auth(client: Client): Record<string, string> {
  return { Accept: 'application/vnd.api+json', Authorization: `Bearer ${client.token}` };
}
