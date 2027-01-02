/** Draft P2/35: the setup bundle's view builder, driven as an admin. No mocked replies. */
import AxeBuilder from '@axe-core/playwright';
import type { Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, attributes, definition, expect, heading, required, resource, signIn, test, type Json } from '../support/runtime';
import { Owned, grantMemberRead, key, makeRecord, makeSlot, makeView, profileName, rowsOf, manifest, shellPath, update } from '../support/routing';

const editor = (name: string) => shellPath(`/views/${encodeURIComponent(name)}/edit`);
// The editor loads the view through the API. Under load core can answer that read `503` with
// `Retry-After` while authorization converges after a config change (`DATABASE_BUSY`, gate run
// 44772572476); the refused read changed nothing, so the page is loaded again, as the fixtures
// retry such a `503` (#433). Any other failure fails at once.
const open = async (page: Page, name: string) => {
  await signIn(page);
  const canvas = page.getByTestId('builder-stage');
  for (let attempt = 1; ; attempt += 1) {
    let busy = false;
    const onResponse = (response: { status(): number; headers(): Record<string, string>; url(): string }) => {
      if (response.status() === 503 && response.headers()['retry-after'] !== undefined && response.url().includes('/api/')) busy = true;
    };
    page.on('response', onResponse);
    try {
      await page.goto(editor(name));
      await canvas.waitFor({ state: 'visible', timeout: 10_000 }).catch(() => undefined);
    } finally {
      page.off('response', onResponse);
    }
    if (!busy || attempt === 4 || (await canvas.isVisible())) break;
  }
  await expect(canvas).toBeVisible();
};
// Every view opens on the live design surface (spec p2/35 R4, R25): the stage is the runtime's page,
// the outline and the palette are tools the author opens, and the inspector shows for a selection.
// A tool is opened only when it is closed. Neither opens by itself: the stage is never blank (R26).
const tool = async (page: Page, name: 'Outline' | 'Palette') => {
  const button = page.getByRole('button', { name, exact: true });
  await expect(async () => {
    if ((await button.getAttribute('aria-expanded')) !== 'true') await button.click();
    await expect(button).toHaveAttribute('aria-expanded', 'true', { timeout: 1_000 });
  }).toPass();
};
const addFromPalette = async (page: Page, label: string) => {
  await tool(page, 'Palette');
  await page.getByTestId('builder-palette').getByRole('searchbox').fill(label);
  await page.getByTestId('builder-palette').getByRole('button', { name: label, exact: true }).click();
};
// The save button is disabled while the write is in flight too: wait for the write itself.
const written = (page: Page) =>
  page.waitForResponse(reply => reply.request().method() === 'PATCH' && /\/api\/ui-views\/[^/]+$/.test(new URL(reply.url()).pathname));
const save = async (page: Page) => {
  const write = written(page);
  await page.getByTestId('builder-save').click();
  expect((await write).ok()).toBe(true);
  await expect(page.getByTestId('builder-save')).toBeDisabled();
};
const stored = async (request: Parameters<typeof api>[0], id: string): Promise<Json> => attributes((await api(request, 'GET', `/api/ui-views/${id}`)).body);

