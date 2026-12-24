/** Draft P8.31 drag to schedule (specs/p8/31-drag-to-schedule.md, R3a, R6, R7, R12, R21). No mocked replies. */
import type { APIRequestContext, Locator, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, definition, expect, object, path, resource, signIn, test, type Json } from '../support/runtime';
import {
  attrs, createCollection, createRecord, createRow, dropCollection, dropRow, jsonapi, tenantPath, unique, type OwnedCollection,
} from '../support/config';
import { Owned, displaySubject, makeView } from '../support/routing';

const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const PEOPLE = ['ann', 'ben', 'cleo'];
const options = (values: string[]) => ({ values: values.map(value => ({ value, label: value, active: true })) });
const fields: Json[] = [
  { name: 'title', type: 'STRING' },
  { name: 'person', type: 'PICKLIST', picklist: options(PEOPLE) },
  { name: 'startsAt', type: 'DATETIME', required: true },
  { name: 'endsAt', type: 'DATETIME' },
];

/** A shift's collection that refuses two shifts of one person at once (p2/48 range keys). */
async function shifts(request: APIRequestContext): Promise<OwnedCollection> {
  const collection = await createCollection(request, fields, access);
  const patched = await api(request, 'PATCH', `/api/collections/${collection.id}`,
    jsonapi('collections', { rangeKeys: [{ key: ['person'], from: 'startsAt', to: 'endsAt' }] }, undefined, collection.id),
    { timeout: 30_000 });
  expect(patched.status, JSON.stringify(patched.body)).toBe(200);
  return collection;
}

const at = (hour: number) => `2027-01-12T${String(hour).padStart(2, '0')}:00:00Z`;
const shift = (request: APIRequestContext, collection: OwnedCollection, title: string, person: string, from = 8, to = 9) =>
  createRecord(request, collection.name, { title, person, startsAt: at(from), endsAt: at(to) });

async function read(request: APIRequestContext, collection: string, id: string): Promise<Json> {
  const reply = await api(request, 'GET', `/api/${collection}/${id}`);
  expect(reply.status).toBe(200);
  return attrs(resource(reply.body));
}
/** A stored instant in one form, whatever precision the server writes. */
const instant = (value: unknown) => new Date(String(value)).toISOString();

/** A day's timeline, 06:00 to 18:00 UTC, one lane per person. */
function timeline(collection: string): Json {
  return {
    ...definition([{
      kind: 'component', id: 'board', type: 'kn.interval-tree', componentVersion: '1.3.0', slots: {}, events: {},
      props: {
        source: 'shifts', title: 'Shifts', label: ['attributes', 'title'], select: 'picked',
        from: at(6), to: at(18), clockZone: 'UTC',
        move: { startField: 'startsAt', endField: 'endsAt', laneField: 'person' },
      },
    }]),
    state: { picked: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null } },
    sources: { shifts: { kind: 'query', collection, select: ['title', 'person', 'startsAt', 'endsAt'], pageSize: 50 } },
  };
}

const bar = (page: Page, title: string) => page.getByTestId('view-node-board-tree-row').filter({ hasText: title });
const lane = (page: Page, person: string) => page.locator(`[data-testid="view-node-board-tree-lane"][data-lane="${person}"]`);

async function box(locator: Locator) {
  const found = await locator.boundingBox();
  if (found === null) throw new Error('not drawn');
  return found;
}

/** The pointer's path of a drag: from the bar's body to `lane`, `hours` later on the 12-hour axis. */
async function dragPoints(page: Page, title: string, person: string, hours = 0) {
  const item = await box(bar(page, title));
  const target = await box(lane(page, person));
  const track = await box(lane(page, person).locator('[data-track]'));
  const from = { x: item.x + 20, y: item.y + item.height / 2 };
  return { from, to: { x: from.x + (track.width * hours) / 12, y: target.y + target.height / 2 } };
}

async function drag(page: Page, title: string, person: string, hours = 0): Promise<void> {
  const { from, to } = await dragPoints(page, title, person, hours);
  await page.mouse.move(from.x, from.y);
  await page.mouse.down();
  await page.mouse.move(to.x, to.y, { steps: 8 });
  await page.mouse.up();
}

async function open(page: Page, view: string, width = 1280): Promise<void> {
  await signIn(page);
  await page.setViewportSize({ width, height: 800 });
  await page.goto(path(view));
  await expect(page.getByTestId('view-node-board-tree-row').first()).toBeVisible();
}

