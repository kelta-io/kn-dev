/** Draft browser jobs: actual shell/OIDC, no intercepted successful API replies. */
import AxeBuilder from '@axe-core/playwright';
import { withCollectionPrefix } from '../../support/wire';
import { forSlice } from '../support/slices';
import { api, createView, definition, dropView, expect, heading, name, path, resource, signIn, test, type Json } from '../support/runtime';
const text = (id: string, value: unknown): Json => ({ kind: 'text', id, value });
const section = (id: string, title: string, children: Json[], extra: Json = {}): Json => ({
  kind: 'component', id, type: 'kn.section', componentVersion: '1.0.0', props: { title }, slots: { children }, events: {}, ...extra,
});
const button = (id: string, label: string, action: string): Json => ({
  kind: 'component', id, type: 'kn.button', componentVersion: '1.0.0', props: {},
  slots: { children: [text(`${id}Label`, label)] }, events: { click: [action] },
});

/** Actual catalog table primitives: a compact business list, not a blank page or spinner. */
const tableNode = (id: string, type: string, children: Json[]): Json => ({
  kind: 'component', id, type, componentVersion: '1.0.0', props: {}, slots: { children }, events: {},
});
function workTable(): Json {
  return tableNode('queueTable', 'kn.table', [
    tableNode('queueHead', 'kn.table-head', [tableNode('queueHeaderRow', 'kn.table-row', [
      tableNode('queueTitleHeader', 'kn.table-header-cell', [text('queueTitleLabel', 'Item')]),
      tableNode('queueStatusHeader', 'kn.table-header-cell', [text('queueStatusLabel', 'Status')]),
    ])]),
    tableNode('queueBody', 'kn.table-body', Array.from({ length: 6 }, (_, i) => tableNode(`queueRow${i}`, 'kn.table-row', [
      tableNode(`queueTitle${i}`, 'kn.table-cell', [text(`queueTitleText${i}`, `Review item ${i + 1}`)]),
      tableNode(`queueStatus${i}`, 'kn.table-cell', [text(`queueStatusText${i}`, 'Pending')]),
    ]))),
  ]);
}

