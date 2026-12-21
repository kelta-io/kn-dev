/** P8.25 R1–R5, R8, R14: record notes and tasks, their fields, size, placement and read shapes. */
import { expect, test } from '@playwright/test';
import { forSlice } from '../../support/slices';
import { call, codes, createEntry, doc, dropParent, ENTRIES, entryBody, listFor, note, ownId, parentWith, resourceOf, resourcesOf, task, tenantA, type Parent } from '../../support/record-entries';

test.describe('P8.25 record entries', forSlice('p8/25'), () => {
  let parent: Parent | undefined;
  test.beforeEach(async ({ request }) => { parent = await parentWith(request, ['note', 'task']); });
  test.afterEach(async ({ request }) => { await dropParent(request, parent); parent = undefined; });

  test('a note and a task are created and listed newest first for the record', async ({ request }) => {
    const first = await createEntry(request, tenantA, note(parent!));
    expect(first.status, JSON.stringify(first.body)).toBe(201);
    expect(resourceOf(first).attributes.entryType).toBe('note');
    const me = await ownId(request, tenantA);
    const second = await createEntry(request, tenantA, task(parent!, { dueDate: '2030-01-02' }, me));
    expect(second.status, JSON.stringify(second.body)).toBe(201);
    expect(resourceOf(second).attributes.status).toBe('open');
    const rows = resourcesOf(await listFor(request, tenantA, parent!));
    expect(rows.map((r) => r.attributes.entryType)).toEqual(['task', 'note']);
  });

  test('a member that does not fit the type is entryFieldNotForType at its pointer', async ({ request }) => {
    const noteWithDue = await createEntry(request, tenantA, entryBody(parent!, { entryType: 'note', body: doc('x'), dueDate: '2030-01-02' }));
    expect(noteWithDue.status).toBe(400);
    expect(errorsOf(noteWithDue)).toContainEqual(expect.objectContaining({ source: { pointer: '/data/attributes/dueDate' } }));
    const taskWithBody = await createEntry(request, tenantA, entryBody(parent!, { entryType: 'task', title: 't', body: doc('x') }));
    expect(taskWithBody.status).toBe(400);
  });

  test('an empty note body is refused, and an oversized one is ENTRY_TOO_LARGE', async ({ request }) => {
    const empty = await createEntry(request, tenantA, entryBody(parent!, { entryType: 'note', body: { type: 'doc', version: 1, children: [] } }));
    expect(empty.status).toBe(400);
    const big = await createEntry(request, tenantA, note(parent!, 'x'.repeat(40000)));
    expect(big.status).toBe(422);
    expect(codes(big)).toContain('ENTRY_TOO_LARGE');
  });

  test('the record must be readable, and a system collection takes no entry', async ({ request }) => {
    const missing = await createEntry(request, tenantA, entryBody({ ...parent!, recordId: 'rec_0000000000000000000000' }, { entryType: 'note', body: doc('x') }));
    expect(missing.status).toBe(404);
    const system = await createEntry(request, tenantA, {
      data: { type: 'record-entries', attributes: { entryType: 'note', body: doc('x') },
        relationships: { record: { data: { type: 'profiles', id: 'pro_0000000000000000000000' } } } },
    });
    expect([400, 404]).toContain(system.status);
  });

  test('only the two read shapes are served', async ({ request }) => {
    const bare = await call(request, tenantA, 'GET', ENTRIES);
    expect([400, 403]).toContain(bare.status);
    const half = await call(request, tenantA, 'GET', `${ENTRIES}?filter[recordCollection]=${parent!.collection.name}`);
    expect(half.status).toBe(400);
  });

  test('an author edits their entry; the record, type and author never change', async ({ request }) => {
    const made = resourceOf(await createEntry(request, tenantA, note(parent!)));
    const edited = await call(request, tenantA, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { body: doc('Changed') } },
    });
    expect(edited.status, JSON.stringify(edited.body)).toBe(200);
    expect(resourceOf(edited).attributes.editedAt).not.toBeNull();
    const retyped = await call(request, tenantA, 'PATCH', `${ENTRIES}/${made.id}`, {
      data: { type: 'record-entries', id: made.id, attributes: { entryType: 'task' } },
    });
    expect(retyped.status).toBeGreaterThanOrEqual(400);
  });
});

function errorsOf(reply: { body: Record<string, unknown> }): Array<Record<string, unknown>> {
  return Array.isArray(reply.body.errors) ? (reply.body.errors as Array<Record<string, unknown>>) : [];
}
