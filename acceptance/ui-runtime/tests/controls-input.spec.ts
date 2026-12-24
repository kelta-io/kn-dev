/**
 * P2.45 — input and composite controls on a published view: `kn.toggle-input`, `kn.slider-input`,
 * `kn.tag-input`, `kn.signature-input`, `kn.image`, `kn.map`, `kn.scan-input`, `kn.wizard`,
 * `kn.split-view` and `kn.dashboard` (kn-dev spec specs/p2/45-controls-input-composite.md;
 * inventory rows `shell.toggle-input` … `shell.dashboard`).
 *
 * Kelta Next suite, real shell and OIDC sign-in, no intercepted API replies but the signature cases' store
 * address (`httpsStore`). Every describe takes
 * `forSlice('p2/45')`: tagged `@p2-45`, skipped until the stack has built the slice. The signature
 * cases also need kn-files (spec p6/04): their describe takes `forSlice('p6/04')`, so they are
 * Phase 6 gate cases (acceptance/gate/README.md → Later-phase cases).
 *
 * Fixture (this file's own): a `sites` collection (name STRING, active BOOLEAN, level INTEGER,
 * labels MULTI_PICKLIST red/green/blue, where GEOLOCATION, code STRING, signature JSON) with three
 * rows, two of them active. The member (UI_MEMBER_*) may read sites but not edit them. The stack has
 * no `ui.map.tile-url` (the seeded default). Environment: ../support/runtime.ts's (UI_BASE_URL,
 * UI_TENANT_SLUG, API_TOKEN, MEMBER_TOKEN, UI_USERNAME, UI_PASSWORD, UI_MEMBER_USERNAME,
 * UI_MEMBER_PASSWORD).
 */
import type { APIRequestContext, Page } from '@playwright/test';
import { forSlice } from '../support/slices';
import { api, createView, definition, dropView, expect, path, signIn, test, type Json } from '../support/runtime';
import { createCollection, createRecord, dropCollection, type OwnedCollection } from '../support/config';

const access = { canRead: true, canCreate: true, canEdit: true, canDelete: true };
const readOnly = { canRead: true, canCreate: false, canEdit: false, canDelete: false };
const colours = { values: ['red', 'green', 'blue'].map(value => ({ value, label: `Colour ${value}`, active: true })) };
const MAJOR2 = new Set(['kn.wizard', 'kn.wizard-step']);

const node = (id: string, type: string, props: Json, slots: Json = {}, events: Json = {}): Json => ({
  kind: 'component', id, type, componentVersion: MAJOR2.has(type) ? '2.0.0' : '1.0.0', props, slots, events,
});
const entry = (type: string | string[], extra: Json, value: unknown): Json => ({ schema: { type, ...extra }, default: value });

/** Requests the page makes, as `METHOD path?query`. */
function requests(page: Page): string[] {
  const seen: string[] = [];
  page.on('request', (sent) => { const url = new URL(sent.url()); seen.push(`${sent.method()} ${url.pathname}${url.search}`); });
  return seen;
}

const STORE = 'https://store.example.test';

/**
 * Shows the browser the stack's http store at an https origin, as every deployment's is: the client
 * uploads to https origins of `edge.connect-origins` only (p2/45 R4, R44). The effective setting and
 * the created attachment's link name `STORE`, and an upload there goes on to the real store unchanged,
 * so the presigned link, its headers and the bytes are checked by it. `body`, not `json`, keeps the
 * replies' media type, which the shell checks.
 */
async function httpsStore(page: Page): Promise<void> {
  let real = '';
  // An unset setting is served with its default, so its row is always there.
  await page.route(url => url.pathname.endsWith('/api/me/settings'), async route => {
    const answer = await route.fetch();
    const body = await answer.json() as { data: { id: string; attributes: Json }[] };
    const origins = body.data.find(row => row.id === 'edge.connect-origins');
    if (origins === undefined) throw new Error('the shell is not served edge.connect-origins');
    origins.attributes.value = [STORE];
    await route.fulfill({ response: answer, body: JSON.stringify(body) });
  });
  await page.route(url => url.pathname.endsWith('/modules/kn-files/attachments'), async route => {
    if (route.request().method() !== 'POST') return route.continue();
    const answer = await route.fetch();
    const body = await answer.json() as { data: { meta: { upload: { url: string } } } };
    const link = new URL(body.data.meta.upload.url);
    real = link.origin;
    body.data.meta.upload.url = `${STORE}${link.pathname}${link.search}`;
    // The answer's own length no longer holds, and the client refuses an answer cut short of it.
    const { 'content-length': _length, ...headers } = answer.headers();
    return route.fulfill({ status: answer.status(), headers, body: JSON.stringify(body) });
  });
  await page.route(`${STORE}/**`, async route => {
    const sent = route.request();
    const answer = await page.request.fetch(sent.url().replace(STORE, real), {
      method: sent.method(), headers: await sent.allHeaders(), data: sent.postDataBuffer() ?? undefined, failOnStatusCode: false, maxRedirects: 0 });
    await route.fulfill({ status: answer.status(), headers: { ...answer.headers(), 'access-control-allow-origin': '*' }, body: await answer.body() });
  });
}

