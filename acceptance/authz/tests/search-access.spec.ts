/**
 * P2.32 — search under the caller's authorization (kn-dev spec specs/p2/32-search.md → §9.1, §9.4;
 * R7, R8, C4, C5). Draft contract: not implemented, not runtime evidence. It assumes slice 21's
 * `classification`, `encrypted` and server-only field attributes and slice 24's field enforcement
 * (spec §1, A3, A7). A case fails, rather than skips, if those attributes are named differently.
 *
 * Row predicates have no black-box case here: nothing produces one until slice 25 (spec A2). Its
 * spec adds the owner-scope case; kn-core's `core_search::it` covers the statement until then.
 *
 * Every case searches as a user of a test profile, and proves a value is indexed with an admin
 * search first, so "no hit" cannot pass for a value that was never indexed.
 */
import { expect, test, type APIRequestContext, type PlaywrightWorkerArgs } from '@playwright/test';
import {
  admin, call, createCollection, createProfile, deactivateUser, deleteCollection, eventually,
  grantField, grantObject, grantSystem, patch, post, remove, resourceOf, show, token, userOn,
  type Client,
} from '../support/authz';
import { forSlice } from '../support/slices';

interface Hit {
  readonly id: string;
  readonly attributes?: Record<string, unknown>;
  readonly meta?: Record<string, unknown>;
}

async function hits(request: APIRequestContext, client: Client, text: string): Promise<Hit[]> {
  const reply = await call(request, client, 'GET', `/api/_search?filter[text]=${encodeURIComponent(text)}&page[size]=100`);
  expect(reply.status, show(reply)).toBe(200);
  return reply.body.data as unknown as Hit[];
}

async function indexed(request: APIRequestContext, text: string, id: string): Promise<void> {
  await eventually(`the index holds ${id}`, async () => (await hits(request, admin, text)).some((hit) => hit.id === id));
}

function word(): string {
  return `w${token().replace(/[^a-z0-9]/gi, '').toLowerCase()}`;
}

async function fixture(playwright: PlaywrightWorkerArgs['playwright'], request: APIRequestContext, canRead = true) {
  const collection = await createCollection(request, ['title', 'visible', 'hidden']);
  const profile = await createProfile(request);
  // displayFieldId is a relationship (spec p1/07 C22): `patch` would send it as an attribute.
  const display = await call(request, admin, 'PATCH', `/api/collections/${collection.id}`, {
    data: {
      type: 'collections',
      id: collection.id,
      attributes: {},
      relationships: { displayFieldId: { data: { type: 'fields', id: collection.fieldIds.title } } },
    },
  });
  expect(display.status, show(display)).toBe(200);
  for (const name of ['visible', 'hidden']) {
    const field = await patch(request, admin, 'fields', collection.fieldIds[name]!, { searchable: true });
    expect(field.status, show(field)).toBe(200);
  }
  await grantSystem(request, profile, 'API_ACCESS');
  await grantObject(request, profile, collection.id, { canRead, canCreate: false, canEdit: false });
  const user = await userOn(playwright, request, profile, 'p2/32 search caller');
  return {
    collection, profile, ...user,
    async cleanup() {
      await deactivateUser(request, user.userId);
      await deleteCollection(request, collection.id);
      await remove(request, admin, 'profiles', profile);
    },
  };
}

