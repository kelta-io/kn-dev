// Spec p2/35 R16 in the builder: a record page's fields in the palette and on the canvas, a record
// to preview, and the assignment offered after publish, written after the view.
import type { ViewDefinition } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { Canvas } from './Canvas.tsx';
import { Palette } from './Palette.tsx';
import { assignmentName, placedFields, recordPageCollection, recordPageName } from './recordPage.ts';
import type { Descriptor } from './store.ts';
import { ViewBuilder } from './ViewBuilder.tsx';

/** The attributes a recorded write sent. */
const attributesOf = (request: { readonly body: unknown } | undefined): unknown =>
  (request?.body as { data?: { attributes?: unknown } } | undefined)?.data?.attributes;

const component = (
  id: string,
  type: string,
  props: Record<string, unknown>,
  slots: Record<string, unknown[]> = {},
) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots,
  events: {},
});

const PAGE = {
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    component(
      'record',
      'kn.record-detail',
      { collection: 'orders', id: { $route: 'id' } },
      {
        body: [
          component(
            'fields',
            'kn.record-section',
            {},
            { children: [component('f1', 'kn.record-field', { field: 'subject' })] },
          ),
        ],
      },
    ),
  ],
} as unknown as ViewDefinition;

const descriptor = (key: string, displayName: string, category: string, slots: string[] = []): Descriptor => ({
  key,
  displayName,
  category,
  version: '1.0.0',
  placements: ['view'],
  propsSchema: { type: 'object', properties: {} },
  slots: slots.map((name) => ({ name, multiple: true, description: '' })),
  events: [],
});

const CATALOG = [
  descriptor('kn.record-detail', 'Record detail', 'data', ['body', 'header']),
  descriptor('kn.record-section', 'Record section', 'data', ['children']),
  descriptor('kn.record-field', 'Record field', 'data'),
];

const SCHEMA = {
  name: 'orders',
  displayName: 'Orders',
  systemCollection: false,
  readOnly: false,
  displayField: 'subject',
  kind: 'data',
  tenancy: 'tenant',
  fields: [
    { name: 'subject', displayName: 'Subject', type: 'STRING', required: true },
    { name: 'amount', displayName: 'Amount', type: 'DOUBLE', required: false },
  ],
};

const row = (published: boolean) => ({
  type: 'ui-views',
  id: 'v1',
  attributes: {
    name: 'tenant.record-page.orders',
    displayName: 'Orders record page',
    area: 'app',
    published,
    definition: PAGE,
  },
});

function api(overrides: Record<string, ApiHandler> = {}): Record<string, ApiHandler> {
  return {
    'GET /api/ui-views': () => list([row(false)], '/api/ui-views'),
    'GET /api/ui-views/v1': () => jsonApi(200, { data: row(false) }, { ETag: '"1"' }),
    'PATCH /api/ui-views/v1': (request) => {
      const attributes = (request.body as { data: { attributes: Record<string, unknown> } }).data.attributes;
      return jsonApi(
        200,
        { data: { ...row(attributes.published === true), attributes: { ...row(false).attributes, ...attributes } } },
        { ETag: '"2"' },
      );
    },
    'GET /api/components': () =>
      list(
        CATALOG.map((entry) => ({ type: 'components', id: entry.key, attributes: entry })),
        '/api/components',
      ),
    'GET /api/ui/messages': () =>
      jsonApi(200, { data: { type: 'ui-messages', id: 'en', attributes: { messages: {} } } }),
    'POST /api/ui-view-validations': () =>
      jsonApi(200, { data: { type: 'view-validations', attributes: { diagnostics: [] } } }),
    'GET /api/collection-definitions/orders': () =>
      jsonApi(200, { data: { type: 'collection-definitions', id: 'orders', attributes: SCHEMA } }),
    'GET /api/ui-slot-assignments': () => list([], '/api/ui-slot-assignments'),
    'POST /api/ui-slot-assignments': (request) =>
      jsonApi(201, { data: { ...(request.body as { data: object }).data, id: 'a1' } }),
    ...overrides,
  };
}

const renderBuilder = (overrides: Record<string, ApiHandler> = {}) =>
  renderBlock(
    ViewBuilder,
    { view: 'tenant.record-page.orders', openRoute: 'core.app.views' },
    {
      api: api(overrides),
      slots: {
        children: (
          <>
            <Palette />
            <Canvas />
          </>
        ),
      },
    },
  );

