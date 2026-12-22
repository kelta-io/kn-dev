/** Draft P8.29 `kn.related-record` and the peek (specs/p8/29-related-record-peek.md, R6-R7, R9, R11). No mocked replies. */
import type { APIRequestContext, Request } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, definition, expect, required, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, grantMemberRead, makeRecord, makeSlot, makeView, shellPath, write } from '../support/routing';

const node = (id: string, type: string, props: Json, slots: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props, slots, events: {} });
const viewOf = (ref: string) => ({ kind: 'view', ref });
const recordUrl = (collection: string, id: string) => shellPath(`/app/o/${collection}/${id}`);
const SCHEMA_WRITE_MS = 30_000;

/** A record page whose body places a card, a chip or both for `owner`, showing the target's `subject` and `city`. */
const cardPage = (collection: string, variants: readonly ('card' | 'chip')[] = ['card']): Json => definition([node('page', 'kn.record-detail',
  { collection, id: { $route: 'id' } },
  { body: variants.map(variant => node(`who-${variant}`, 'kn.related-record', { field: 'owner', fields: ['subject', 'city'], variant })) })]);

async function lookup(request: APIRequestContext, from: { collectionId: string }, to: { collectionId: string }, name: string): Promise<string> {
  const made = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
    attributes: { name, displayName: name, fieldType: 'LOOKUP' },
    relationships: { collectionId: { data: { type: 'collections', id: from.collectionId } },
      referenceCollectionId: { data: { type: 'collections', id: to.collectionId } } } } }, { timeout: SCHEMA_WRITE_MS });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return String(resource(made.body).id);
}

/**
 * A `child` collection with `owner` -> `parent` (which has `city`, and `subject` + `city` as its key
 * fields) and `other` -> `third` (no key fields), and one child record that points at a record of each.
 */
async function family(request: APIRequestContext, owned: Owned) {
  const parent = await makeRecord(request, owned);
  const third = await makeRecord(request, owned);
  const child = await makeRecord(request, owned);
  const city = await api(request, 'POST', '/api/fields', { data: { type: 'fields',
    attributes: { name: 'city', displayName: 'City', fieldType: 'STRING' },
    relationships: { collectionId: { data: { type: 'collections', id: parent.collectionId } } } } }, { timeout: SCHEMA_WRITE_MS });
  expect(city.status, JSON.stringify(city.body)).toBe(201);
  const keyed = await api(request, 'PATCH', `/api/collections/${parent.collectionId}`, { data: { type: 'collections', id: parent.collectionId,
    attributes: { keyFields: ['subject', 'city'] } } }, { timeout: SCHEMA_WRITE_MS });
  expect(keyed.status, JSON.stringify(keyed.body)).toBe(200);
  const ownerField = await lookup(request, child, parent, 'owner');
  await lookup(request, child, third, 'other');
  const target = await write(request, parent.collection, { subject: 'Alpha person', city: 'Lisbon' }, undefined, SCHEMA_WRITE_MS);
  expect(target.status, JSON.stringify(target.body)).toBe(201);
  const beta = await write(request, third.collection, { subject: 'Beta thing' }, undefined, SCHEMA_WRITE_MS);
  expect(beta.status, JSON.stringify(beta.body)).toBe(201);
  const made = await api(request, 'POST', `/api/${child.collection}`, { data: { type: child.collection, attributes: { subject: 'Pointing child' },
    relationships: {
      owner: { data: { type: parent.collection, id: String(resource(target.body).id) } },
      other: { data: { type: third.collection, id: String(resource(beta.body).id) } } } } }, { timeout: SCHEMA_WRITE_MS });
  expect(made.status, JSON.stringify(made.body)).toBe(201);
  return { parent, third, child, ownerField, targetId: String(resource(target.body).id), childRecord: String(resource(made.body).id) };
}

/** Every `/api/` request the page makes that is not a GET, with where it went and what it carried. */
function writesOf(page: import('@playwright/test').Page): Request[] {
  const writes: Request[] = [];
  page.on('request', request => {
    if (request.method() !== 'GET' && new URL(request.url()).pathname.includes('/api/')) writes.push(request);
  });
  return writes;
}

