/**
 * `kn.record-form` through the shared core (kn-dev spec p2/46 §7 PR 3): `RecordFormNode` draws the
 * core's model; the values, checks, client rules, save and conflict are the core's, which its
 * render fixtures (`kn.record-form*.json`) cover. These tests check the DOM and the requests.
 */
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { type BlocksNavigation, BlocksProvider } from './context.tsx';
import { NO_FILES } from './files.ts';
import { RecordFormNode } from './RecordForm.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import { errorResponse, type FakeServerOptions, jsonResponse } from './testing/fakeServer.ts';
import {
  ALL_ALLOWED,
  etagOfFixture,
  FIELD_TYPES,
  id,
  PEOPLE,
  PEOPLE_RECORDS,
  TASK_RECORDS,
  TASKS,
  VENUE_RECORDS,
  VENUES,
} from './testing/fixtures.ts';
import { FALLBACKS, ROUTES } from './testing/harness.tsx';
import { MESSAGES } from './testing/render.tsx';
import { createViewRegistry, type ViewComponentProps } from './view-runtime/registry.tsx';
import { focusNode } from './web/focus.ts';

const BASE = createViewRegistry();
const REGISTRY = new Map([
  ...BASE,
  [
    'kn.record-form',
    {
      ...(BASE.get('kn.record-form') as NonNullable<ReturnType<typeof BASE.get>>),
      Component: RecordFormNode as (props: ViewComponentProps) => ReactNode,
    },
  ],
]);

function route(name: string, path: string, ref: string): Record<string, unknown> {
  return {
    area: 'app',
    name,
    path,
    permissions: [],
    target: { kind: 'component', ref, params: { collection: { $route: 'collection' } } },
  };
}

/** The served `currencies` rows the core reads for a money control's exponent (spec p10/03 R35). */
const CURRENCIES_SERVED = [
  { code: 'USD', exponent: 2, name: 'US dollar', symbol: '$', active: true },
  { code: 'EUR', exponent: 2, name: 'Euro', symbol: '€', active: true },
];

const MANIFEST = {
  currencies: CURRENCIES_SERVED,
  messages: Object.fromEntries(Object.entries(MESSAGES).filter(([, value]) => typeof value === 'string')),
  routes: [
    route(ROUTES.list, '/r/:collection', 'kn.record-list'),
    route(ROUTES.detail, '/r/:collection/:id', 'kn.record-detail'),
  ],
};

const SERVER: FakeServerOptions = {
  collections: [
    { schema: TASKS, records: TASK_RECORDS },
    { schema: PEOPLE, records: PEOPLE_RECORDS },
    { schema: VENUES, records: VENUE_RECORDS },
  ],
  fieldTypes: FIELD_TYPES,
};

const NAVIGATION: BlocksNavigation = {
  href: (name, params) => `/${name}/${Object.values(params ?? {}).join('/')}`,
  navigate: () => {},
  openExternal: () => {},
};

async function renderForm(
  props: Record<string, unknown>,
  server: FakeServerOptions = SERVER,
  slots: Record<string, unknown> = {},
): Promise<Awaited<ReturnType<typeof renderCoreView>>> {
  // The web host's own focus move, as kn-shell runs it (kn-dev spec p2/46 R51).
  const focus = vi.fn(focusNode);
  return renderCoreView({
    definition: { nodes: [component('form', 'kn.record-form', { routes: ROUTES, ...props }, { slots })] },
    server,
    manifest: MANIFEST,
    registry: REGISTRY,
    host: { focus },
    wrap: (children) => (
      <BlocksProvider navigation={NAVIGATION} permissions={ALL_ALLOWED} fallbacks={FALLBACKS} files={NO_FILES}>
        {children}
      </BlocksProvider>
    ),
  });
}

function requests(harness: Awaited<ReturnType<typeof renderCoreView>>, method: string) {
  return harness.server.requests.filter((request) => request.method === method);
}