test.describe('P2.35 view builder', forSlice('p2/35'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  test('an admin creates a view and deep links to it', async ({ page, request }) => {
    const name = key();
    await signIn(page);
    await page.goto(shellPath('/views'));
    await page.getByRole('link', { name: 'New', exact: true }).click();
    await page.getByLabel('Display name').fill('Built page');
    await page.getByLabel(/^Name\b/).fill(name);
    await page.getByRole('button', { name: 'Create' }).click();
    await expect(page.getByTestId('builder-stage')).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`${name.replace('.', '\\.')}/edit$`));
    const found = await api(request, 'GET', `/api/ui-views?filter[name][eq]=${encodeURIComponent(name)}`);
    const row = (found.body.data as { id: string }[])[0];
    owned.add('ui-views', row.id);
    expect(attributes({ data: row }).published).toBe(false);
    await page.reload();
    await expect(page.getByTestId('builder-stage')).toBeVisible();
  });

  test('palette and inspector come from the catalog', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([]));
    await open(page, view.name);
    await addFromPalette(page, 'Section');
    await tool(page, 'Outline');
    await expect(page.getByTestId('builder-outline').getByRole('listitem').first()).toBeVisible();
    await expect(page.getByTestId('builder-inspector').getByLabel('Title')).toBeVisible();
  });

  test('every view opens on the design stage, drawn by the runtime', async ({ page, request }) => {
    // R4, R25: the stage is the page's own drawing, so the runtime's nodes are on it, in the draft's
    // order, and there is no classic canvas.
    const view = await makeView(request, owned, definition([heading('One'), { ...heading('Two'), id: 'second' }]));
    await open(page, view.name);
    const stage = page.getByTestId('builder-stage');
    await expect(stage).toContainText('One');
    await expect(stage).toContainText('Two');
    await expect(page.getByTestId('builder-canvas')).toHaveCount(0);
    const ids = await stage.locator('[data-testid^="view-node-"]').evaluateAll(nodes => nodes.map(node => node.getAttribute('data-testid')));
    expect(ids).toEqual(['view-node-heading', 'view-node-second']);
  });

  test('the stage selects a block and its toolbar duplicates and deletes it', async ({ page, request }) => {
    // R29, R30: the marks sit over the runtime's own drawing; each toolbar action is one undoable edit.
    const view = await makeView(request, owned);
    await open(page, view.name);
    await page.getByTestId('view-node-heading').click();
    const toolbar = page.getByTestId('builder-node-toolbar');
    await expect(toolbar).toBeVisible();
    await toolbar.getByRole('button', { name: /^Duplicate / }).click();
    await tool(page, 'Outline');
    await expect(page.getByTestId('builder-node-heading2')).toHaveCount(1);
    await toolbar.getByRole('button', { name: /^Delete / }).click();
    await expect(page.getByTestId('builder-node-heading2')).toHaveCount(0);
    await page.keyboard.press('ControlOrMeta+z');
    await expect(page.getByTestId('builder-node-heading2')).toHaveCount(1);
  });

  test('a heading is edited in place on the stage', async ({ page, request }) => {
    // R33: a double click on a literal title opens a text field; Enter commits one edit.
    const view = await makeView(request, owned);
    await open(page, view.name);
    await page.getByTestId('view-node-heading').dblclick();
    const field = page.getByRole('textbox', { name: /^Edit .* text$/ });
    await field.fill('Renamed on the stage');
    await field.press('Enter');
    await expect(page.getByTestId('builder-stage')).toContainText('Renamed on the stage');
    await save(page);
    const nodes = (await stored(request, view.id)).definition as { nodes: { props: Json }[] };
    expect(nodes.nodes[0].props.title).toBe('Renamed on the stage');
  });

  test('a binding and an action round trip through save', async ({ page, request }) => {
    const view = await makeView(request, owned);
    await open(page, view.name);
    await tool(page, 'Outline');
    await page.getByTestId('builder-node-heading').click();
    const inspector = page.getByTestId('builder-inspector');
    await inspector.getByRole('button', { name: 'Bind Title' }).click();
    await inspector.getByLabel('Binding kind').selectOption('$route');
    await inspector.getByLabel('Route parameter').fill('view');
    await save(page);
    const nodes = (await stored(request, view.id)).definition as { nodes: { props: Json }[] };
    expect(nodes.nodes[0].props.title).toEqual({ $route: 'view' });
  });

  test('server diagnostics select the node and block publish', async ({ page, request }) => {
    // An unresolved reference: a warning on the stored draft, an error on publish.
    const bad = definition([{ ...heading(), props: { title: { $state: 'missing' } } }]);
    const view = await makeView(request, owned, bad, { published: false });
    const checks: string[] = [];
    page.on('request', req => { if (req.url().endsWith('/api/ui-view-validations')) checks.push(req.method()); });
    await open(page, view.name);
    const diagnostics = page.getByTestId('builder-diagnostics');
    await expect(diagnostics.getByRole('button').first()).toBeVisible();
    await expect(page.getByTestId('builder-publish')).toBeDisabled();
    await diagnostics.getByRole('button').first().click();
    await tool(page, 'Outline');
    await expect(page.getByTestId('builder-node-heading')).toHaveAttribute('aria-pressed', 'true');
    expect(checks).toContain('POST');
  });

  test('undo and the unsaved guard', async ({ page, request }) => {
    const view = await makeView(request, owned);
    await open(page, view.name);
    await addFromPalette(page, 'Section');
    await expect(page).toHaveTitle(/\*/);
    await page.keyboard.press('ControlOrMeta+z');
    await tool(page, 'Outline');
    await expect(page.getByTestId('builder-outline').getByRole('listitem')).toHaveCount(1);
    await page.keyboard.press('ControlOrMeta+Shift+z');
    // The builder has the whole width: the menu button opens the menu as a panel (spec p8/36 R13).
    await page.getByRole('button', { name: 'Menu', exact: true }).click();
    await page.getByRole('navigation', { name: 'Setup', exact: true }).getByRole('link', { name: 'Views', exact: true }).click();
    const leaving = page.getByTestId('kn-unsaved');
    await expect(leaving).toBeVisible();
    await leaving.getByRole('button', { name: 'Keep editing' }).click();
    await expect(page.getByTestId('builder-stage')).toBeVisible();
  });

  test('a stale save never overwrites', async ({ page, request }) => {
    const view = await makeView(request, owned);
    await open(page, view.name);
    await addFromPalette(page, 'Section');
    expect((await update(request, 'ui-views', view.id, { displayName: 'Changed elsewhere' })).status).toBe(200);
    await page.getByTestId('builder-save').click();
    await expect(page.getByTestId('kn-edit-conflict')).toBeVisible();
    expect((await stored(request, view.id)).displayName).toBe('Changed elsewhere');
    expect(JSON.stringify((await stored(request, view.id)).definition)).not.toContain('kn.section');
  });

  test('publish is one write and offers the page', async ({ page, request }) => {
    const view = await makeView(request, owned, definition(), { published: false });
    await open(page, view.name);
    await addFromPalette(page, 'Section');
    const writes: string[] = [];
    page.on('request', req => { if (req.url().includes('/api/ui-views/')) writes.push(req.method()); });
    await page.getByTestId('builder-publish').click();
    await expect(page.getByRole('link', { name: 'Open' })).toBeVisible();
    expect(writes.filter(method => method !== 'GET')).toEqual(['PATCH']);
    const saved = await stored(request, view.id);
    expect(saved.published).toBe(true);
    expect(JSON.stringify(saved.definition)).toContain('kn.section');
  });

  test('publish offers a route for the view', forSlice('p2/33'), async ({ page, request }) => {
    const view = await makeView(request, owned, definition(), { published: false });
    await open(page, view.name);
    await page.getByTestId('builder-publish').click();
    await expect(page.getByRole('link', { name: 'Add a route' })).toBeVisible();
  });

  test('preview shows real data and runs no mutation', async ({ page, request }) => {
    const { collection } = await makeRecord(request, owned);
    const listing = { kind: 'component', id: 'list', type: 'kn.record-list', componentVersion: '1.0.0', props: { collection, routes: { list: 'core.app.records', detail: 'core.app.record' } }, slots: {}, events: {} };
    const view = await makeView(request, owned, definition([listing]));
    await open(page, view.name);
    const mutations: string[] = [];
    page.on('request', req => { if (!['GET', 'HEAD'].includes(req.method()) && !req.url().endsWith('/api/ui-view-validations')) mutations.push(req.url()); });
    await page.getByTestId('builder-preview').click();
    await expect(page.getByText('Acceptance subject')).toBeVisible();
    expect(mutations).toEqual([]);
  });

  test('a record page starts from the generated view and is assigned', forSlice('p2/34'), async ({ page, request }) => {
    const { collection, collectionId } = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(shellPath(`/collections/${collectionId}`));
    await page.getByRole('link', { name: 'Record page' }).click();
    // The start asks for a template first; the generated page is preselected (spec p8/33 R13).
    await expect(page.getByTestId('template-builtin')).toBeChecked();
    await page.getByRole('button', { name: 'Create record page' }).click();
    await tool(page, 'Outline');
    await expect(page.getByTestId('builder-outline')).toContainText('Subject');
    await page.getByTestId('builder-publish').click();
    await page.getByRole('button', { name: 'Assign' }).click();
    // The shell holds several live regions (boot, route, builder announcers); match the toast's.
    await expect(page.getByRole('status').filter({ hasText: 'Record page assigned' })).toBeVisible();
    const assigned = rowsOf(await manifest(request), 'ui-slot-assignments').find(row => row.collection === collection);
    expect(assigned).toMatchObject({ slot: 'detail.page' });
    const slots = await api(request, 'GET', `/api/ui-slot-assignments?filter[name][eq]=${encodeURIComponent(String(assigned?.name))}`);
    const row = (slots.body.data as { id: string }[])[0];
    const ref = String((attributes({ data: row }).target as Json).ref);
    const views = await api(request, 'GET', `/api/ui-views?filter[name][eq]=${encodeURIComponent(ref)}`);
    owned.add('ui-views', (views.body.data as { id: string }[])[0].id);
    owned.add('ui-slot-assignments', row.id);
  });

  test('the stage draws the previewed record on a first visit', async ({ page, request }) => {
    const { collectionId } = await makeRecord(request, owned);
    await signIn(page);
    await page.goto(shellPath(`/collections/${collectionId}`));
    await page.getByRole('link', { name: 'Record page' }).click();
    await expect(page.getByTestId('template-builtin')).toBeChecked();
    const created = page.waitForResponse(reply => reply.request().method() === 'POST' && new URL(reply.url()).pathname.endsWith('/api/ui-views'));
    // The record list answers after the page's draft and copy, as on a slow network.
    await page.route(url => /\/api\/[^/]+$/.test(url.pathname) && url.searchParams.get('page[size]') === '25', async route => {
      await new Promise(resolve => setTimeout(resolve, 1_500));
      await route.continue();
    });
    await page.getByRole('button', { name: 'Create record page' }).click();
    owned.add('ui-views', ((await (await created).json()) as { data: { id: string } }).data.id);
    const stage = page.getByTestId('builder-stage');
    await expect(stage.getByTestId('view-node-record')).toContainText('Acceptance subject');
    await expect(stage.getByTestId('view-node-record-error')).toHaveCount(0);
  });

  test('history restores as a new version', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('Original')]));
    expect((await update(request, 'ui-views', view.id, { definition: definition([heading('Changed')]) })).status).toBe(200);
    await open(page, view.name);
    await page.getByTestId('builder-history').click();
    await page.getByTestId('config-history').getByRole('button', { name: 'Revert' }).last().click();
    await page.getByRole('alertdialog').getByRole('button', { name: 'Revert' }).click();
    await expect(page.getByTestId('builder-stage')).toContainText('Original');
    expect(JSON.stringify((await stored(request, view.id)).definition)).toContain('Original');
  });

  test('the builder works by keyboard and passes axe', async ({ page, request }) => {
    const view = await makeView(request, owned, definition([heading('One'), { ...heading('Two'), id: 'second' }]));
    await open(page, view.name);
    const axe = await new AxeBuilder({ page }).analyze();
    expect(axe.violations.filter(item => ['serious', 'critical'].includes(item.impact ?? ''))).toEqual([]);
    await tool(page, 'Outline');
    await page.getByTestId('builder-node-second').focus();
    await page.keyboard.press('Enter');
    await page.getByRole('button', { name: 'Move up' }).press('Enter');
    await page.getByTestId('builder-node-second').focus();
    await page.keyboard.press('Delete');
    await expect(page.getByTestId('builder-node-second')).toHaveCount(0);
    const write = written(page);
    await page.keyboard.press('ControlOrMeta+s');
    expect((await write).ok()).toBe(true);
    await expect(page.getByTestId('builder-save')).toBeDisabled();
    const saved = (await stored(request, view.id)).definition as { nodes: Json[] };
    expect(saved.nodes.map(item => item.id)).toEqual(['heading']);
  });

  test('the builder edits a setup view and its own view', forSlice('p2/41'), async ({ page, request }) => {
    await signIn(page);
    for (const name of ['core.routes', 'core.views.edit']) {
      const found = await api(request, 'GET', `/api/ui-views?filter[name][eq]=${encodeURIComponent(name)}`);
      const row = (found.body.data as { id: string }[])[0];
      const before = attributes({ data: row }).definition;
      await page.goto(editor(name));
      await tool(page, 'Palette');
      await expect(page.getByTestId('builder-palette')).toBeVisible();
      try {
        await addFromPalette(page, 'Section');
        await save(page);
        expect(JSON.stringify((await stored(request, row.id)).definition)).toContain('kn.section');
      } finally {
        expect((await update(request, 'ui-views', row.id, { definition: before })).status).toBe(200);
      }
    }
  });

  test('a member reaches no builder and loads no builder code', async ({ page, request }) => {
    const view = await makeView(request, owned);
    const urls: string[] = [];
    page.on('request', req => urls.push(new URL(req.url()).pathname));
    await signIn(page, true);
    await page.goto(editor(view.name));
    await expect(page.getByTestId('not-found-page')).toBeVisible();
    await expect(page.getByTestId('builder-stage')).toHaveCount(0);
    expect(urls.filter(url => url.includes('/ui/setup/'))).toEqual([]);
    expect(resource((await api(request, 'GET', `/api/ui-views/${view.id}`)).body).id).toBe(view.id);
  });
});