describe('record page model', () => {
  it('reads a record page as the server does', () => {
    expect(recordPageCollection(PAGE)).toBe('orders');
    const unbound = JSON.parse(JSON.stringify(PAGE).replace('{"$route":"id"}', '"fixed"')) as ViewDefinition;
    expect(recordPageCollection(unbound)).toBeNull();
    expect(recordPageCollection({ ...PAGE, nodes: [] })).toBeNull();
    expect([...placedFields(PAGE)]).toEqual(['subject']);
  });

  it('names a record page in the config-item grammar', () => {
    expect(recordPageName('orders')).toBe('tenant.record-page.orders');
    expect(recordPageName('acc_ab12_cd')).toBe('tenant.record-page.acc-ab12-cd');
    expect(recordPageName('9lives')).toBe('tenant.record-page.lives');
    expect(recordPageName('x'.repeat(120)).length).toBeLessThanOrEqual(100);
    const long = recordPageName('x'.repeat(120), 'detail.page', '.setup-2');
    expect(long).toHaveLength(100);
    expect(long.endsWith('x.setup-2')).toBe(true);
  });

  // Spec p8/38 R14.
  it('names are unique and within the grammar', () => {
    const GRAMMAR = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
    const collections = ['orders', 'acc_ab12_cd', '9lives', '__', 'x'.repeat(120)];
    const profiles = [null, 'Sales', 'Sales & Support (EU)', '42', 'P'.repeat(120)];
    for (const slot of ['detail.page', 'form.page', 'detail.tab', 'list.toolbar']) {
      for (const collection of collections) {
        const names = (['app', 'setup'] as const).flatMap((area) =>
          profiles.flatMap((profile) => [1, 2, 99].map((n) => assignmentName({ collection, area, slot, profile }, n))),
        );
        for (const name of names) {
          expect(name).toMatch(GRAMMAR);
          expect(name.length).toBeLessThanOrEqual(100);
        }
        expect(new Set(names).size).toBe(names.length);
      }
    }
    const key = { collection: 'orders', area: 'app', slot: 'detail.page', profile: null } as const;
    expect(assignmentName(key)).toBe('tenant.record-page.orders');
    expect(assignmentName({ ...key, profile: 'Sales' })).toBe('tenant.record-page.orders.sales');
    expect(assignmentName({ ...key, area: 'setup', profile: 'Sales' }, 2)).toBe(
      'tenant.record-page.orders.setup.sales-2',
    );
    expect(assignmentName({ ...key, slot: 'detail.tab' })).toBe('tenant.detail-tab.orders');
  });
});

