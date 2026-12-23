/**
 * P8.23 related lists are opted into (specs/p8/23-record-page-work-surface.md, R1-R3, R6).
 *
 * A collection's `relatedLists` names the reference fields of other collections that its default
 * record page draws, with their columns and order. A save is refused at the member's pointer, and
 * the named field and collection are restrict edges of the config graph.
 */
import { expect, test } from '@playwright/test';
import {
  call,
  createUserCollection,
  definitionOf,
  deleteCollection,
  errorAtPointer,
  patch,
  show,
  targetOf,
  tenantA,
  type UserCollection,
} from '../../support/collections';
import { forSlice } from '../../support/slices';

type Request = Parameters<typeof call>[0];

interface Pair {
  parent: UserCollection;
  child: UserCollection;
}

test.describe('P8.23 related lists', forSlice('p8/23'), () => {
  const made: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  async function pair(request: Request): Promise<Pair> {
    const parent = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }]);
    made.push(parent);
    const child = await createUserCollection(request, tenantA, [
      { name: 'owner', type: 'LOOKUP', relationships: targetOf(parent.id), relationshipName: 'Owner' },
      { name: 'other', type: 'LOOKUP', relationships: targetOf(parent.id), relationshipName: 'Other' },
      { name: 'label', type: 'STRING' },
      { name: 'note', type: 'STRING' },
    ]);
    made.push(child);
    return { parent, child };
  }

  async function related(request: Request, parent: UserCollection): Promise<Record<string, unknown>[]> {
    const reply = await call(request, tenantA, 'GET', `/api/collection-definitions/${parent.name}`);
    expect(reply.status, show(reply)).toBe(200);
    const lists = definitionOf(reply).relatedLists;
    return Array.isArray(lists) ? (lists as Record<string, unknown>[]) : [];
  }

  test('a reverse reference is no related list until the parent opts in; the opt-in is served in order with its members', async ({ request }) => {
    const { parent, child } = await pair(request);
    expect(await related(request, parent)).toEqual([]);

    const saved = await patch(request, tenantA, 'collections', parent.id, {
      relatedLists: [
        { collection: child.name, field: 'other', label: 'Others', columns: ['label', 'note'], sortField: 'label', sortDirection: 'desc', limit: 3 },
        { collection: child.name, field: 'owner' },
      ],
    });
    expect(saved.status, show(saved)).toBe(200);

    const lists = await related(request, parent);
    expect(lists.map((list) => list.field)).toEqual(['other', 'owner']);
    expect(lists[0]).toMatchObject({
      collection: child.name,
      displayName: 'Others',
      label: 'Others',
      columns: ['label', 'note'],
      sortField: 'label',
      sortDirection: 'desc',
      limit: 3,
    });
    expect(lists[1]).toMatchObject({ collection: child.name, field: 'owner' });
    // The default is none: an emptied list serves nothing again.
    const cleared = await patch(request, tenantA, 'collections', parent.id, { relatedLists: null });
    expect(cleared.status, show(cleared)).toBe(200);
    expect(await related(request, parent)).toEqual([]);
  });

  test('the five refusals carry the member pointer', async ({ request }) => {
    const { parent, child } = await pair(request);
    const unrelated = await createUserCollection(request, tenantA, [{ name: 'back', type: 'LOOKUP', relationships: targetOf(child.id), relationshipName: 'Back' }]);
    made.push(unrelated);
    const save = (relatedLists: unknown[]) => patch(request, tenantA, 'collections', parent.id, { relatedLists });

    const unknownField = await save([{ collection: child.name, field: 'nope' }]);
    expect(unknownField.status, show(unknownField)).toBe(400);
    errorAtPointer(unknownField, '/data/attributes/relatedLists/0/field', 'relatedListFieldUnknown');

    const mismatch = await save([{ collection: unrelated.name, field: 'back' }]);
    expect(mismatch.status, show(mismatch)).toBe(400);
    errorAtPointer(mismatch, '/data/attributes/relatedLists/0/field', 'relatedListTargetMismatch');
    const plain = await save([{ collection: child.name, field: 'label' }]);
    errorAtPointer(plain, '/data/attributes/relatedLists/0/field', 'relatedListTargetMismatch');

    const twice = await save([
      { collection: child.name, field: 'owner' },
      { collection: child.name, field: 'owner' },
    ]);
    expect(twice.status, show(twice)).toBe(400);
    errorAtPointer(twice, '/data/attributes/relatedLists/1', 'relatedListDuplicate');

    const column = await save([{ collection: child.name, field: 'owner', columns: ['label', 'gone'], sortField: 'gone' }]);
    expect(column.status, show(column)).toBe(400);
    errorAtPointer(column, '/data/attributes/relatedLists/0/columns/1', 'relatedListColumnUnknown');
    errorAtPointer(column, '/data/attributes/relatedLists/0/sortField', 'relatedListColumnUnknown');

    const unknownCollection = await save([{ collection: 'no_such_collection', field: 'owner' }]);
    errorAtPointer(unknownCollection, '/data/attributes/relatedLists/0/collection', 'relatedListFieldUnknown');

    // The limits of the schema: at most 20 lists, a limit of 1 to 50.
    const limit = await save([{ collection: child.name, field: 'owner', limit: 51 }]);
    expect(limit.status, show(limit)).toBe(400);
  });

  test('the child field and collection are restrict edges while a list names them', async ({ request }) => {
    const { parent, child } = await pair(request);
    const saved = await patch(request, tenantA, 'collections', parent.id, { relatedLists: [{ collection: child.name, field: 'owner', columns: ['label'] }] });
    expect(saved.status, show(saved)).toBe(200);

    const field = await call(request, tenantA, 'DELETE', `/api/fields/${child.fieldIds.owner}`);
    expect(field.status, show(field)).toBe(409);
    const column = await call(request, tenantA, 'DELETE', `/api/fields/${child.fieldIds.label}`);
    expect(column.status, show(column)).toBe(409);
    const collection = await call(request, tenantA, 'DELETE', `/api/collections/${child.id}?confirmDestructive=true`);
    expect(collection.status, show(collection)).toBe(409);

    // Taken off the list, the field can go.
    const cleared = await patch(request, tenantA, 'collections', parent.id, { relatedLists: [] });
    expect(cleared.status, show(cleared)).toBe(200);
    const gone = await call(request, tenantA, 'DELETE', `/api/fields/${child.fieldIds.owner}`);
    expect([200, 204], show(gone)).toContain(gone.status);
  });
});