test.describe('P2.45 input and composite controls', forSlice('p2/45'), () => {
  let sites: OwnedCollection | null = null;
  const ids: string[] = [];
  const owned: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const request = await playwright.request.newContext();
    try {
      sites = await createCollection(request, [
        { name: 'name', type: 'STRING' },
        { name: 'active', type: 'BOOLEAN' },
        { name: 'level', type: 'INTEGER' },
        { name: 'labels', type: 'MULTI_PICKLIST', picklist: colours },
        { name: 'where', type: 'GEOLOCATION' },
        { name: 'code', type: 'STRING' },
        { name: 'signature', type: 'JSON' },
      ], access, readOnly);
      const rows: Json[] = [
        { name: 'North site', active: true, level: 3, labels: ['red'], where: { latitude: 52.1, longitude: 5.1 }, code: 'SITE-001' },
        { name: 'South site', active: true, level: 7, labels: [], where: { latitude: 48.8, longitude: 2.3 }, code: 'SITE-002' },
        { name: 'Closed site', active: false, level: 1, labels: ['blue'], code: 'SITE-003' },
      ];
      for (const row of rows) ids.push(await createRecord(request, sites.name, row));
    } finally {
      await request.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    const request = await playwright.request.newContext();
    try {
      for (const id of owned) await dropView(request, id);
      if (sites !== null) await dropCollection(request, sites);
    } finally {
      await request.dispose();
    }
  });

  function name(): string {
    if (sites === null) throw new Error('fixture not created');
    return sites.name;
  }

  async function view(request: APIRequestContext, def: Json): Promise<string> {
    const made = await createView(request, def);
    owned.push(made.id);
    return made.name;
  }

  const list = (id: string, extra: Json = {}): Json => node(id, 'kn.record-list', {
    collection: name(), routes: { list: 'core.app.records', detail: 'core.app.record' }, ...extra,
  });
  /** A record form over the first site with `controls` in one section. */
  const form = (controls: Json[], id = ids[0], columns?: number): Json => node('form', 'kn.record-form', { collection: name(), id }, {
    sections: [node('main', 'kn.record-section', { title: 'Site', ...(columns === undefined ? {} : { columns }) }, { children: controls })],
  });
  async function attributesOf(request: APIRequestContext, id: string): Promise<Json> {
    const read = await api(request, 'GET', `/api/${name()}/${id}`);
    return (read.body.data as Json).attributes as Json;
  }
  async function patch(request: APIRequestContext, id: string, attributes: Json): Promise<void> {
    const reply = await api(request, 'PATCH', `/api/${name()}/${id}`, { data: { type: name(), id, attributes } });
    expect(reply.status).toBe(200);
  }

  test('a toggle writes a boolean entry and a list bound to it narrows', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([
        node('onlyActive', 'kn.toggle-input', { state: 'onlyActive', label: 'Active only' }),
        list('list', { fixedFilters: [{ field: 'active', op: 'eq', value: { $state: 'onlyActive' } }] }),
      ]),
      state: { onlyActive: entry('boolean', {}, false) },
    });
    await signIn(page);
    await page.goto(path(key));
    const toggle = page.getByRole('switch', { name: 'Active only' });
    await expect(toggle).toHaveAttribute('aria-checked', 'false');
    await expect(page.getByTestId('view-node-list')).toContainText('Closed site');
    await toggle.focus();
    await page.keyboard.press('Space');
    await expect(toggle).toHaveAttribute('aria-checked', 'true');
    await expect(page.getByTestId('view-node-list')).toContainText('North site');
    await expect(page.getByTestId('view-node-list')).not.toContainText('Closed site');
  });

  test('a toggle in a record form saves its field', async ({ request, page }) => {
    const key = await view(request, definition([form([node('active', 'kn.toggle-input', { field: 'active', label: 'Active' })], ids[2])]));
    await signIn(page);
    await page.goto(path(key));
    await page.getByRole('switch', { name: 'Active' }).click();
    await page.getByTestId('save-button').click();
    await expect.poll(async () => (await attributesOf(request, ids[2])).active).toBe(true);
    await patch(request, ids[2], { active: false });
  });

  test('slider keys move by step and page and write the entry', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([
        node('lvl', 'kn.slider-input', { state: 'minLevel', label: 'Minimum level', min: 0, max: 10, step: 1 }),
        list('list', { fixedFilters: [{ field: 'level', op: 'gte', value: { $state: 'minLevel' } }] }),
      ]),
      state: { minLevel: entry('integer', { minimum: 0, maximum: 10 }, 0) },
    });
    await signIn(page);
    await page.goto(path(key));
    const slider = page.getByRole('slider', { name: 'Minimum level' });
    await expect(slider).toHaveAttribute('aria-valuenow', '0');
    await slider.focus();
    await page.keyboard.press('ArrowRight');
    await expect(slider).toHaveAttribute('aria-valuenow', '1');
    await page.keyboard.press('PageUp');
    await expect(slider).toHaveAttribute('aria-valuenow', '2');
    await page.keyboard.press('ArrowRight');
    await page.keyboard.press('ArrowRight');
    await expect(slider).toHaveAttribute('aria-valuenow', '4');
    // R8: the entry is written after the pause; level ≥ 4 leaves only South site.
    await expect(page.getByTestId('view-node-list')).not.toContainText('North site');
    await expect(page.getByTestId('view-node-list')).toContainText('South site');
    await page.keyboard.press('End');
    await expect(slider).toHaveAttribute('aria-valuenow', '10');
  });

  test('tag input over a multi-picklist field adds chips, removes with Backspace and saves', async ({ request, page }) => {
    // One column: the field is wider than 600 px, the medium-and-up combobox (R10, R11; a field of the
    // default two columns is compact in a 1280 px window and opens a sheet instead).
    const key = await view(request, definition([form([node('tags', 'kn.tag-input', { field: 'labels', label: 'Labels' })], ids[0], 1)]));
    await signIn(page);
    await page.goto(path(key));
    const tags = page.getByTestId('view-node-tags');
    await expect(tags.getByTestId('kn-tag-input-chip')).toHaveText(['Colour red']);
    const combo = tags.getByRole('combobox', { name: 'Labels' });
    await combo.click();
    await expect(page.getByRole('listbox')).toHaveAttribute('aria-multiselectable', 'true');
    await page.getByRole('option', { name: 'Colour green' }).click();
    await page.getByRole('option', { name: 'Colour blue' }).click();
    await expect(tags.getByTestId('kn-tag-input-chip')).toHaveText(['Colour red', 'Colour green', 'Colour blue']);
    await page.keyboard.press('Escape');
    await combo.focus();
    await page.keyboard.press('Backspace');
    await page.keyboard.press('Backspace');
    await expect(tags.getByTestId('kn-tag-input-chip')).toHaveText(['Colour red', 'Colour green']);
    await expect(tags.getByRole('button', { name: /Remove Colour red/ })).toBeVisible();
    await page.getByTestId('save-button').click();
    await expect.poll(async () => (await attributesOf(request, ids[0])).labels).toEqual(['red', 'green']);
    await patch(request, ids[0], { labels: ['red'] });
  });

  // The signature cases need kn-files (spec p6/04), so they belong to the Phase 6 gate.
  test.describe('signatures', forSlice('p6/04'), () => {
    // `httpsStore`'s origin is not the stack's, so its CSP would refuse it: kn-edge's own tests cover
    // the CSP (`kn_edge_core::headers`).
    test.use({ bypassCSP: true });

    const signatureView = () => definition([node('page', 'kn.record-detail', { collection: name(), id: ids[1] }, {
      body: [node('sig', 'kn.signature-input', { label: 'Inspector signature', consent: 'I confirm the inspection.', field: 'signature' })],
    })]);

    test('a drawn signature is stored in kn-files and linked in the field', async ({ request, page }) => {
      const key = await view(request, signatureView());
      await signIn(page);
      const seen = requests(page);
      await httpsStore(page);
      await page.goto(path(key));
      const pad = page.getByTestId('kn-signature-pad');
      await expect(pad).toHaveAccessibleDescription(/I confirm the inspection/);
      await expect(page.getByTestId('kn-signature-sign')).toBeDisabled();
      const box = await pad.boundingBox();
      if (box === null) throw new Error('pad not laid out');
      await page.mouse.move(box.x + 20, box.y + box.height / 2);
      await page.mouse.down();
      for (let step = 1; step <= 20; step++) await page.mouse.move(box.x + 20 + step * (box.width - 40) / 20, box.y + box.height / 2 + (step % 2 ? 10 : -10));
      await page.mouse.up();
      await page.getByTestId('kn-signature-sign').click();
      await expect(page.getByTestId('kn-signature-current')).toContainText(/Signed by/);
      // R14: create, then complete, through kn-files' routes; the bytes went to the presigned link.
      expect(seen.some(line => /^POST .*\/modules\/kn-files\/attachments$/.test(line))).toBe(true);
      expect(seen.some(line => /^POST .*\/modules\/kn-files\/attachments\/[^/]+\/completions$/.test(line))).toBe(true);
      expect(seen.some(line => line.startsWith('PUT '))).toBe(true);
      const linked = (await attributesOf(request, ids[1])).signature as Json;
      expect(linked).toMatchObject({ method: 'drawn', attachment: expect.any(String), sha256: expect.stringMatching(/^[0-9a-f]{64}$/) });
      const stored = await api(request, 'GET', `/modules/kn-files/attachments/${String(linked.attachment)}`);
      expect((stored.body.data as Json).attributes).toMatchObject({ status: 'STORED', contentType: 'image/png', sha256: linked.sha256 });
    });

    test('a typed signature signs with the keyboard only', async ({ request, page }) => {
      const key = await view(request, signatureView());
      await signIn(page);
      await httpsStore(page);
      await page.goto(path(key));
      await page.getByTestId('kn-signature-typed').focus();
      await page.keyboard.press('Enter');
      await page.getByRole('textbox', { name: /type your full name/i }).fill('Alex Example');
      await page.keyboard.press('Tab');
      await page.getByTestId('kn-signature-sign').focus();
      await page.keyboard.press('Enter');
      await expect(page.getByTestId('kn-signature-current')).toContainText(/Signed by/);
      // The drawn signature of the case before already reads "Signed by": the record tells when it changed.
      await expect.poll(async () => ((await attributesOf(request, ids[1])).signature as Json).method).toBe('typed');
    });

    test('a member without edit sees the signature read-only', async ({ request, page }) => {
      const key = await view(request, signatureView());
      await signIn(page, true);
      await page.goto(path(key));
      await expect(page.getByTestId('kn-signature-pad')).toHaveCount(0);
      await expect(page.getByTestId('kn-signature-sign')).toHaveCount(0);
    });
  });

  test('an image loads https only, falls back at the same size, and has its alt', async ({ request, page }) => {
    const key = await view(request, definition([
      node('plain', 'kn.image', { url: 'http://insecure.example.test/a.png', alt: 'Insecure picture', aspect: '16:9', size: 'md' }),
      node('broken', 'kn.image', { url: 'https://images.example.test/missing.png', alt: 'Missing picture', aspect: '16:9', size: 'md' }),
      node('deco', 'kn.image', { url: 'https://images.example.test/deco.png', decorative: true, aspect: '1:1', size: 'sm' }),
    ]));
    await signIn(page);
    const seen = requests(page);
    await page.goto(path(key));
    // R20: an http: URL never loads.
    await expect(page.getByTestId('view-node-plain').getByTestId('kn-image')).toHaveAttribute('data-state', 'fallback');
    expect(seen.some(line => line.includes('insecure.example.test'))).toBe(false);
    const broken = page.getByTestId('view-node-broken').getByTestId('kn-image');
    await expect(broken).toHaveAttribute('data-state', 'fallback');
    await expect(broken).toContainText('Missing picture');
    const size = await broken.boundingBox();
    expect(size === null ? 0 : Math.round(size.width / size.height * 9)).toBe(16);
    await expect(page.getByTestId('view-node-deco').locator('img')).toHaveAttribute('alt', '');
  });

  test('ui.map.tile-url needs ui.map.attribution', async ({ request }) => {
    const reply = await api(request, 'POST', '/api/admin/setting-values', { data: { type: 'setting-values', attributes: {
      key: 'ui.map.tile-url', scope: 'tenant', value: 'https://tiles.example.test/{z}/{x}/{y}.png',
    } } });
    expect(reply.status).toBe(400);
  });

  test('a map without a tile provider shows the points list; choosing a point writes the selection', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([
        node('map', 'kn.map', {
          source: 'all', rows: ['data'], location: ['attributes', 'where'], label: ['attributes', 'name'], selectState: 'picked',
        }),
        node('detail', 'kn.record-detail', { collection: name(), id: { $state: 'picked' } }),
      ]),
      state: { picked: entry(['string', 'null'], { maxLength: 100 }, null) },
      sources: { all: { kind: 'query', collection: name(), select: ['name', 'where'], pageSize: 50 } },
    });
    await signIn(page);
    await page.goto(path(key));
    const map = page.getByTestId('view-node-map');
    const points = map.getByTestId('kn-map-list');
    await expect(points.getByRole('button')).toHaveText(['North site', 'South site']);
    // R27: the row without a location is counted, not drawn.
    await expect(map).toContainText(/1/);
    await expect(map.getByTestId('kn-map-marker')).toHaveCount(0);
    await points.getByRole('button', { name: 'South site' }).click();
    await expect(page.getByTestId('view-node-detail')).toContainText('South site');
  });

  test('scan input without a scanner offers manual entry, checks the pattern and fires scan', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([
        node('scan', 'kn.scan-input', { state: 'code', label: 'Site code', pattern: '^SITE-[0-9]{3}$' }, {}, { scan: ['found'] }),
        list('list', { fixedFilters: [{ field: 'code', op: 'eq', value: { $state: 'code' } }] }),
      ]),
      state: { code: entry(['string', 'null'], { maxLength: 100 }, null) },
      actions: { found: { kind: 'toast', message: 'Scanned', severity: 'info' } },
    });
    await signIn(page);
    await page.goto(path(key));
    // The browser under test has no camera: no scan button, the manual field is the input.
    await expect(page.getByTestId('kn-scan-input-scan')).toHaveCount(0);
    const manual = page.getByTestId('kn-scan-input-manual');
    await manual.fill('nonsense');
    await manual.press('Enter');
    await expect(page.getByTestId('view-node-scan')).toContainText(/match/i);
    await manual.fill('SITE-002');
    await manual.press('Enter');
    await expect(page.getByTestId('view-node-list')).toContainText('South site');
    await expect(page.getByTestId('view-node-list')).not.toContainText('North site');
    await expect(page.getByText('Scanned', { exact: true })).toBeVisible();
  });

  test('a wizard over a record form checks each step, keeps values on Back and submits', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([node('newForm', 'kn.record-form', { collection: name() }, {
        sections: [node('sec', 'kn.record-section', { title: 'Site' }, { children: [
          node('wiz', 'kn.wizard', { label: 'New site' }, {
            steps: [
              node('s1', 'kn.wizard-step', { key: 'basics', title: 'Basics' }, { children: [
                node('c-name', 'kn.record-control', { field: 'name', required: true }),
              ] }),
              node('s2', 'kn.wizard-step', { key: 'details', title: 'Details' }, { children: [
                node('c-level', 'kn.slider-input', { field: 'level', label: 'Level', min: 0, max: 10 }),
              ] }),
            ],
          }, { submit: ['save'], done: ['home'] }),
        ] })],
      })]),
      actions: { save: { kind: 'submitForm', nodeId: 'newForm' }, home: { kind: 'navigate', routeId: 'core.app' } },
    });
    await signIn(page);
    await page.goto(path(key));
    const wizard = page.getByTestId('view-node-wiz');
    await expect(wizard.getByRole('navigation').locator('[aria-current="step"]')).toContainText('Basics');
    await wizard.getByTestId('kn-wizard-next').click();
    // R33: the required name blocks Next and takes focus.
    await expect(wizard.locator('[aria-current="step"]')).toContainText('Basics');
    await expect(page.getByTestId('view-node-c-name').locator('input')).toBeFocused();
    await page.getByTestId('view-node-c-name').locator('input').fill('Wizard site');
    await wizard.getByTestId('kn-wizard-next').click();
    await expect(wizard.locator('[aria-current="step"]')).toContainText('Details');
    await expect(wizard.getByRole('heading', { name: 'Details' })).toBeFocused();
    await wizard.getByTestId('kn-wizard-back').click();
    await expect(page.getByTestId('view-node-c-name').locator('input')).toHaveValue('Wizard site');
    await wizard.getByTestId('kn-wizard-next').click();
    await wizard.getByTestId('kn-wizard-submit').click();
    await expect(page).not.toHaveURL(new RegExp(encodeURIComponent(key)));
    const made = await api(request, 'GET', `/api/${name()}?filter[name][eq]=${encodeURIComponent('Wizard site')}`);
    expect((made.body.data as Json[]).length).toBe(1);
  });

  test('a split view shows the chosen record beside the list, and one pane with Back at compact', async ({ request, page }) => {
    const key = await view(request, {
      ...definition([node('split', 'kn.split-view', {
        selectionState: 'chosen', primaryLabel: 'Sites', detailLabel: 'Site', emptyTitle: 'Choose a site',
      }, {
        primary: [list('list', { selectState: 'chosen' })],
        detail: [node('detail', 'kn.record-detail', { collection: name(), id: { $state: 'chosen' } })],
      })]),
      state: { chosen: entry(['string', 'null'], { maxLength: 100 }, null) },
    });
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    const seen = requests(page);
    await page.goto(path(key));
    const detail = page.getByRole('region', { name: 'Site', exact: true });
    await expect(detail).toContainText('Choose a site');
    // R38: no detail read while nothing is chosen.
    expect(seen.some(line => line.startsWith(`GET `) && /\/api\/[^/]+\/[0-9a-f-]{36}/.test(line))).toBe(false);
    await expect(page.getByRole('separator')).toHaveAttribute('aria-valuenow', '35');
    await page.getByRole('region', { name: 'Sites' }).getByText('North site').click();
    await expect(detail).toContainText('North site');
    await expect(page.getByRole('region', { name: 'Sites' })).toBeVisible();
    // Compact: one pane at a time; Back clears the selection.
    await page.setViewportSize({ width: 390, height: 800 });
    await expect(page.getByRole('region', { name: 'Sites' })).toHaveCount(0);
    await page.getByTestId('kn-split-view-back').click();
    await expect(page.getByRole('region', { name: 'Sites' })).toBeVisible();
    await expect(detail).toHaveCount(0);
  });

  test('a dashboard flows tiles in reading order and drops to one column at compact', async ({ request, page }) => {
    const stat = (id: string, label: string): Json => node(id, 'kn.stat', { label, value: { $source: id, path: ['data', 'attributes', 'total'] } });
    const tile = (id: string, span: number, child: Json): Json => node(`tile-${id}`, 'kn.dashboard-tile', { title: `Tile ${id}`, span }, { child: [child] });
    const key = await view(request, {
      ...definition([node('dash', 'kn.dashboard', { title: 'Sites overview', columns: 4 }, {
        tiles: [
          tile('a', 1, stat('a', 'All sites')),
          tile('b', 2, node('b', 'kn.progress', { label: 'Level', value: 7, max: 10 })),
          tile('c', 1, stat('c', 'Active sites')),
          tile('d', 4, list('d')),
        ],
      })]),
      sources: {
        a: { kind: 'aggregate', collection: name() },
        c: { kind: 'aggregate', collection: name(), filter: { active: { eq: true } } },
      },
    });
    await signIn(page);
    await page.setViewportSize({ width: 1280, height: 900 });
    const seen = requests(page);
    await page.goto(path(key));
    const dash = page.getByRole('region', { name: 'Sites overview' });
    await expect(dash.getByTestId('kn-dashboard-tile')).toHaveCount(4);
    await expect(dash.getByTestId('kn-dashboard-tile').nth(1)).toHaveAttribute('data-span', '2');
    await expect(page.getByTestId('view-node-c').getByTestId('kn-stat-value')).toHaveText('2');
    // R43: one read per tile source (the shell's approvals badge reads its own aggregate).
    expect(seen.filter(line => line.startsWith('GET ') && line.includes(`/${name()}/_aggregate`)).length).toBe(2);
    const xs = async () => Promise.all((await dash.getByTestId('kn-dashboard-tile').all()).map(async t => (await t.boundingBox())?.x ?? -1));
    const wide = await xs();
    expect(wide[0]).toBeLessThan(wide[1]);
    await page.setViewportSize({ width: 390, height: 900 });
    await expect.poll(async () => new Set((await xs()).slice(1)).size).toBe(1);
  });
});