/** A record page of `collection` whose one section has the heading `title`. */
const recordPage = (collection: string, title: string): Json => definition([{ kind: 'component', id: 'page', type: 'kn.record-detail', componentVersion: '1.0.0',
  props: { collection, id: { $route: 'id' } }, events: {}, slots: { body: [{ kind: 'component', id: 'main', type: 'kn.record-section', componentVersion: '1.0.0',
    props: { title }, events: {}, slots: { children: [{ kind: 'component', id: 'subject', type: 'kn.record-field', componentVersion: '1.0.0', props: { field: 'subject' }, slots: {}, events: {} }] } }] } }]);
const viewOf = (ref: string) => ({ kind: 'view', ref });

test.describe('P8.38 slot assignments where the page is edited', forSlice('p8/38'), () => {
  let owned: Owned;
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await owned.drop(); });

  /** The collection's assignment rows, owned from here on: the UI made them. */
  const assignments = async (request: Parameters<typeof api>[0], collection: string): Promise<{ id: string; values: Json }[]> => {
    const reply = await api(request, 'GET', `/api/ui-slot-assignments?filter[collection][eq]=${encodeURIComponent(collection)}`);
    expect(reply.status).toBe(200);
    return (reply.body.data as { id: string }[]).map(row => ({ id: row.id, values: attributes({ data: row }) }));
  };
  /** Deletes what the UI assigned before the views it names. */
  const ownAssignments = (request: Parameters<typeof api>[0], collection: string) => owned.undo(async () => {
    for (const row of await assignments(request, collection)) {
      expect((await api(request, 'DELETE', `/api/ui-slot-assignments/${row.id}`)).status).toBe(204);
    }
  });
  const pagesOf = async (page: Page, collectionId: string) => {
    await signIn(page);
    await page.goto(shellPath(`/collections/${collectionId}`));
    await page.getByRole('link', { name: 'Pages', exact: true }).click();
    await expect(page).toHaveURL(new RegExp(`/collections/${collectionId}/pages$`));
    await expect(page.getByTestId('collection-pages')).toBeVisible();
  };

  test("a collection's pages list who gets what, and say when the generated page shows", async ({ page, request }) => {
    const { collection, collectionId } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection, 'Mine'), { displayName: 'Their page' });
    const profile = await profileName(request, required('MEMBER_PROFILE'));
    const slot = await makeSlot(request, owned, { slot: 'detail.page', collection, profile, target: viewOf(view.name) });
    await pagesOf(page, collectionId);
    const row = page.getByTestId(`assignment-${slot.name}`);
    await expect(row).toContainText(profile);
    await expect(row).toContainText('Their page');
    await expect(page.getByTestId('assignments-page-generated')).toHaveText('Everyone else gets the generated page.');
    await expect(page.getByTestId('assignments-form-generated')).toHaveText('Everyone gets the generated form.');
    const axe = await new AxeBuilder({ page }).analyze();
    expect(axe.violations.filter(item => ['serious', 'critical'].includes(item.impact ?? ''))).toEqual([]);
    await row.getByRole('link', { name: 'Open' }).click();
    await expect(page.getByTestId('builder-stage')).toBeVisible();
    await expect(page.getByTestId('builder-usage')).toHaveText(`Shown to ${profile}`);
    await page.goto(shellPath(`/collections/${collectionId}/pages`));
    await page.getByRole('link', { name: 'Back to the collection' }).click();
    await expect(page).toHaveURL(url => url.pathname === shellPath(`/collections/${collectionId}`));
  });

  test('turning off and removing an assignment brings the generated page back', async ({ page, request }) => {
    const { collection, collectionId, record } = await makeRecord(request, owned);
    const view = await makeView(request, owned, recordPage(collection, 'Arranged'));
    const slot = await makeSlot(request, owned, { slot: 'detail.page', collection, target: viewOf(view.name) });
    const arranged = page.getByRole('heading', { name: 'Arranged' });
    const openRecord = () => page.goto(shellPath(`/app/o/${collection}/${record}`));
    const row = page.getByTestId(`assignment-${slot.name}`);
    await pagesOf(page, collectionId);
    await openRecord();
    await expect(arranged).toBeVisible();
    await page.goto(shellPath(`/collections/${collectionId}/pages`));
    await row.getByRole('button', { name: 'Turn off' }).click();
    await expect(row).toContainText('Inactive');
    await expect(page.getByTestId('assignments-page-generated')).toBeVisible();
    await openRecord();
    await expect(page.getByTestId('field-values')).toBeVisible();
    await expect(arranged).toHaveCount(0);
    await page.goto(shellPath(`/collections/${collectionId}/pages`));
    await row.getByRole('button', { name: 'Turn on' }).click();
    await expect(row.getByRole('button', { name: 'Turn off' })).toBeVisible();
    await openRecord();
    await expect(arranged).toBeVisible();
    await page.goto(shellPath(`/collections/${collectionId}/pages`));
    await row.getByRole('button', { name: 'Remove' }).click();
    const confirm = page.getByRole('alertdialog');
    await expect(confirm).toContainText('Acceptance records · Record page · Everyone');
    await confirm.getByRole('button', { name: 'Remove' }).click();
    await expect(row).toHaveCount(0);
    expect(await assignments(request, collection)).toEqual([]);
    await openRecord();
    await expect(page.getByTestId('field-values')).toBeVisible();
    await expect(arranged).toHaveCount(0);
  });

  test('a tab and a toolbar button are added from the collection', async ({ page, request }) => {
    const { collection, collectionId, record } = await makeRecord(request, owned);
    await makeView(request, owned, definition([heading('In the tab')]), { displayName: `Tab ${collection}` });
    ownAssignments(request, collection);
    await pagesOf(page, collectionId);
    const dialog = page.getByTestId('assignment-dialog');
    await page.getByTestId('assignments-parts-add').click();
    await dialog.getByLabel('Place').selectOption('detail.tab');
    await dialog.getByLabel(/^Shows/).selectOption({ label: `Tab ${collection}` });
    await dialog.getByLabel(/^Tab title/).fill('Extra');
    await dialog.getByTestId('assignment-save').click();
    await expect(dialog).toHaveCount(0);
    await expect(page.getByTestId('assignments-parts')).toContainText(`Extra · Tab ${collection}`);
    await page.getByTestId('assignments-parts-add').click();
    await dialog.getByLabel('Place').selectOption('list.toolbar');
    await dialog.getByLabel(/^Shows/).selectOption('component:kn.action-button');
    await dialog.getByLabel(/^Label/).fill('Toolbar');
    const route = dialog.getByRole('combobox', { name: /^Route/ });
    await route.fill('core.app.home');
    await dialog.getByRole('option', { name: 'core.app.home', exact: true }).click();
    await dialog.getByTestId('assignment-save').click();
    await expect(dialog).toHaveCount(0);
    expect((await assignments(request, collection)).map(row => row.values.slot).sort()).toEqual(['detail.tab', 'list.toolbar']);
    await page.goto(shellPath(`/app/o/${collection}/${record}`));
    await page.getByRole('tab', { name: 'Extra' }).click();
    await expect(page.getByText('In the tab')).toBeVisible();
    await page.goto(shellPath(`/app/o/${collection}`));
    await expect(page.getByRole('link', { name: 'Toolbar' })).toBeVisible();
  });

  test('a page assigned to one profile shows to that profile only', async ({ browser, page, request }) => {
    const fixture = await makeRecord(request, owned);
    const { collection, record } = fixture;
    await grantMemberRead(request, owned, fixture);
    const view = await makeView(request, owned, recordPage(collection, 'For the member'));
    ownAssignments(request, collection);
    const profile = await profileName(request, required('MEMBER_PROFILE'));
    await open(page, view.name);
    await expect(page.getByTestId('builder-usage')).toHaveText('Not used yet');
    await page.getByTestId('builder-usage').click();
    await page.getByTestId('builder-assign-profiles').check();
    await page.getByRole('checkbox', { name: profile, exact: true }).check();
    await page.getByRole('button', { name: 'Assign', exact: true }).click();
    await expect(page.getByTestId('builder-usage')).toHaveText(`Shown to ${profile}`);
    expect((await assignments(request, collection)).map(row => row.values.profile)).toEqual([profile]);
    const arranged = (of: Page) => of.getByRole('heading', { name: 'For the member' });
    // The admin has another profile: the generated page.
    await page.goto(shellPath(`/app/o/${collection}/${record}`));
    await expect(page.getByTestId('field-values')).toBeVisible();
    await expect(arranged(page)).toHaveCount(0);
    const context = await browser.newContext();
    try {
      const member = await context.newPage();
      await signIn(member, true);
      await member.goto(shellPath(`/app/o/${collection}/${record}`));
      await expect(arranged(member)).toBeVisible();
      await expect(member.getByText('Acceptance subject').first()).toBeVisible();
    } finally {
      await context.close();
    }
  });
});