/**
 * P8.24 a related list's tab shows by the parent record (specs/p8/24-conditional-record-blocks.md,
 * R19, R20, R25): `visibleWhen` is a BOOLEAN formula over the parent collection, checked at the save.
 */
test.describe('P8.24 related list conditions', forSlice('p8/24'), () => {
  const made: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  async function family(request: Request): Promise<Pair> {
    const parent = await createUserCollection(request, tenantA, [{ name: 'status', type: 'STRING' }]);
    made.push(parent);
    const child = await createUserCollection(request, tenantA, [
      { name: 'owner', type: 'LOOKUP', relationships: targetOf(parent.id), relationshipName: 'Owner' },
    ]);
    made.push(child);
    return { parent, child };
  }

  test('visibleWhen compiles, the default page carries it', async ({ request }) => {
    const { parent, child } = await family(request);
    const save = (visibleWhen: string) =>
      patch(request, tenantA, 'collections', parent.id, { relatedLists: [{ collection: child.name, field: 'owner', visibleWhen }] });

    for (const bad of ['missing == 1', "status & 'x'"]) {
      const refused = await save(bad);
      expect(refused.status, show(refused)).toBe(400);
      errorAtPointer(refused, '/data/attributes/relatedLists/0/visibleWhen', 'relatedListWhenInvalid');
    }

    const saved = await save("status == 'open'");
    expect(saved.status, show(saved)).toBe(200);
    // What the default record page is built from.
    const reply = await call(request, tenantA, 'GET', `/api/collection-definitions/${parent.name}`);
    expect(definitionOf(reply).relatedLists).toEqual([
      expect.objectContaining({ field: 'owner', visibleWhen: "status == 'open'" }),
    ]);
  });

  test('no section rules on a collection', async ({ request }) => {
    const { parent, child } = await family(request);
    const unknown = await patch(request, tenantA, 'collections', parent.id, {
      relatedLists: [{ collection: child.name, field: 'owner', sectionRules: [] }],
    });
    expect(unknown.status, show(unknown)).toBe(400);
  });
});

/**
 * P8.32 a list the create page offers (specs/p8/32-nested-create.md, R4): `onCreate` needs
 * `edit.create`, and `edit` takes its own members only.
 */
test.describe('P8.32 related lists on create', forSlice('p8/32'), () => {
  const made: UserCollection[] = [];
  test.afterEach(async ({ request }) => {
    for (const collection of made.splice(0).reverse()) await deleteCollection(request, tenantA, collection);
  });

  async function family(request: Request): Promise<Pair> {
    const parent = await createUserCollection(request, tenantA, [{ name: 'title', type: 'STRING' }]);
    made.push(parent);
    const child = await createUserCollection(request, tenantA, [
      { name: 'owner', type: 'LOOKUP', relationships: targetOf(parent.id), relationshipName: 'Owner' },
    ]);
    made.push(child);
    return { parent, child };
  }

  const save = (request: Request, { parent, child }: Pair, members: Record<string, unknown>) =>
    patch(request, tenantA, 'collections', parent.id, {
      relatedLists: [{ collection: child.name, field: 'owner', ...members }],
    });

  test('onCreate needs edit.create', async ({ request }) => {
    const pair = await family(request);
    for (const members of [{ onCreate: true }, { onCreate: true, edit: { delete: true } }, { onCreate: true, edit: { create: false } }]) {
      const refused = await save(request, pair, members);
      expect(refused.status, show(refused)).toBe(400);
      errorAtPointer(refused, '/data/attributes/relatedLists/0/onCreate', 'relatedListOnCreateInvalid');
    }
    const saved = await save(request, pair, { onCreate: true, edit: { create: true, delete: true, minRows: 1 } });
    expect(saved.status, show(saved)).toBe(200);
    // What the default create page is built from.
    const reply = await call(request, tenantA, 'GET', `/api/collection-definitions/${pair.parent.name}`);
    expect(definitionOf(reply).relatedLists).toEqual([
      expect.objectContaining({ field: 'owner', onCreate: true, edit: { create: true, delete: true, minRows: 1 } }),
    ]);
  });

  test('an unknown edit member is refused', async ({ request }) => {
    const pair = await family(request);
    const unknown = await save(request, pair, { edit: { create: true, sortable: true } });
    expect(unknown.status, show(unknown)).toBe(400);
    errorAtPointer(unknown, '/data/attributes/relatedLists/0/edit/sortable', 'additionalProperties');
    const many = await save(request, pair, { edit: { create: true, minRows: 21 } });
    expect(many.status, show(many)).toBe(400);
    errorAtPointer(many, '/data/attributes/relatedLists/0/edit/minRows', 'maximum');
  });
});