test.describe('P8.31 drag to schedule', forSlice('p8/31'), () => {
  let owned: Owned;
  let collection: OwnedCollection | undefined;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async ({ request }) => {
    await owned.drop();
    if (collection) await dropCollection(request, collection);
    collection = undefined;
  });

  // R3a, R10, C7: the server refuses every PATCH of a lifecycle-bound field, so none is offered.
  test('a lifecycle board offers no move', async ({ page, request }) => {
    collection = await createCollection(request, [
      { name: 'title', type: 'STRING' },
      { name: 'stage', type: 'PICKLIST', picklist: options(['draft', 'sent']) },
    ], access);
    const lifecycle = await createRow(request, '/api/lifecycles', 'lifecycles', {
      name: unique('lc'), collection: collection.name, field: 'stage', initialState: 'draft',
      states: [{ name: 'draft' }, { name: 'sent', final: true }],
      transitions: [{ name: 'send', from: ['draft'], to: 'sent' }],
    });
    // After the lifecycle, whose first state it takes: a record without one refuses the lifecycle.
    const id = await createRecord(request, collection.name, { title: 'Quote' });
    const listView = await createRow(request, '/api/list-views', 'list-views',
      { name: unique('view'), displayName: 'Board', columns: ['title'], mode: 'kanban',
        modeConfig: { kanban: { laneField: 'stage' } }, isDefault: true },
      { collectionId: { data: { type: 'collections', id: collection.id } } });
    try {
      await signIn(page);
      await page.goto(tenantPath(`/app/o/${collection.name}?mode=kanban`));
      await expect(page.getByTestId('kanban-board')).toBeVisible();
      await expect(page.getByTestId('record-list-move-note')).toBeVisible();
      await expect(page.getByTestId(`kanban-move-${id}`)).toHaveCount(0);
      await expect(page.getByTestId(`kanban-card-${id}`)).not.toHaveAttribute('data-draggable', 'true');
    } finally {
      await dropRow(request, `/api/list-views/${listView}`);
      await dropRow(request, `/api/lifecycles/${lifecycle}`);
    }
  });

  // R6: the range key refuses; the bar goes back and the server's reason is said.
  test("an overlapping drop snaps back with the range key's message", async ({ page, request }) => {
    collection = await shifts(request);
    await shift(request, collection, 'Boiler', 'ann');
    const moved = await shift(request, collection, 'Meter', 'ben');
    const view = await makeView(request, owned, timeline(collection.name));
    await open(page, view.name);
    const refused = page.waitForResponse(reply => reply.request().method() === 'PATCH' && reply.status() === 409);
    await drag(page, 'Meter', 'ann');
    const body: unknown = await (await refused).json();
    const [error] = object(body) && Array.isArray(body.errors) ? (body.errors as Json[]) : [];
    expect(error?.code).toBe('RANGE_OVERLAP');
    await expect(page.getByTestId('view-node-board-tree-move-error')).toContainText(String(error?.detail ?? error?.title));
    await expect(lane(page, 'ben').getByTestId('view-node-board-tree-row')).toContainText('Meter');
    expect((await read(request, collection.name, moved)).person).toBe('ben');
  });

  // R7, R18: the move keeps the duration, and Undo writes the old values back.
  test('undo restores the old time and person', async ({ page, request }) => {
    collection = await shifts(request);
    const id = await shift(request, collection, 'Meter', 'ben');
    const view = await makeView(request, owned, timeline(collection.name));
    await open(page, view.name);
    await drag(page, 'Meter', 'cleo', 3);
    const undo = page.getByTestId('view-node-board-tree-undo');
    await expect(undo).toBeVisible();
    const after = await read(request, collection.name, id);
    expect([after.person, instant(after.startsAt), instant(after.endsAt)]).toEqual(['cleo', instant(at(11)), instant(at(12))]);
    await undo.getByRole('button', { name: 'Undo' }).click();
    await expect(lane(page, 'ben').getByTestId('view-node-board-tree-row')).toContainText('Meter');
    await expect.poll(async () => {
      const row = await read(request, collection?.name ?? '', id);
      return [row.person, instant(row.startsAt), instant(row.endsAt)];
    }).toEqual(['ben', instant(at(8)), instant(at(9))]);
  });

  // R11, R12, C5: a drop on another day moves the end by the same difference.
  test('a calendar drop moves start and end', async ({ page, request }) => {
    collection = await createCollection(request, fields, access);
    // An entry is titled by its record's display field.
    await displaySubject(request, { collectionId: collection.id, fieldId: String(collection.fields?.title) });
    // The calendar opens on today's month. Noon UTC is the same day in nearly every zone.
    const month = new Date().toISOString().slice(0, 7);
    const day = (number: number, hour = 12) => `${month}-${number}T${hour}:00:00Z`;
    const id = await createRecord(request, collection.name, { title: 'Visit', startsAt: day(10), endsAt: day(10, 13) });
    const listView = await createRow(request, '/api/list-views', 'list-views',
      { name: unique('view'), displayName: 'Month', columns: ['title'], mode: 'calendar',
        modeConfig: { calendar: { dateField: 'startsAt', endDateField: 'endsAt' } }, isDefault: true },
      { collectionId: { data: { type: 'collections', id: collection.id } } });
    try {
      await signIn(page);
      await page.setViewportSize({ width: 1280, height: 900 });
      // The default view opens on its own: list state in the address without `view` is no view (spec p2/28).
      await page.goto(tenantPath(`/app/o/${collection.name}`));
      const entry = page.getByTestId(`calendar-entry-${id}`);
      await expect(entry).toBeVisible();
      const from = await box(entry.getByText('Visit'));
      const to = await box(page.getByTestId(`calendar-day-${month}-12`));
      await page.mouse.move(from.x + 5, from.y + from.height / 2);
      await page.mouse.down();
      await page.mouse.move(to.x + to.width / 2, to.y + to.height / 2, { steps: 8 });
      await page.mouse.up();
      await expect(page.getByTestId(`calendar-day-${month}-12`).getByTestId(`calendar-entry-${id}`)).toBeVisible();
      await expect.poll(async () => {
        const row = await read(request, collection?.name ?? '', id);
        return [instant(row.startsAt), instant(row.endsAt)];
      }).toEqual([instant(day(12)), instant(day(12, 13))]);
    } finally { await dropRow(request, `/api/list-views/${listView}`); }
  });

  test.describe('touch', () => {
    test.use({ hasTouch: true });

    // R21: a long press drags, a swipe scrolls the page, a tap selects.
    test('touch: long press drags, swipe scrolls, tap selects', async ({ page, request }) => {
      collection = await shifts(request);
      const id = await shift(request, collection, 'Meter', 'ben');
      const view = await makeView(request, owned, timeline(collection.name));
      await open(page, view.name, 700);
      await page.setViewportSize({ width: 700, height: 300 });
      const writes: string[] = [];
      page.on('request', sent => { if (sent.method() === 'PATCH') writes.push(sent.url()); });
      const cdp = await page.context().newCDPSession(page);
      const touch = (type: 'touchStart' | 'touchMove' | 'touchEnd', point?: { x: number; y: number }) =>
        cdp.send('Input.dispatchTouchEvent', { type, touchPoints: point === undefined ? [] : [point] });

      await bar(page, 'Meter').getByRole('button', { name: /Meter/ }).first().tap();
      await expect(bar(page, 'Meter').getByRole('button', { name: /Meter/ }).first()).toHaveAttribute('aria-pressed', 'true');

      // A swipe: the finger moves at once, so the browser scrolls.
      await bar(page, 'Meter').scrollIntoViewIfNeeded();
      const start = await box(bar(page, 'Meter'));
      const scrolled = () => page.evaluate(() => Array.from(document.querySelectorAll('*')).reduce((sum, each) => sum + each.scrollTop, 0));
      const before = await scrolled();
      const swipe = { x: start.x + 20, y: start.y + 10 };
      await touch('touchStart', swipe);
      for (let step = 1; step <= 8; step++) await touch('touchMove', { x: swipe.x, y: swipe.y - step * 20 });
      await touch('touchEnd');
      await expect.poll(scrolled).not.toBe(before);
      expect(writes).toEqual([]);

      // While the swipe's scroll runs on, the browser lets no handler stop a touch: wait for it to end.
      await expect.poll(async () => {
        const seen = await scrolled();
        await page.waitForTimeout(500);
        return (await scrolled()) - seen;
      }).toBe(0);
      await page.setViewportSize({ width: 700, height: 800 });
      await bar(page, 'Meter').scrollIntoViewIfNeeded();
      const { from, to } = await dragPoints(page, 'Meter', 'cleo');
      await touch('touchStart', from);
      await page.waitForTimeout(600);
      for (let step = 1; step <= 8; step++) {
        await touch('touchMove', { x: from.x, y: from.y + ((to.y - from.y) * step) / 8 });
      }
      await touch('touchEnd');
      await expect(lane(page, 'cleo').getByTestId('view-node-board-tree-row')).toContainText('Meter');
      await expect.poll(async () => (await read(request, collection?.name ?? '', id)).person).toBe('cleo');
      expect(writes).toHaveLength(1);
    });
  });

  // R9, R21: a phone moves by "Move…" alone.
  test('compact offers Move only', async ({ page, request }) => {
    collection = await shifts(request);
    const id = await shift(request, collection, 'Meter', 'ben');
    const view = await makeView(request, owned, timeline(collection.name));
    await open(page, view.name, 390);
    await expect(bar(page, 'Meter')).not.toHaveAttribute('data-draggable', 'true');
    await bar(page, 'Meter').getByTestId('view-node-board-tree-move').click();
    await page.getByRole('menuitem', { name: 'Move…' }).click();
    const dialog = page.getByRole('dialog');
    await dialog.locator('input[type="datetime-local"]').first().fill('2027-01-12T10:00');
    await dialog.getByTestId('view-node-board-tree-move-dialog-confirm').click();
    await expect(dialog).toHaveCount(0);
    // The dialog's time is in the viewer's zone, so the case checks the duration and that it moved.
    await expect.poll(async () => instant((await read(request, collection?.name ?? '', id)).startsAt)).not.toBe(instant(at(8)));
    const row = await read(request, collection.name, id);
    expect(Date.parse(String(row.endsAt)) - Date.parse(String(row.startsAt))).toBe(3_600_000);
    await expect(bar(page, 'Meter').getByTestId('view-node-board-tree-move')).toBeFocused();
  });
});