async function seed(request: APIRequestContext, collection: string, attributes: Record<string, unknown>): Promise<string> {
  const created = await post(request, admin, collection, attributes);
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

test.describe('search under authorization', forSlice('p2/32'), () => {
  test('a collection the caller cannot read gives no hits', async ({ playwright, request }) => {
    const f = await fixture(playwright, request, false);
    try {
      const term = word();
      const control = await createCollection(request, ['title']);
      try {
        const searchable = await patch(request, admin, 'fields', control.fieldIds.title!, { searchable: true });
        expect(searchable.status, show(searchable)).toBe(200);
        await grantObject(request, f.profile, control.id, { canRead: true, canCreate: false, canEdit: false });
        const id = await seed(request, f.collection.name, { title: term });
        const readable = await seed(request, control.name, { title: term });
        await indexed(request, term, id);
        await indexed(request, term, readable);
        await eventually('the caller finds the readable record', async () => (await hits(request, f.client, term)).length > 0);
        expect((await hits(request, f.client, term)).map((hit) => hit.id)).toEqual([readable]);
      } finally { await deleteCollection(request, control.id); }
    } finally { await f.cleanup(); }
  });

  test('a hidden field neither matches nor ranks', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      await grantField(request, f.profile, f.collection.fieldIds.hidden!, 'HIDDEN');
      const [shared, secret] = [word(), word()];
      const plain = await seed(request, f.collection.name, { title: 'plain', visible: shared });
      const loaded = await seed(request, f.collection.name, { title: 'loaded', visible: shared, hidden: `${secret} ${secret}` });
      await indexed(request, secret, loaded);
      await indexed(request, shared, plain);
      await eventually('the field restriction applies', async () => (await hits(request, f.client, secret)).length === 0);
      // The hidden terms must not lift `loaded` above `plain`: both visible fields are equal, so
      // order falls to the tie-break whether or not the query names the hidden word.
      const alone = (await hits(request, f.client, shared)).map((hit) => hit.id);
      const named = (await hits(request, f.client, `${shared} ${secret}`)).map((hit) => hit.id);
      expect(alone.sort()).toEqual([plain, loaded].sort());
      expect((await hits(request, f.client, shared)).map((hit) => hit.id)).toEqual(named);
    } finally { await f.cleanup(); }
  });

  test('hiding a field takes effect with no reindex', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const term = word();
      const id = await seed(request, f.collection.name, { title: 'plain', hidden: term });
      await eventually('the caller finds the value', async () => (await hits(request, f.client, term)).some((hit) => hit.id === id));
      const grant = await grantField(request, f.profile, f.collection.fieldIds.hidden!, 'HIDDEN');
      await eventually('the hidden field stops matching', async () => (await hits(request, f.client, term)).length === 0);
      const removed = await remove(request, admin, 'profile-field-permissions', grant);
      expect(removed.status, show(removed)).toBe(204);
      await eventually('the field matches again', async () => (await hits(request, f.client, term)).some((hit) => hit.id === id));
    } finally { await f.cleanup(); }
  });

  test('a hidden display field labels the hit with its id', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      await grantField(request, f.profile, f.collection.fieldIds.title!, 'HIDDEN');
      const [title, term] = [word(), word()];
      const id = await seed(request, f.collection.name, { title, visible: term });
      await indexed(request, term, id);
      await eventually('the restriction reaches the label', async () =>
        (await hits(request, f.client, term)).some((hit) => hit.id === id && hit.meta?.label === id));
      const hit = (await hits(request, f.client, term)).find((candidate) => candidate.id === id);
      expect(JSON.stringify(hit)).not.toContain(title);
      expect((await hits(request, f.client, title)).map((candidate) => candidate.id)).not.toContain(id);
    } finally { await f.cleanup(); }
  });

  test('protected fields never match', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const control = word();
      const protections: Record<string, unknown>[] = [
        { serverOnly: true }, { encrypted: true }, { classification: 'secret' }, { classification: 'sensitive' },
      ];
      const fieldNames = protections.map((_, index) => `protected${index}`);
      const values: Record<string, string> = {};
      for (const [index, name] of fieldNames.entries()) {
        const made = await post(request, admin, 'fields', {
          collectionId: f.collection.id, name, displayName: name, fieldType: 'STRING', searchable: true, ...protections[index],
        });
        expect(made.status, show(made)).toBe(201);
        values[name] = word();
      }
      const id = await seed(request, f.collection.name, { title: 'plain', visible: control, ...values });
      await indexed(request, control, id);
      for (const value of Object.values(values)) {
        expect(await hits(request, admin, value), `an admin search for a protected value`).toEqual([]);
        expect(await hits(request, f.client, value)).toEqual([]);
      }
    } finally { await f.cleanup(); }
  });

  test('a field protected after indexing stops matching', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const term = word();
      const id = await seed(request, f.collection.name, { title: 'plain', visible: term });
      await indexed(request, term, id);
      const secret = await patch(request, admin, 'fields', f.collection.fieldIds.visible!, { classification: 'secret' });
      expect(secret.status, show(secret)).toBe(200);
      // The purge commits with the definition, so no wait: an admin finds nothing at once.
      expect(await hits(request, admin, term)).toEqual([]);
      expect(await hits(request, f.client, term)).toEqual([]);
    } finally { await f.cleanup(); }
  });

  test('a protected display field labels the hit with its id', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const secret = await patch(request, admin, 'fields', f.collection.fieldIds.title!, { classification: 'secret' });
      expect(secret.status, show(secret)).toBe(200);
      const [title, term] = [word(), word()];
      const id = await seed(request, f.collection.name, { title, visible: term });
      await indexed(request, term, id);
      for (const client of [admin, f.client]) {
        const hit = (await hits(request, client, term)).find((candidate) => candidate.id === id);
        expect(hit?.meta?.label).toBe(id);
        expect(JSON.stringify(hit)).not.toContain(title);
      }
    } finally { await f.cleanup(); }
  });

  test('index status and reindex need CUSTOMIZE_APPLICATION', async ({ playwright, request }) => {
    const f = await fixture(playwright, request);
    try {
      const status = await call(request, f.client, 'GET', '/api/admin/search-indexes');
      expect(status.status, show(status)).toBe(403);
      const started = await call(request, f.client, 'POST', '/api/admin/search-reindexes', {
        data: { type: 'search-reindexes', attributes: {} },
      });
      expect(started.status, show(started)).toBe(403);
    } finally { await f.cleanup(); }
  });
});