describe('RecordFormNode', () => {
  // Kn-dev spec p8/36 R42: measured once the form is drawn, not while it loads.
  it.each([
    [1100, 'expanded', true],
    [700, 'medium', false],
  ])('at %i px the summary is laid out as %s', async (width, size, beside) => {
    vi.stubGlobal(
      'ResizeObserver',
      class {
        readonly #callback: ResizeObserverCallback;
        constructor(callback: ResizeObserverCallback) {
          this.#callback = callback;
        }
        observe(): void {
          this.#callback([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
        }
        unobserve(): void {}
        disconnect(): void {}
      },
    );
    try {
      await renderForm({ collection: 'tasks', summaryFields: ['title'] });
      const columns = (await screen.findByTestId('form-rail')).closest('[data-size]');
      expect(columns).toHaveAttribute('data-size', size);
      expect(columns?.className.includes('grid-cols-')).toBe(beside);
      await userEvent.type(screen.getByTestId('field-title'), 'Paint');
      expect(screen.getByTestId('form-summary-title')).toHaveTextContent('Paint');
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('renders one labelled control per editable field', async () => {
    await renderForm({ collection: 'tasks' });
    const fields = await screen.findByTestId('form-fields');
    expect(screen.getByRole('heading', { level: 1, name: 'New Tasks' })).toBeInTheDocument();
    expect(within(fields).getByLabelText(/^title/i)).toBe(screen.getByTestId('field-title'));
    expect(screen.getByTestId('field-title')).toHaveAttribute('aria-required', 'true');
    expect(screen.getByTestId('field-title')).toHaveAccessibleDescription('What needs doing');
    expect(screen.getByTestId('field-done')).toHaveRole('checkbox');
    expect(screen.getByTestId('field-owner')).toHaveRole('combobox');
    expect(screen.getByTestId('field-dueOn')).toHaveAttribute('type', 'date');
    expect(screen.getByTestId('field-remindAt')).toHaveAttribute('type', 'datetime-local');
    expect(screen.queryByTestId('field-createdAt')).not.toBeInTheDocument();
    expect(screen.getByTestId('cancel-button')).toHaveAttribute('href', '/app.records/tasks');
  });

  it('shows the client checks in a summary before any request, and a link focuses its field', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks' });
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-estimate'), '-1');
    await user.click(screen.getByTestId('save-button'));

    const summary = await screen.findByText('Fix these problems and save again:');
    const box = summary.closest('[role="alert"]') as HTMLElement;
    expect(within(box).getByRole('link', { name: 'Title is required' })).toHaveAttribute('href', '#record-field-title');
    expect(within(box).getByRole('link', { name: 'Estimate (hours) must be at least 0' })).toBeInTheDocument();
    expect(screen.getByTestId('field-title')).toHaveAttribute('aria-invalid', 'true');
    expect(requests(harness, 'POST')).toHaveLength(0);

    await user.click(screen.getByTestId('field-estimate'));
    await user.click(within(box).getByRole('link', { name: 'Title is required' }));
    expect(screen.getByTestId('field-title')).toHaveFocus();
  });

  it("moves focus where the core's focus effect says: the first invalid field in form order", async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks' });
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-estimate'), '-1');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(harness.host.focus).toHaveBeenCalledWith('form', 'title'));
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveFocus());

    await user.type(screen.getByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-estimate')).toHaveFocus());
    expect(requests(harness, 'POST')).toHaveLength(0);
  });

  /** The server refuses the save at `field`, after an answer that takes its time. */
  function refusing(field: string): FakeServerOptions {
    return {
      ...SERVER,
      intercept: async (request) => {
        if (request.method !== 'POST') return undefined;
        await new Promise((resolve) => setTimeout(resolve, 20));
        return jsonResponse(422, {
          errors: [
            {
              status: '422',
              code: 'VALIDATION_RULE',
              title: 'Validation Error',
              detail: 'was refused',
              source: { pointer: `/data/attributes/${field}` },
              meta: { requestId: 'r1' },
            },
          ],
        });
      },
    };
  }

  it('a server refusal focuses its field once the controls are enabled again', async () => {
    const user = userEvent.setup();
    await renderForm({ collection: 'tasks' }, refusing('estimate'));
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-title')).toBeDisabled());
    expect(await screen.findByText('was refused', { selector: 'p' })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('field-estimate')).toHaveFocus());
  });

  it("a server refusal of a money field focuses its amount's input", async () => {
    const user = userEvent.setup();
    await renderForm({ collection: 'venues' }, refusing('fee'));
    await user.type(await screen.findByTestId('field-name'), 'Annex');
    await user.type(screen.getByTestId('field-fee'), '20');
    await user.selectOptions(await screen.findByTestId('field-fee-currency'), 'EUR');
    await user.click(screen.getByTestId('save-button'));
    expect(await screen.findByText('was refused', { selector: 'p' })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('field-fee')).toHaveFocus());
  });

  const control = (field: string) => component(`c-${field}`, 'kn.record-control', { field });
  const SECTIONS = {
    sections: [
      component('main', 'kn.record-section', { title: 'Main' }, { slots: { children: [control('title')] } }),
      component(
        'more',
        'kn.record-section',
        { title: 'More', collapsed: true },
        {
          slots: {
            children: [
              component(
                'inner',
                'kn.record-section',
                { title: 'Inner', collapsed: true },
                { slots: { children: [control('estimate')] } },
              ),
            ],
          },
        },
      ),
    ],
  };

  it('a refused field in a collapsed section opens the section and takes focus', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks' }, refusing('estimate'), SECTIONS);
    await user.type(await screen.findByTestId('field-title'), 'Something');
    expect(screen.getByTestId('field-estimate')).not.toBeVisible();
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-estimate')).toHaveFocus());
    expect(screen.getByTestId('field-estimate')).toBeVisible();
    // It opens for this page only: the user's stored choice is not written.
    expect(harness.server.requests.some(({ path }) => path.startsWith('/api/me/setting-values'))).toBe(false);

    // The summary's link opens a section the user collapsed again.
    await user.click(screen.getByRole('button', { name: 'Collapse More' }));
    expect(screen.getByTestId('field-estimate')).not.toBeVisible();
    await user.click(screen.getByRole('link', { name: /was refused/ }));
    await waitFor(() => expect(screen.getByTestId('field-estimate')).toHaveFocus());
    expect(screen.getByTestId('field-estimate')).toBeVisible();
  });

  it('creates the record without empty fields, then opens its detail', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks' });
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-title'), 'New task');
    await user.type(screen.getByTestId('field-budget'), '12.5');
    await user.click(screen.getByTestId('field-done'));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(harness.host.navigate).toHaveBeenCalled());
    expect(requests(harness, 'POST')[0]?.body).toEqual({
      data: { type: 'tasks', attributes: { title: 'New task', budget: 12.5, done: true } },
    });
    const created = harness.server.records('tasks').at(-1);
    expect(harness.host.navigate).toHaveBeenCalledWith(ROUTES.detail, { collection: 'tasks', id: created?.id }, false);
  });

  it('starts a create from fieldControls values', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({
      collection: 'tasks',
      fieldControls: { title: { value: 'Preset task' }, done: { value: true } },
    });
    await screen.findByTestId('form-fields');
    expect(screen.getByTestId('field-title')).toHaveValue('Preset task');
    expect(screen.getByTestId('field-done')).toBeChecked();
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(harness, 'POST')).toHaveLength(1));
    expect(requests(harness, 'POST')[0]?.body).toEqual({
      data: { type: 'tasks', attributes: { title: 'Preset task', done: true } },
    });
  });

  it('edits only the changed fields with If-Match', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks', id: id(1) });
    const title = await screen.findByTestId('field-title');
    expect(screen.getByRole('heading', { level: 1, name: 'Edit Write the release notes' })).toBeInTheDocument();
    expect(title).toHaveValue('Write the release notes');
    await user.clear(title);
    await user.type(title, 'Updated');
    await user.clear(screen.getByTestId('field-notes'));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() =>
      expect(harness.host.navigate).toHaveBeenCalledWith(ROUTES.detail, { collection: 'tasks', id: id(1) }, false),
    );
    const [patch] = requests(harness, 'PATCH');
    expect(patch?.headers.get('If-Match')).toBe(etagOfFixture(TASK_RECORDS, id(1)));
    expect(patch?.body).toEqual({ data: { type: 'tasks', id: id(1), attributes: { title: 'Updated', notes: null } } });
    expect(screen.getByTestId('cancel-button')).toHaveAttribute('href', `/app.record/tasks/${id(1)}`);
  });

  it('maps a 400 to its fields and the rest to the summary', async () => {
    const user = userEvent.setup();
    await renderForm(
      { collection: 'tasks' },
      {
        ...SERVER,
        intercept: (request) =>
          request.method === 'POST'
            ? jsonResponse(400, {
                errors: [
                  {
                    status: '400',
                    code: 'maxLength',
                    title: 'Validation Error',
                    detail: 'is too long',
                    source: { pointer: '/data/attributes/title' },
                    meta: { requestId: 'r1' },
                  },
                  {
                    status: '400',
                    code: 'invalid',
                    title: 'Validation Error',
                    detail: 'tenant quota reached',
                    meta: { requestId: 'r1' },
                  },
                ],
              })
            : undefined,
      },
    );
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));

    expect(await screen.findByText('is too long', { selector: 'p' })).toBeInTheDocument();
    expect(screen.getByTestId('field-title')).toHaveAccessibleDescription(/is too long/);
    const box = screen.getByText('Fix these problems and save again:').closest('[role="alert"]') as HTMLElement;
    expect(box).toHaveTextContent('Title: is too long');
    expect(box).toHaveTextContent('tenant quota reached');
  });

  it('shows error-message with the request id for any other answer', async () => {
    const user = userEvent.setup();
    await renderForm(
      { collection: 'tasks' },
      {
        ...SERVER,
        intercept: (request) =>
          request.method === 'POST' ? errorResponse(500, 'INTERNAL_ERROR', 'Boom', {}, 'req-500') : undefined,
      },
    );
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('req-500');
  });

  it('opens the conflict prompt on a stale save: Keep editing keeps, Reload latest discards', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks', id: id(1) });
    const title = await screen.findByTestId('field-title');
    act(() => harness.server.touch('tasks', id(1), { title: 'Theirs' }));
    await user.clear(title);
    await user.type(title, 'Mine');
    await user.click(screen.getByTestId('save-button'));

    const prompt = await screen.findByTestId('record-conflict-dialog');
    await user.click(within(prompt).getByRole('button', { name: 'Keep editing' }));
    await waitFor(() => expect(screen.queryByTestId('record-conflict-dialog')).not.toBeInTheDocument());
    expect(screen.getByTestId('field-title')).toHaveValue('Mine');

    await user.click(screen.getByTestId('save-button'));
    await user.click(
      within(await screen.findByTestId('record-conflict-dialog')).getByRole('button', { name: 'Reload latest' }),
    );
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveValue('Theirs'));
    expect(screen.queryByTestId('record-conflict-dialog')).not.toBeInTheDocument();
  });

  it('searches a reference through the core and writes it as a relationship', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({
      collection: 'tasks',
      id: id(3),
      fieldControls: { owner: { filter: { email: 'sam@example.com' } } },
    });
    const owner = await screen.findByTestId('field-owner');
    await user.type(owner, 'Sam');
    const searched = () =>
      harness.server.requests.find(
        (request) =>
          request.path === '/api/people' && request.url.searchParams.get('filter[name][icontains]') === 'Sam',
      );
    await waitFor(() => expect(searched()).toBeDefined());
    expect(searched()?.url.searchParams.get('filter[email][eq]')).toBe('sam@example.com');
    expect(searched()?.url.searchParams.get('page[size]')).toBe('10');
    await user.click(await screen.findByRole('option', { name: 'Sam Rivera' }));
    await waitFor(() => expect(owner).toHaveValue('Sam Rivera'));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(requests(harness, 'PATCH')).toHaveLength(1));
    expect(requests(harness, 'PATCH')[0]?.body).toEqual({
      data: {
        type: 'tasks',
        id: id(3),
        attributes: {},
        relationships: { owner: { data: { type: 'people', id: id(101) } } },
      },
    });
  });

  it('shows the not-found page in place for a missing record', async () => {
    await renderForm({ collection: 'tasks', id: id(404) });
    expect(await screen.findByTestId('fallback-not-found-record')).toBeInTheDocument();
  });

  it('shows the collection not-found page for a collection the server lacks', async () => {
    await renderForm({ collection: 'missing' });
    expect(await screen.findByTestId('fallback-not-found-collection')).toBeInTheDocument();
  });

  it('sends the whole money object when its currency changes on edit', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'venues', id: id(201) });
    const code = await screen.findByTestId('field-fee-currency');
    await waitFor(() => expect(code).toHaveValue('EUR'));
    await user.selectOptions(code, 'USD');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(harness, 'PATCH')).toHaveLength(1));
    expect(requests(harness, 'PATCH')[0]?.body).toEqual({
      data: { type: 'venues', id: id(201), attributes: { fee: { amount: '1234.50', currency: 'USD' } } },
    });
  });
  it('writes a money object and a geolocation with their field on a create', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'venues' });
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-name'), 'Annex');
    await user.type(screen.getByTestId('field-fee'), '20');
    await user.selectOptions(await screen.findByTestId('field-fee-currency'), 'EUR');
    await user.type(screen.getByTestId('field-location-latitude'), '46.2');
    await user.type(screen.getByTestId('field-location-longitude'), '6.15');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(harness, 'POST')).toHaveLength(1));
    expect(requests(harness, 'POST')[0]?.body).toEqual({
      data: {
        type: 'venues',
        attributes: {
          name: 'Annex',
          fee: { amount: '20.00', currency: 'EUR' },
          location: { latitude: 46.2, longitude: 6.15 },
        },
      },
    });
  });

  it('draws a money amount as exact text and sends every digit', async () => {
    const user = userEvent.setup();
    const amount = '1234567890123456.12';
    const harness = await renderForm(
      { collection: 'venues', id: id(201) },
      {
        ...SERVER,
        collections: SERVER.collections.map((entry) =>
          entry.schema.name === 'venues'
            ? {
                ...entry,
                records: VENUE_RECORDS.map((record) => ({
                  ...record,
                  attributes: { ...record.attributes, fee: { amount, currency: 'EUR' } },
                })),
              }
            : entry,
        ),
      },
    );
    const fee = await screen.findByTestId('field-fee');
    expect(fee).toHaveAttribute('type', 'text');
    expect(fee).toHaveAttribute('inputmode', 'decimal');
    expect(fee).toHaveValue(amount);
    await user.clear(fee);
    await user.type(fee, '1234567890123456.13');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(harness, 'PATCH')).toHaveLength(1));
    expect(requests(harness, 'PATCH')[0]?.body).toMatchObject({
      data: { attributes: { fee: { amount: '1234567890123456.13', currency: 'EUR' } } },
    });
  });
});