test.describe('P8.29 related record and peek', forSlice('p8/29'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  // R6, R7: a hidden field draws nothing; an unreadable target and a deleted one look the same, with no value and no link.
  test('hidden field absent; unreadable and deleted target look alike', async ({ browser, page, request }) => {
    const fixture = await family(request, owned);
    const { child, parent } = fixture;
    await grantMemberRead(request, owned, child);
    const view = await makeView(request, owned, cardPage(child.collection));
    await makeSlot(request, owned, { slot: 'detail.page', collection: child.collection, target: viewOf(view.name) });
    const card = (target: import('@playwright/test').Page) => target.getByTestId('related-record-card');

    // The member reads the child but not the parent collection: the target is unreadable.
    await signIn(page, true);
    await page.goto(recordUrl(child.collection, fixture.childRecord));
    await expect(card(page)).toBeVisible();
    await expect(card(page)).toContainText('Record unavailable');
    await expect(card(page)).not.toContainText('Alpha person');
    await expect(card(page)).not.toContainText('Lisbon');
    await expect(card(page).getByRole('link')).toHaveCount(0);
    const unreadable = (await card(page).innerText()).trim();

    // The author deletes the target: the linkage stays on the child, and the card says the same thing.
    const removed = await api(request, 'DELETE', `/api/${parent.collection}/${fixture.targetId}`, undefined, { timeout: SCHEMA_WRITE_MS });
    expect([200, 204], JSON.stringify(removed.body)).toContain(removed.status);
    const author = await browser.newContext();
    try {
      const mine = await author.newPage();
      await signIn(mine);
      await mine.goto(recordUrl(child.collection, fixture.childRecord));
      await expect(card(mine)).toBeVisible();
      await expect(card(mine)).toContainText('Record unavailable');
      await expect(card(mine).getByRole('link')).toHaveCount(0);
      expect((await card(mine).innerText()).trim()).toBe(unreadable);
    } finally {
      await author.close();
    }

    // A field the member may not read is no block at all, not an empty one.
    const hidden = await api(request, 'POST', '/api/profile-field-permissions', { data: { type: 'profile-field-permissions', attributes: { visibility: 'HIDDEN' },
      relationships: { profileId: { data: { type: 'profiles', id: required('MEMBER_PROFILE') } }, fieldId: { data: { type: 'fields', id: fixture.ownerField } } } } });
    expect(hidden.status, JSON.stringify(hidden.body)).toBe(201);
    owned.add('profile-field-permissions', String(resource(hidden.body).id));
    await expect.poll(async () => {
      const read = await api(request, 'GET', `/api/${child.collection}/${fixture.childRecord}`, undefined, { token: required('MEMBER_TOKEN') });
      return read.status === 200 && !('owner' in ((resource(read.body).relationships ?? {}) as Json));
    }, { message: 'the member reads the child without owner', timeout: 15_000 }).toBe(true);
    await page.reload();
    await expect(page.getByTestId('record-detail')).toBeVisible();
    await expect(page.getByTestId('related-record')).toHaveCount(0);
    await expect(page.getByTestId('related-record-card')).toHaveCount(0);
  });

  // R9: reading a target for a card or a peek writes nothing, so nothing of it reaches the target's collection or recents.
  test('a card and a peek send only GETs', async ({ page, request }) => {
    const fixture = await family(request, owned);
    const { child, parent } = fixture;
    const view = await makeView(request, owned, cardPage(child.collection, ['card', 'chip']));
    await makeSlot(request, owned, { slot: 'detail.page', collection: child.collection, target: viewOf(view.name) });
    await signIn(page);
    const writes = writesOf(page);
    const reads: string[] = [];
    page.on('request', request => { if (request.method() === 'GET') reads.push(new URL(request.url()).pathname); });
    await page.goto(recordUrl(child.collection, fixture.childRecord));
    await expect(page.getByTestId('related-record-card')).toContainText('Lisbon');
    const chip = page.getByTestId('related-record-chip').first();
    await expect(chip).toBeVisible();
    await chip.hover();
    const peek = page.getByRole('dialog', { name: 'Alpha person' });
    await expect(peek).toBeVisible();
    await expect(peek).toContainText('Lisbon');
    await page.keyboard.press('Escape');
    await expect(peek).toHaveCount(0);
    expect(reads.some(read => read.endsWith(`/api/${parent.collection}/${fixture.targetId}`) || read.endsWith(`/api/${parent.collection}`)),
      'the target was read').toBe(true);
    const aboutTarget = writes.filter(request => request.url().includes(parent.collection) || (request.postData() ?? '').includes(fixture.targetId));
    expect(aboutTarget.map(request => `${request.method()} ${request.url()}`), 'nothing written about the target').toEqual([]);
  });

  // R11: the default record page peeks a reference whose target has key fields, and not one whose target has none.
  test('the default page peeks a reference with key fields and not one without', async ({ page, request }) => {
    const fixture = await family(request, owned);
    await signIn(page);
    await page.goto(recordUrl(fixture.child.collection, fixture.childRecord));
    const values = page.getByTestId('field-values');
    await expect(values).toContainText('Beta thing');
    // Hover opens the card with the key fields after a short delay; it holds while the pointer is on it.
    await values.getByRole('link', { name: 'Alpha person' }).hover();
    const peek = page.getByRole('dialog', { name: 'Alpha person' });
    await expect(peek).toBeVisible();
    await expect(peek).toContainText('Lisbon');
    await expect(peek.getByRole('link', { name: 'Open' })).toBeVisible();
    await peek.hover();
    await expect(peek).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(peek).toHaveCount(0);
    // Focus opens it at once, from the keyboard.
    await values.getByRole('link', { name: 'Alpha person' }).focus();
    await expect(page.getByRole('dialog', { name: 'Alpha person' })).toBeVisible();
    await page.keyboard.press('Escape');
    // A target with no key fields offers no peek.
    await values.getByRole('link', { name: 'Beta thing' }).hover();
    await page.waitForTimeout(800);
    await expect(page.getByRole('dialog')).toHaveCount(0);
    await values.getByRole('link', { name: 'Beta thing' }).focus();
    await expect(page.getByRole('dialog')).toHaveCount(0);
  });
});