test.describe('P2.29 custom pages in the app', forSlice('p2/29'), () => {
  const owned = new Map<string, string[]>();
  test.afterEach(async ({ request }, info) => {
    for (const id of owned.get(info.testId) ?? []) await dropView(request, id);
    owned.delete(info.testId);
  });
  async function make(request: Parameters<typeof createView>[0], testId: string, def: Json) {
    const view = await createView(request, def);
    owned.set(testId, [...(owned.get(testId) ?? []), view.id]);
    return view;
  }

  test('published dense layout deep-links refreshes and keeps stable node identities', async ({ request, page }, info) => {
    const view = await make(request, info.testId, definition([heading('Work queue'),
      section('summary', 'Queue summary', [text('summaryText', '12 items awaiting review')]),
      section('details', 'Current selection', [text('detailsText', 'Choose an item from the list')]),
      workTable(),
    ]));
    await signIn(page);
    await page.goto(path(view.name));
    const root = page.getByTestId('view-runtime');
    await expect(root).toBeVisible();
    await expect(root.getByRole('heading', { name: 'Work queue', exact: true })).toBeVisible();
    await expect(root.getByRole('region', { name: 'Queue summary' })).toContainText('12 items');
    await expect(root.getByRole('table').getByRole('row')).toHaveCount(7);
    await expect(root.getByRole('columnheader', { name: 'Item', exact: true })).toBeVisible();
    const ids = await root.locator('[data-testid^="view-node-"]').evaluateAll(nodes => nodes.map(n => n.getAttribute('data-testid')));
    expect(new Set(ids).size).toBe(ids.length);
    await page.reload();
    await expect(page.getByTestId('view-node-summary')).toContainText('12 items awaiting review');
    await expect(page.getByTestId('view-node-details')).toBeVisible();
    await expect(page.getByTestId('view-loading')).not.toBeVisible();
    const violations = (await new AxeBuilder({ page }).include('[data-testid="view-runtime"]').analyze()).violations;
    expect(violations).toEqual([]);
    await page.setViewportSize({ width: 390, height: 844 });
    expect(await root.evaluate(el => el.scrollWidth <= el.clientWidth + 1)).toBe(true);
  });

  test('keyboard event action changes only local state and preserves trigger focus', async ({ request, page }, info) => {
    const def = { ...definition([heading(), button('show', 'Show details', 'showDetails'),
      section('details', 'Details', [text('detailText', 'Selected record')], { visible: { $state: 'detailsVisible' } }),
    ]), state: { detailsVisible: { schema: { type: 'boolean' }, default: false } }, actions: { showDetails: { kind: 'setState', name: 'detailsVisible', value: true } } };
    const view = await make(request, info.testId, def);
    await signIn(page);
    const mutations: string[] = [];
    page.on('request', req => { if (['POST', 'PATCH', 'DELETE'].includes(req.method()) && new URL(req.url()).pathname.includes('/api/')) mutations.push(req.method()); });
    await page.goto(path(view.name));
    const trigger = page.getByRole('button', { name: 'Show details', exact: true });
    await expect(trigger).toBeVisible();
    await expect(page.getByTestId('view-node-details')).not.toBeVisible();
    await trigger.focus();
    await page.keyboard.press('Enter');
    await expect(page.getByTestId('view-node-details')).toContainText('Selected record');
    await expect(trigger).toBeFocused();
    expect(mutations).toEqual([]);
  });

  test('formula visibility loads shared WASM and resolves strict booleans', async ({ request, page }, info) => {
    const view = await make(request, info.testId, definition([heading(),
      section('visible', 'Visible formula result', [text('visibleText', 'Shared engine result')], { visible: { $formula: '1 = 1' } }),
      section('hidden', 'Hidden formula result', [text('hiddenText', 'Must not render')], { visible: { $formula: '1 = 2' } }),
    ]));
    await signIn(page);
    const wasm: string[] = [];
    page.on('response', response => { if (new URL(response.url()).pathname.endsWith('.wasm') && response.status() === 200) wasm.push(response.url()); });
    await page.goto(path(view.name));
    await expect(page.getByTestId('view-node-visible')).toContainText('Shared engine result');
    await expect(page.getByTestId('view-node-hidden')).not.toBeVisible();
    expect(wasm.length).toBeGreaterThan(0);
  });

  test('hidden subtree starts no source query or mount mutation', async ({ request, page }, info) => {
    const view = await make(request, info.testId, { ...definition([heading(),
      section('hidden', 'Hidden source', [text('hiddenValue', { $source: 'privateRows', path: ['data', 0, 'id'] })], { visible: false }),
    ]), sources: { privateRows: { kind: 'query', collection: 'users', select: ['id'], pageSize: 1 } } });
    await signIn(page);
    const calls: string[] = [];
    page.on('request', req => { const url = new URL(req.url()); if (/\/api\/users(?:\/|$)/.test(url.pathname) || (['POST', 'PATCH', 'DELETE'].includes(req.method()) && url.pathname.includes('/api/'))) calls.push(req.method()); });
    await page.goto(path(view.name));
    await expect(page.getByTestId('view-runtime')).toBeVisible();
    await expect(page.getByRole('heading', { name: 'Work queue', exact: true })).toBeVisible();
    await expect(page.getByTestId('view-node-hidden')).not.toBeVisible();
    expect(calls).toEqual([]);
  });

  test('explicit control read enables source-backed visibility without fetching hidden consumer data', async ({ request, page }, info) => {
    const guard = (expected: string) => ({ $formula: `key = '${expected}'`, inputs: { key: { $source: 'catalog', path: ['data', 0, 'attributes', 'name'] } } });
    const view = await make(request, info.testId, { ...definition([heading(),
      section('enabled', 'Enabled by control', [text('enabledValue', 'Authorized control result')], { visible: guard('users') }),
      section('hidden', 'Hidden consumer', [text('hiddenValue', { $source: 'privateRows', path: ['data', 0, 'id'] })], { visible: guard('not-users') }),
    ]), sources: {
      catalog: { kind: 'query', activation: 'control', collection: 'collections', select: ['name'], filter: { name: { eq: 'users' } }, pageSize: 1 },
      privateRows: { kind: 'query', activation: 'consumer', collection: 'users', select: ['id'], pageSize: 1 },
    } });
    await signIn(page);
    const controls: URL[] = [], consumers: URL[] = [];
    page.on('request', req => { const url = new URL(req.url()); if (url.pathname.endsWith('/api/collections') && url.searchParams.has('filter[name][eq]')) controls.push(url); if (url.pathname.endsWith('/api/users')) consumers.push(url); });
    await page.goto(path(view.name));
    await expect(page.getByTestId('view-node-enabledValue')).toHaveText('Authorized control result');
    await expect(page.getByTestId('view-node-hidden')).not.toBeVisible();
    expect(controls).toHaveLength(1);
    expect(consumers).toHaveLength(0);
  });

  test('authorized bounded query resolves through the ordinary metadata record API', async ({ request, page }, info) => {
    const view = await make(request, info.testId, { ...definition([heading(),
      section('source', 'Source data', [text('sourceValue', { $source: 'rows', path: ['data', 0, 'attributes', 'name'] })]),
    ]), sources: { rows: { kind: 'query', collection: 'collections', select: ['name'], filter: { name: { eq: 'users' } }, pageSize: 1 } } });
    await signIn(page);
    const queries: URL[] = [];
    page.on('request', req => { const url = new URL(req.url()); if (url.pathname.endsWith('/api/collections') && url.searchParams.has('filter[name][eq]')) queries.push(url); });
    await page.goto(path(view.name));
    await expect(page.getByTestId('view-node-sourceValue')).toHaveText('users');
    expect(queries).toHaveLength(1);
    expect(queries[0]?.searchParams.get('filter[name][eq]')).toBe('users');
    expect(queries[0]?.searchParams.get('page[size]')).toBe('1');
  });

  test('member denied source has a local error without escalating data or blanking siblings', async ({ request, page }, info) => {
    const collectionName = name();
    const made = await withCollectionPrefix(collectionName, idPrefix => api(request, 'POST', '/api/collections',
      { data: { type: 'collections', attributes: { name: collectionName, displayName: 'Owned denied source', idPrefix } } }));
    expect(made.status).toBe(201);
    const id = String(resource(made.body).id);
    let viewId: string | undefined;
    try {
      const view = await make(request, info.testId, { ...definition([heading('Public heading'),
        section('source', 'Private data', [text('sourceValue', { $source: 'rows', path: ['data', 0, 'id'] })]),
      ]), sources: { rows: { kind: 'query', collection: collectionName, select: ['id'], pageSize: 1 } } });
      viewId = view.id;
      await signIn(page, true);
      await page.goto(path(view.name));
      await expect(page.getByRole('heading', { name: 'Public heading', exact: true })).toBeVisible();
      await expect(page.getByTestId('view-node-sourceValue-error')).toBeVisible();
      await expect(page.getByTestId('view-node-source')).toContainText('Private data');
      // No object grant is created by this fixture; permission to render is not data access.
    } finally {
      if (viewId) await dropView(request, viewId);
      const deleted = await api(request, 'DELETE', `/api/collections/${id}?confirmDestructive=true`);
      expect([204, 404]).toContain(deleted.status);
    }
  });

  test('out-of-band definition edit replaces the live view within five seconds', async ({ request, page }, info) => {
    const view = await make(request, info.testId, definition([heading('Original view')]));
    await signIn(page);
    await page.goto(path(view.name));
    await expect(page.getByRole('heading', { name: 'Original view', exact: true })).toBeVisible();
    const changed = await api(request, 'PATCH', `/api/ui-views/${view.id}`, { data: { type: 'ui-views', id: view.id, attributes: { definition: definition([heading('Updated view')]) } } });
    expect(changed.status).toBe(200);
    await expect(page.getByRole('heading', { name: 'Updated view', exact: true })).toBeVisible({ timeout: 5000 });
    await expect(page.getByRole('heading', { name: 'Original view', exact: true })).not.toBeVisible();
  });

  test('new view restriction unmounts an already-open member view within five seconds', async ({ request, page }, info) => {
    const view = await make(request, info.testId, definition([heading('Member content')]));
    await signIn(page, true);
    await page.goto(path(view.name));
    await expect(page.getByRole('heading', { name: 'Member content', exact: true })).toBeVisible();
    const changed = await api(request, 'PATCH', `/api/ui-views/${view.id}`, { data: { type: 'ui-views', id: view.id, attributes: { requiredPermission: 'VIEW_SETUP' } } });
    expect(changed.status).toBe(200);
    await expect(page.getByTestId('view-not-found')).toBeVisible({ timeout: 5000 });
    await expect(page.getByRole('heading', { name: 'Member content', exact: true })).not.toBeVisible();
  });

  test('escaped tenant-authored text never executes HTML', async ({ request, page }, info) => {
    const literal = '<img src=x onerror="window.__viewInjected=true">';
    const view = await make(request, info.testId, definition([heading(), section('text', 'Safe text', [text('literal', literal)])]));
    await signIn(page);
    await page.goto(path(view.name));
    await expect(page.getByTestId('view-node-literal')).toHaveText(literal);
    expect(await page.evaluate(() => '__viewInjected' in window)).toBe(false);
    await expect(page.getByTestId('view-node-literal').locator('img')).toHaveCount(0);
  });
});