describe('RecordFormNode write-only fields', () => {
  const secret = {
    name: 'apiKey',
    displayName: 'API key',
    type: 'string',
    required: true,
    unique: false,
    immutable: false,
    isRelationship: false,
    description: null,
    systemMaintained: false,
    writeOnly: true as const,
  };
  const server: FakeServerOptions = {
    ...SERVER,
    collections: [
      { schema: { ...TASKS, fields: [...TASKS.fields, secret] }, records: TASK_RECORDS },
      { schema: PEOPLE, records: PEOPLE_RECORDS },
    ],
  };

  it('masks the control and requires the value on create', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks' }, server);
    const control = await screen.findByTestId('field-apiKey');
    expect(control).toHaveAttribute('type', 'password');
    expect(control).toHaveAttribute('autocomplete', 'new-password');
    expect(control).not.toHaveAttribute('placeholder');
    expect(control).toHaveAttribute('aria-required', 'true');
    await user.type(screen.getByTestId('field-title'), 'Write');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(control).toHaveAttribute('aria-invalid', 'true'));
    expect(requests(harness, 'POST')).toHaveLength(0);
  });

  it('keeps a blank value on edit: it is neither required nor sent', async () => {
    const user = userEvent.setup();
    const harness = await renderForm({ collection: 'tasks', id: id(1) }, server);
    const control = await screen.findByTestId('field-apiKey');
    expect(control).toHaveValue('');
    expect(control).toHaveAttribute('placeholder', 'Leave blank to keep');
    expect(control).not.toHaveAttribute('aria-required');
    await user.type(screen.getByTestId('field-title'), ' more');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(harness, 'PATCH')).toHaveLength(1));
    expect(JSON.stringify(requests(harness, 'PATCH')[0]?.body)).not.toContain('apiKey');
  });
});