describe('the builder on a record page', () => {
  it("lists the collection's fields, marks a placed one and labels fields in the layout outline", async () => {
    const { user } = renderBuilder();
    const fields = await screen.findByTestId('builder-fields');
    expect(within(fields).getByText('Orders fields')).toBeVisible();
    expect(within(fields).getByRole('button', { name: /Subject/ })).toBeDisabled();
    expect(within(fields).getByRole('button', { name: /Subject/ })).toHaveTextContent('Placed');
    expect(screen.getByTestId('builder-outline')).toHaveTextContent('Subject');
    await user.click(within(fields).getByRole('button', { name: 'Amount' }));
    await waitFor(() => expect(screen.getByTestId('builder-outline')).toHaveTextContent('Amount'));
    expect(within(fields).getByRole('button', { name: /Amount/ })).toBeDisabled();
  });

  // Spec p2/35 R26: the stage is never blank, so a collection with no record does not open the
  // outline; it draws the page and the outline opens when the author asks.
  it('draws the page and keeps the outline closed while the collection has no record to show', async () => {
    const { user } = renderBuilder({ 'GET /api/orders': () => list([], '/api/orders') });
    const outline = await screen.findByRole('button', { name: 'Outline' });
    await screen.findByTestId('builder-fields');
    expect(screen.getByTestId('builder-stage')).toBeInTheDocument();
    expect(outline).toHaveAttribute('aria-expanded', 'false');
    expect(outline.closest('[data-layout-editor]')).not.toHaveAttribute('data-tool');
    await user.click(outline);
    expect(outline).toHaveAttribute('aria-expanded', 'true');
  });

  it('keeps the outline closed when the stage shows a record', async () => {
    const { requests } = renderBuilder({
      'GET /api/orders': () => list([{ type: 'orders', id: 'o1', attributes: { subject: 'First' } }], '/api/orders'),
    });
    const outline = await screen.findByRole('button', { name: 'Outline' });
    await waitFor(() => expect(requests.some((request) => request.path.endsWith('/api/orders'))).toBe(true));
    await screen.findByTestId('builder-fields');
    expect(outline).toHaveAttribute('aria-expanded', 'false');
  });

  // Spec p2/35 R30: the stage holds back clicks on the page it draws, never on the selection's tools.
  it("duplicates and deletes the selected block from the stage's toolbar", async () => {
    const { user } = renderBuilder({
      'GET /api/orders': () => list([{ type: 'orders', id: 'o1', attributes: { subject: 'First' } }], '/api/orders'),
    });
    const outline = screen.findByTestId('builder-outline');
    await user.click(await screen.findByTestId('view-node-record'));
    await user.click(await screen.findByRole('button', { name: 'Duplicate Record detail' }));
    await waitFor(async () => expect(within(await outline).getByTestId('builder-node-record2')).toBeInTheDocument());
    await user.click(await screen.findByRole('button', { name: 'Delete Record detail' }));
    await waitFor(async () => expect(within(await outline).queryByTestId('builder-node-record2')).toBeNull());
    expect(within(await outline).getByTestId('builder-node-record')).toBeInTheDocument();
    // Each tool is its own undo step however fast the two follow each other (R11).
    await user.click(screen.getByRole('button', { name: 'Undo' }));
    await waitFor(async () => expect(within(await outline).getByTestId('builder-node-record2')).toBeInTheDocument());
  });

  // Spec p2/35 R27: the record the author previews is kept for the tab, by workspace and view, where sign-out clears it.
  it('keeps the previewed record for the tab', async () => {
    sessionStorage.clear();
    renderBuilder({
      'GET /api/orders': () => list([{ type: 'orders', id: 'o1', attributes: { subject: 'First' } }], '/api/orders'),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => {
      const key = Object.keys(sessionStorage).find((name) => /^kelta_draft:[^:]+:builder-samples:/.test(name));
      expect(key).toBeDefined();
      expect(JSON.parse(sessionStorage.getItem(key ?? '') ?? '{}')).toMatchObject({ record: 'o1' });
    });
  });

  // Spec p2/35 R16, R26: the stage draws the record the author previews, however late the choices come.
  describe('the previewed record', () => {
    const ORDERS = [
      { type: 'orders', id: 'o1', attributes: { subject: 'First' } },
      { type: 'orders', id: 'o2', attributes: { subject: 'Second' } },
    ];
    const reads = (choices: ApiHandler): Record<string, ApiHandler> => ({
      'GET /api/orders': choices,
      'GET /api/orders/o1': () => jsonApi(200, { data: ORDERS[0] }, { ETag: '"1"' }),
      'GET /api/orders/o2': () => jsonApi(200, { data: ORDERS[1] }, { ETag: '"1"' }),
    });
    beforeEach(() => sessionStorage.clear());

    it('waits for the first record on a first visit, then draws it', async () => {
      let answer = () => {};
      const answered = new Promise<void>((resolve) => {
        answer = resolve;
      });
      const { requests } = renderBuilder(
        reads(async () => {
          await answered;
          return list(ORDERS, '/api/orders');
        }),
      );
      const stage = await screen.findByTestId('builder-stage');
      await waitFor(() => expect(requests.some((request) => request.path.endsWith('/api/orders'))).toBe(true));
      // Long enough for a page opened with no record to fail.
      await new Promise((resolve) => setTimeout(resolve, 500));
      expect(within(stage).queryByTestId('view-node-record-error')).toBeNull();
      answer();
      expect(await within(stage).findByRole('heading', { name: 'First' })).toBeVisible();
      expect(within(stage).queryByTestId('view-node-record-error')).toBeNull();
    });

    it('draws the record the author picks', async () => {
      const { user } = renderBuilder(reads(() => list(ORDERS, '/api/orders')));
      const stage = await screen.findByTestId('builder-stage');
      await within(stage).findByRole('heading', { name: 'First' });
      await user.selectOptions(within(stage).getByRole('combobox', { name: 'Record to show' }), 'o2');
      expect(await within(stage).findByRole('heading', { name: 'Second' })).toBeVisible();
      expect(within(stage).queryByRole('heading', { name: 'First' })).toBeNull();
    });

    it('says there is no record to show, and shows no error', async () => {
      renderBuilder(reads(() => list([], '/api/orders')));
      const stage = await screen.findByTestId('builder-stage');
      expect(await within(stage).findByText('There is no record to show')).toBeVisible();
      expect(within(stage).queryByTestId('view-node-record-error')).toBeNull();
    });
  });

  it('offers Assign after publish and writes the assignment after the view', async () => {
    const { user, requests } = renderBuilder();
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    expect(await screen.findByText('Record page assigned')).toBeVisible();
    const writes = requests.filter((request) => request.method !== 'GET' && !request.path.endsWith('validations'));
    expect(writes.map((request) => `${request.method} ${request.path}`)).toEqual([
      'PATCH /api/ui-views/v1',
      'POST /api/ui-slot-assignments',
    ]);
    expect(attributesOf(writes[1])).toEqual({
      name: 'tenant.record-page.orders',
      slot: 'detail.page',
      area: 'app',
      collection: 'orders',
      target: { kind: 'view', ref: 'tenant.record-page.orders' },
      active: true,
    });
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
  });

  it('points the existing general assignment at the view', async () => {
    const { user, requests } = renderBuilder({
      'GET /api/ui-slot-assignments': () =>
        list(
          [
            {
              type: 'ui-slot-assignments',
              id: 'a0',
              attributes: {
                name: 'tenant.orders',
                slot: 'detail.page',
                collection: 'orders',
                profile: null,
                active: true,
                target: { kind: 'view', ref: 'tenant.old' },
              },
            },
          ],
          '/api/ui-slot-assignments',
        ),
      'PATCH /api/ui-slot-assignments/a0': (request) =>
        jsonApi(200, { data: { ...(request.body as { data: object }).data } }),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull());
    const patch = requests.find(
      (request) => request.method === 'PATCH' && request.path === '/api/ui-slot-assignments/a0',
    );
    expect(attributesOf(patch)).toEqual({
      target: { kind: 'view', ref: 'tenant.record-page.orders' },
      active: true,
    });
  });

  // Spec p8/38 R12, C3: the server keeps one general row per slot and collection in each area.
  describe('with rows in the two areas', () => {
    const PATH = '/api/ui-slot-assignments';
    const assignment = (id: string, area: 'app' | 'setup', ref: string, name = `tenant.${id}`) => ({
      type: 'ui-slot-assignments',
      id,
      attributes: {
        name,
        slot: 'detail.page',
        area,
        collection: 'orders',
        profile: null,
        active: true,
        target: { kind: 'view', ref },
      },
    });
    /** The assignments API over `rows`, answering `eq` filters as the server does. */
    const stored = (rows: readonly ReturnType<typeof assignment>[]): Record<string, ApiHandler> => ({
      [`GET ${PATH}`]: (request) =>
        list(
          rows.filter((item) =>
            (['name', 'slot', 'area', 'collection'] as const).every((key) => {
              const wanted = request.query.get(`filter[${key}][eq]`);
              return wanted === null || wanted === item.attributes[key];
            }),
          ),
          PATH,
        ),
      ...Object.fromEntries(
        rows.map((item) => [
          `PATCH ${PATH}/${item.id}`,
          (request: Parameters<ApiHandler>[0]) =>
            jsonApi(200, { data: { ...(request.body as { data: object }).data } }),
        ]),
      ),
    });
    /** The builder on this view as one of area `setup`. */
    const setupView: Record<string, ApiHandler> = {
      'GET /api/ui-views': () =>
        list([{ ...row(false), attributes: { ...row(false).attributes, area: 'setup' } }], '/api/ui-views'),
      'PATCH /api/ui-views/v1': () =>
        jsonApi(
          200,
          { data: { ...row(true), attributes: { ...row(true).attributes, area: 'setup' } } },
          { ETag: '"2"' },
        ),
    };
    const publishAndAssign = async (overrides: Record<string, ApiHandler>) => {
      const { user, requests } = renderBuilder(overrides);
      await screen.findByTestId('builder-fields');
      await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
      await user.click(screen.getByTestId('builder-publish'));
      await user.click(await screen.findByRole('button', { name: 'Assign' }));
      await waitFor(() => expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull());
      return requests
        .filter((request) => request.method !== 'GET' && request.path.startsWith(PATH))
        .map((request) => ({ write: `${request.method} ${request.path}`, attributes: attributesOf(request) }));
    };

    it('an app page never changes the setup row', async () => {
      const writes = await publishAndAssign(stored([assignment('s0', 'setup', 'core.orders-page')]));
      expect(writes).toEqual([
        {
          write: `POST ${PATH}`,
          attributes: expect.objectContaining({ name: 'tenant.record-page.orders', area: 'app' }),
        },
      ]);
    });

    it('is still offered when only the setup row shows the view', async () => {
      const writes = await publishAndAssign(stored([assignment('s0', 'setup', 'tenant.record-page.orders')]));
      expect(writes.map((item) => item.write)).toEqual([`POST ${PATH}`]);
    });

    it.each([
      ['app', 'a0', {}],
      ['setup', 's0', setupView],
    ] as const)('a page of area %s changes the row of its own area', async (_area, id, view) => {
      const rows = [assignment('s0', 'setup', 'core.orders-page'), assignment('a0', 'app', 'tenant.old')];
      const ordered = id === 's0' ? [...rows].reverse() : rows;
      const writes = await publishAndAssign({ ...stored(ordered), ...view });
      expect(writes).toEqual([
        {
          write: `PATCH ${PATH}/${id}`,
          attributes: { target: { kind: 'view', ref: 'tenant.record-page.orders' }, active: true },
        },
      ]);
    });

    it('a setup page beside an app row takes a name of its own', async () => {
      const writes = await publishAndAssign({
        ...stored([assignment('a0', 'app', 'tenant.old', 'tenant.record-page.orders')]),
        ...setupView,
      });
      expect(writes).toEqual([
        {
          write: `POST ${PATH}`,
          attributes: expect.objectContaining({ name: 'tenant.record-page.orders.setup', area: 'setup' }),
        },
      ]);
    });

    // The builder once gave a setup row the name an app row takes.
    it('takes the next name when the other area holds the first', async () => {
      const writes = await publishAndAssign(
        stored([assignment('s0', 'setup', 'core.orders-page', 'tenant.record-page.orders')]),
      );
      expect(writes).toEqual([
        {
          write: `POST ${PATH}`,
          attributes: expect.objectContaining({ name: 'tenant.record-page.orders-2', area: 'app' }),
        },
      ]);
    });
  });

  // Spec p8/38 R9-R11, R15: an assignment is for everyone or for chosen profiles, at any time.
  describe('for chosen profiles', () => {
    const PATH = '/api/ui-slot-assignments';
    const PROFILES =
      (names: readonly string[]): ApiHandler =>
      () =>
        list(
          names.map((name) => ({ type: 'profiles', id: `p-${name}`, attributes: { name } })),
          '/api/profiles',
        );
    const PUBLISHED: Record<string, ApiHandler> = {
      'GET /api/ui-views': () => list([row(true)], '/api/ui-views'),
      'GET /api/ui-views/v1': () => jsonApi(200, { data: row(true) }, { ETag: '"1"' }),
    };
    /** The assignments API, keeping what is posted and refusing the profiles `refused` answers. */
    const kept = (refused: (profile: unknown) => boolean = () => false): Record<string, ApiHandler> => {
      const rows: { type: string; id: string; attributes: Record<string, unknown> }[] = [];
      return {
        [`GET ${PATH}`]: (request) => {
          const name = request.query.get('filter[name][eq]');
          return list(
            rows.filter((item) => name === null || item.attributes.name === name),
            PATH,
          );
        },
        [`POST ${PATH}`]: (request) => {
          const attributes = attributesOf(request) as Record<string, unknown>;
          if (refused(attributes.profile)) {
            return apiError(422, 'VALIDATION_FAILED', 'Support may not see this view', '/data/attributes/target');
          }
          rows.push({ type: 'ui-slot-assignments', id: `a${rows.length}`, attributes });
          return jsonApi(201, { data: rows.at(-1) });
        },
      };
    };

    it('an unassigned published page can be assigned without a publish', async () => {
      const { user, requests } = renderBuilder({
        ...PUBLISHED,
        ...kept(),
        'GET /api/profiles': PROFILES(['Sales', 'Support']),
      });
      const usage = await screen.findByTestId('builder-usage');
      expect(usage).toHaveTextContent('Not used yet');
      expect(screen.queryByTestId('builder-assign')).toBeNull();
      await user.click(usage);
      await user.click(await screen.findByTestId('builder-assign-profiles'));
      expect(screen.getByRole('button', { name: 'Assign' })).toBeDisabled();
      await user.click(screen.getByRole('checkbox', { name: 'Sales' }));
      await user.click(screen.getByRole('button', { name: 'Assign' }));
      await waitFor(() => expect(screen.getByTestId('builder-usage')).toHaveTextContent('Shown to Sales'));
      expect(screen.queryByTestId('builder-assign')).toBeNull();
      const writes = requests.filter((request) => request.method !== 'GET' && request.path.startsWith('/api/ui-'));
      const assigned = writes.filter((request) => !request.path.endsWith('validations'));
      expect(assigned.map((request) => `${request.method} ${request.path}`)).toEqual([`POST ${PATH}`]);
      expect(attributesOf(assigned[0])).toEqual({
        name: 'tenant.record-page.orders.sales',
        slot: 'detail.page',
        area: 'app',
        collection: 'orders',
        profile: 'Sales',
        target: { kind: 'view', ref: 'tenant.record-page.orders' },
        active: true,
      });
    });

    it('retries only the refused choices', async () => {
      let refuse = true;
      const { user, requests } = renderBuilder({
        ...PUBLISHED,
        ...kept((profile) => refuse && profile === 'Support'),
        'GET /api/profiles': PROFILES(['Sales', 'Support']),
      });
      await user.click(await screen.findByTestId('builder-usage'));
      await user.click(await screen.findByTestId('builder-assign-profiles'));
      await user.click(screen.getByRole('checkbox', { name: 'Sales' }));
      await user.click(screen.getByRole('checkbox', { name: 'Support' }));
      await user.click(screen.getByRole('button', { name: 'Assign' }));
      const failures = await screen.findByTestId('builder-assign-failures');
      expect(
        within(failures)
          .getAllByRole('listitem')
          .map((item) => item.textContent),
      ).toEqual(['Support: Support may not see this view']);
      expect(screen.getByRole('checkbox', { name: /^Sales/ })).not.toBeChecked();
      expect(screen.getByRole('checkbox', { name: /^Support/ })).toBeChecked();
      refuse = false;
      await user.click(screen.getByRole('button', { name: 'Assign' }));
      await waitFor(() => expect(screen.getByTestId('builder-usage')).toHaveTextContent('Shown to Sales, Support'));
      const posted = requests.filter((request) => request.method === 'POST' && request.path === PATH);
      expect(posted.map((request) => (attributesOf(request) as { profile?: string }).profile)).toEqual([
        'Sales',
        'Support',
        'Support',
      ]);
    });

    it('no profile access leaves everyone', async () => {
      const { user } = renderBuilder({
        ...PUBLISHED,
        ...kept(),
        'GET /api/profiles': () => apiError(403, 'FORBIDDEN'),
      });
      await user.click(await screen.findByTestId('builder-usage'));
      expect(await screen.findByTestId('builder-assign-everyone')).toBeChecked();
      expect(screen.queryByTestId('builder-assign-profiles')).toBeNull();
      await user.click(screen.getByRole('button', { name: 'Assign' }));
      await waitFor(() => expect(screen.getByTestId('builder-usage')).toHaveTextContent('Shown to everyone'));
    });
  });

  it('says the page is published but not assigned when the assignment is refused', async () => {
    const { user } = renderBuilder({
      'POST /api/ui-slot-assignments': () =>
        apiError(422, 'VALIDATION_FAILED', 'slotDuplicate', '/data/attributes/collection'),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await user.click(await screen.findByRole('button', { name: 'Assign' }));
    expect(await screen.findByTestId('builder-assign')).toHaveTextContent(
      'The page is published, but it was not assigned to Orders',
    );
    expect(screen.getByRole('button', { name: 'Assign' })).toBeEnabled();
    expect(screen.getByTestId('builder-publish')).toHaveTextContent('Unpublish');
  });

  it('offers nothing when the view is already the collection page', async () => {
    const { user, requests } = renderBuilder({
      'GET /api/ui-slot-assignments': () =>
        list(
          [
            {
              type: 'ui-slot-assignments',
              id: 'a0',
              attributes: {
                name: 'tenant.orders',
                slot: 'detail.page',
                collection: 'orders',
                profile: null,
                active: true,
                target: { kind: 'view', ref: 'tenant.record-page.orders' },
              },
            },
          ],
          '/api/ui-slot-assignments',
        ),
    });
    await screen.findByTestId('builder-fields');
    await waitFor(() => expect(screen.getByTestId('builder-publish')).toBeEnabled());
    await user.click(screen.getByTestId('builder-publish'));
    await waitFor(() => expect(requests.some((request) => request.path === '/api/ui-slot-assignments')).toBe(true));
    expect(screen.queryByRole('button', { name: 'Assign' })).toBeNull();
  });
});
