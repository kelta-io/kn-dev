import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { BlocksProvider } from './context.tsx';
import { NO_FILES } from './files.ts';
import { RecordForm, type RecordFormConflictProps } from './RecordForm.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import { errorResponse, jsonResponse } from './testing/fakeServer.ts';
import {
  ALL_ALLOWED,
  AUDIT,
  CURRENCIES,
  CURRENCY_RECORDS,
  etagOfFixture,
  FIELD_TYPES,
  field,
  id,
  PEOPLE,
  PEOPLE_RECORDS,
  TASK_RECORDS,
  TASKS,
  VENUE_RECORDS,
  VENUES,
} from './testing/fixtures.ts';
import { FALLBACKS, ROUTES, sampleServer } from './testing/harness.tsx';
import { MESSAGES, renderBlock } from './testing/render.tsx';
// The component loads this as a lazy chunk: loaded here, a query's wait never spends its time on it.
import './RichTextEditor.tsx';

function requests(server: ReturnType<typeof sampleServer>, method: string) {
  return server.requests.filter((request) => request.method === method);
}

/** A host's own prompt (kn-dev spec p8/45 R4). */
const ConflictPrompt = ({ open, onSaveMine }: RecordFormConflictProps) =>
  open ? (
    <button type="button" onClick={onSaveMine}>
      {'mine'}
    </button>
  ) : null;

describe('RecordForm', () => {
  it('renders one labelled control per editable field', async () => {
    renderBlock(<RecordForm collection="tasks" routes={ROUTES} />);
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

  it('checks the fields on the client and shows a summary before any request', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<RecordForm collection="tasks" routes={ROUTES} />);
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-estimate'), '-1');
    await user.click(screen.getByTestId('save-button'));

    const summary = await screen.findByText('Fix these problems and save again:');
    const box = summary.closest('[role="alert"]') as HTMLElement;
    expect(within(box).getByRole('link', { name: 'Title is required' })).toHaveAttribute('href', '#record-field-title');
    expect(within(box).getByRole('link', { name: 'Estimate (hours) must be at least 0' })).toBeInTheDocument();
    expect(screen.getByTestId('field-title')).toHaveAttribute('aria-invalid', 'true');
    expect(requests(server, 'POST')).toHaveLength(0);

    await user.click(within(box).getByRole('link', { name: 'Title is required' }));
    expect(screen.getByTestId('field-title')).toHaveFocus();
  });

  it('a failed save focuses the first invalid field in form order', async () => {
    // Kn-dev spec ops/ui-portability R19: decided from the form's errors, moved through a ref.
    const user = userEvent.setup();
    const { server } = renderBlock(<RecordForm collection="tasks" routes={ROUTES} />);
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-estimate'), '-1');
    await user.click(screen.getByTestId('save-button'));
    // Title (required, empty) comes before Estimate in form order.
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveFocus());

    await user.type(screen.getByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-estimate')).toHaveFocus());
    expect(requests(server, 'POST')).toHaveLength(0);
  });

  it("a server's field error after a save focuses that field", async () => {
    const user = userEvent.setup();
    const server = sampleServer({
      intercept: (request) =>
        request.method === 'POST'
          ? jsonResponse(400, {
              errors: [
                {
                  status: '400',
                  code: 'invalid',
                  title: 'Validation Error',
                  detail: 'is not allowed',
                  source: { pointer: '/data/attributes/notes' },
                  meta: { requestId: 'r1' },
                },
              ],
            })
          : undefined,
    });
    renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server });
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-notes')).toHaveFocus());
  });

  it('creates the record without empty fields, then opens its detail', async () => {
    const user = userEvent.setup();
    const { server, navigate } = renderBlock(<RecordForm collection="tasks" routes={ROUTES} />);
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-title'), 'New task');
    await user.type(screen.getByTestId('field-budget'), '12.5');
    await user.click(screen.getByTestId('field-done'));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(navigate).toHaveBeenCalled());
    const [post] = requests(server, 'POST');
    expect(post?.body).toEqual({
      data: { type: 'tasks', attributes: { title: 'New task', budget: 12.5, done: true } },
    });
    const created = server.records('tasks').at(-1);
    expect(navigate).toHaveBeenCalledWith('app.record', { collection: 'tasks', id: created?.id });
  });

  it('starts a create from fieldControls values in place of the defaults (kn-dev spec p5/10 C14)', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(
      <RecordForm
        collection="tasks"
        routes={ROUTES}
        fieldControls={{ title: { value: 'Preset task' }, done: { value: true } }}
      />,
    );
    await screen.findByTestId('form-fields');
    expect(screen.getByTestId('field-title')).toHaveValue('Preset task');
    expect(screen.getByTestId('field-done')).toBeChecked();
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(server, 'POST')).toHaveLength(1));
    expect(requests(server, 'POST')[0]?.body).toEqual({
      data: { type: 'tasks', attributes: { title: 'Preset task', done: true } },
    });
  });

  it('starts a create from the values its host gives, a reference included (kn-dev spec p8/23 R12)', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(
      <RecordForm
        collection="tasks"
        routes={ROUTES}
        startValues={{ owner: id(102), title: 'From the link', done: true }}
        fieldControls={{ done: { value: false } }}
      />,
    );
    await screen.findByTestId('form-fields');
    expect(screen.getByTestId('field-title')).toHaveValue('From the link');
    expect(screen.getByTestId('field-done')).not.toBeChecked();
    await waitFor(() => expect(screen.getByTestId('field-owner')).not.toHaveValue(''));
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(server, 'POST')).toHaveLength(1));
    expect(requests(server, 'POST')[0]?.body).toMatchObject({
      data: {
        attributes: { title: 'From the link', done: false },
        relationships: { owner: { data: { type: 'people', id: id(102) } } },
      },
    });
  });

  it('goes back to the record a create came from (kn-dev spec p8/23 R12)', async () => {
    const user = userEvent.setup();
    const { navigate } = renderBlock(
      <RecordForm
        collection="tasks"
        routes={ROUTES}
        startValues={{ title: 'From the link' }}
        returnTo={{ collection: 'people', id: id(102) }}
      />,
    );
    await screen.findByTestId('form-fields');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith(ROUTES.detail, { collection: 'people', id: id(102) }));
  });

  it('edits only the changed fields with If-Match, then opens the detail', async () => {
    const user = userEvent.setup();
    const { server, navigate } = renderBlock(<RecordForm collection="tasks" id={id(1)} routes={ROUTES} />);
    const title = await screen.findByTestId('field-title');
    expect(screen.getByRole('heading', { level: 1, name: 'Edit Write the release notes' })).toBeInTheDocument();
    expect(title).toHaveValue('Write the release notes');
    await user.clear(title);
    await user.type(title, 'Updated');
    await user.clear(screen.getByTestId('field-notes'));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(navigate).toHaveBeenCalledWith('app.record', { collection: 'tasks', id: id(1) }));
    const [patch] = requests(server, 'PATCH');
    expect(patch?.headers.get('If-Match')).toBe(etagOfFixture(TASK_RECORDS, id(1)));
    expect(patch?.body).toEqual({ data: { type: 'tasks', id: id(1), attributes: { title: 'Updated', notes: null } } });
    expect(screen.getByTestId('cancel-button')).toHaveAttribute('href', `/app.record/tasks/${id(1)}`);
  });

  it('maps a 400 to its fields and the rest to the summary', async () => {
    const user = userEvent.setup();
    const server = sampleServer({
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
    });
    renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server });
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));

    expect(await screen.findByText('is too long', { selector: 'p' })).toBeInTheDocument();
    expect(screen.getByTestId('field-title')).toHaveAccessibleDescription(/is too long/);
    const box = screen.getByText('Fix these problems and save again:').closest('[role="alert"]') as HTMLElement;
    expect(box).toHaveTextContent('Title: is too long');
    expect(box).toHaveTextContent('tenant quota reached');
  });

  it('shows a unique violation at its field', async () => {
    const user = userEvent.setup();
    const server = sampleServer({
      intercept: (request) =>
        request.method === 'POST'
          ? errorResponse(409, 'UNIQUE_VIOLATION', 'This title is taken', { meta: { requestId: 'r', field: 'title' } })
          : undefined,
    });
    renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server });
    await user.type(await screen.findByTestId('field-title'), 'Taken');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveAccessibleDescription(/This title is taken/));
  });

  it('shows error-message with the request id for any other answer', async () => {
    const user = userEvent.setup();
    const server = sampleServer({
      intercept: (request) =>
        request.method === 'POST' ? errorResponse(500, 'INTERNAL_ERROR', 'Boom', {}, 'req-500') : undefined,
    });
    renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server });
    await user.type(await screen.findByTestId('field-title'), 'Something');
    await user.click(screen.getByTestId('save-button'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('req-500');
  });

  it('opens the conflict prompt on STALE_WRITE: Keep editing keeps, Reload latest discards', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<RecordForm collection="tasks" id={id(1)} routes={ROUTES} />);
    const title = await screen.findByTestId('field-title');
    server.touch('tasks', id(1), { title: 'Theirs' });
    await user.clear(title);
    await user.type(title, 'Mine');
    await user.click(screen.getByTestId('save-button'));

    const prompt = await screen.findByTestId('record-conflict-dialog');
    await user.click(within(prompt).getByRole('button', { name: 'Keep editing' }));
    expect(screen.getByTestId('field-title')).toHaveValue('Mine');

    await user.click(screen.getByTestId('save-button'));
    await user.click(
      within(await screen.findByTestId('record-conflict-dialog')).getByRole('button', { name: 'Reload latest' }),
    );
    await waitFor(() => expect(screen.getByTestId('field-title')).toHaveValue('Theirs'));
    expect(screen.queryByTestId('record-conflict-dialog')).not.toBeInTheDocument();
  });

  it('saves mine over a newer version: what else changed there stays', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(
      <RecordForm collection="tasks" id={id(1)} routes={ROUTES} ConflictPrompt={ConflictPrompt} />,
    );
    const title = await screen.findByTestId('field-title');
    server.touch('tasks', id(1), { description: 'Theirs' });
    await user.clear(title);
    await user.type(title, 'Mine');
    await user.click(screen.getByTestId('save-button'));
    await user.click(await screen.findByRole('button', { name: 'mine' }));
    await waitFor(() => expect(server.requests.filter(({ method }) => method === 'PATCH')).toHaveLength(2));
    const [stale, over] = server.requests.filter(({ method }) => method === 'PATCH');
    expect(over?.body).toEqual(stale?.body);
    expect(over?.headers.get('If-Match')).not.toBe(stale?.headers.get('If-Match'));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'mine' })).toBeNull());
  });

  it('searches a reference target by its display field, narrowed by fieldControls', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(
      <RecordForm
        collection="tasks"
        routes={ROUTES}
        fieldControls={{ owner: { filter: { email: 'alex@example.com' } } }}
      />,
    );
    const owner = await screen.findByTestId('field-owner');
    await user.type(owner, 'ale');
    const searched = () =>
      server.requests.find(
        (request) =>
          request.path === '/api/people' && request.url.searchParams.get('filter[name][icontains]') === 'ale',
      );
    await waitFor(() => expect(searched()).toBeDefined());
    const search = searched();
    expect(search?.url.searchParams.get('filter[email][eq]')).toBe('alex@example.com');
    expect(search?.url.searchParams.get('page[size]')).toBe('10');
    await user.click(await screen.findByRole('option', { name: 'Alex Kim' }));
    expect(owner).toHaveValue('Alex Kim');
  });

  it('writes a reference as a relationship, never an attribute (spec p2/40 D6)', async () => {
    const user = userEvent.setup();
    const { server, navigate } = renderBlock(<RecordForm collection="tasks" id={id(3)} routes={ROUTES} />);
    const owner = await screen.findByTestId('field-owner');
    await user.type(owner, 'Sam');
    await user.click(await screen.findByRole('option', { name: 'Sam Rivera' }));
    await user.click(screen.getByTestId('save-button'));

    await waitFor(() => expect(navigate).toHaveBeenCalled());
    const [patch] = requests(server, 'PATCH');
    expect(patch?.headers.get('Content-Type')).toBe('application/vnd.api+json');
    expect(patch?.body).toEqual({
      data: {
        type: 'tasks',
        id: id(3),
        attributes: {},
        relationships: { owner: { data: { type: 'people', id: id(101) } } },
      },
    });
    expect(server.records('tasks').find((record) => record.id === id(3))?.relationships?.owner).toEqual({
      data: { type: 'people', id: id(101) },
    });
  });

  it('shows the not-found page in place for a missing record', async () => {
    renderBlock(<RecordForm collection="tasks" id={id(404)} routes={ROUTES} />);
    expect(await screen.findByTestId('fallback-not-found-record')).toBeInTheDocument();
  });

  it('writes a money object and a geolocation with their field (spec p2/05, p10/03 R33)', async () => {
    const user = userEvent.setup();
    const { server } = renderBlock(<RecordForm collection="venues" routes={ROUTES} />);
    await screen.findByTestId('form-fields');
    await user.type(screen.getByTestId('field-name'), 'Annex');
    await user.type(screen.getByTestId('field-fee'), '20');
    await user.selectOptions(await screen.findByTestId('field-fee-currency'), 'EUR');
    await user.type(screen.getByTestId('field-location-latitude'), '46.2');
    await user.type(screen.getByTestId('field-location-longitude'), '6.15');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(server, 'POST')).toHaveLength(1));
    expect(requests(server, 'POST')[0]?.body).toEqual({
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

  it('sends the whole money object when its currency changes on edit', async () => {
    const user = userEvent.setup();
    const { server, navigate } = renderBlock(<RecordForm collection="venues" id={id(201)} routes={ROUTES} />);
    const code = await screen.findByTestId('field-fee-currency');
    await waitFor(() => expect(code).toHaveValue('EUR'));
    await user.selectOptions(code, 'USD');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalled());
    expect(requests(server, 'PATCH')[0]?.body).toEqual({
      data: { type: 'venues', id: id(201), attributes: { fee: { amount: '1234.50', currency: 'USD' } } },
    });
  });
});

describe('money amounts through real form writes', () => {
  const amount = '1234567890123456.12';
  function exactServer() {
    return sampleServer({
      collections: [
        {
          schema: VENUES,
          records: VENUE_RECORDS.map((record) => ({
            ...record,
            attributes: { ...record.attributes, fee: { amount, currency: 'EUR' } },
          })),
        },
        { schema: CURRENCIES, records: CURRENCY_RECORDS },
      ],
    });
  }
  it('omits an untouched exact amount when only the label changes', async () => {
    const user = userEvent.setup();
    const server = exactServer();
    const { navigate } = renderBlock(<RecordForm collection="venues" id={id(201)} routes={ROUTES} />, { server });
    const name = await screen.findByTestId('field-name');
    expect(screen.getByTestId('field-fee')).toHaveValue(amount);
    await user.clear(name);
    await user.type(name, 'Renamed venue');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalled());
    expect(requests(server, 'PATCH')[0]?.body).toEqual({
      data: { type: 'venues', id: id(201), attributes: { name: 'Renamed venue' } },
    });
  });
  it('keeps every digit on a currency-only edit and an explicit amount edit', async () => {
    const user = userEvent.setup();
    const server = exactServer();
    const { navigate } = renderBlock(<RecordForm collection="venues" id={id(201)} routes={ROUTES} />, { server });
    const code = await screen.findByTestId('field-fee-currency');
    await waitFor(() => expect(code).toHaveValue('EUR'));
    await user.selectOptions(code, 'USD');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalledTimes(1));
    expect(requests(server, 'PATCH')[0]?.body).toMatchObject({
      data: { attributes: { fee: { amount, currency: 'USD' } } },
    });
    const input = screen.getByTestId('field-fee');
    await user.clear(input);
    await user.type(input, '1234567890123456.13');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalledTimes(2));
    expect(requests(server, 'PATCH')[1]?.body).toMatchObject({
      data: { attributes: { fee: { amount: '1234567890123456.13', currency: 'USD' } } },
    });
  });
  it('refuses a digit beyond the currency exponent as typed and pads to it on send', async () => {
    const user = userEvent.setup();
    const server = exactServer();
    const { navigate } = renderBlock(<RecordForm collection="venues" id={id(201)} routes={ROUTES} />, { server });
    const input = await screen.findByTestId('field-fee');
    await waitFor(() => expect(screen.getByTestId('field-fee-currency')).toHaveValue('EUR'));
    await user.clear(input);
    await user.type(input, '12.505');
    expect(input).toHaveValue('12.50');
    await user.clear(input);
    await user.type(input, '12.5');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(navigate).toHaveBeenCalled());
    expect(requests(server, 'PATCH')[0]?.body).toMatchObject({
      data: { attributes: { fee: { amount: '12.50', currency: 'EUR' } } },
    });
  });
});

describe('RecordForm write-only fields', () => {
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
  function server() {
    return sampleServer({
      collections: [
        { schema: { ...TASKS, fields: [...TASKS.fields, secret] }, records: TASK_RECORDS },
        { schema: PEOPLE, records: PEOPLE_RECORDS },
      ],
    });
  }

  it('masks the control and requires the value on create', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="tasks" routes={ROUTES} />, { server: server() });
    await screen.findByTestId('form-fields');
    const control = screen.getByTestId('field-apiKey');
    expect(control).toHaveAttribute('type', 'password');
    expect(control).not.toHaveAttribute('placeholder');
    await user.type(screen.getByTestId('field-title'), 'Write');
    await user.click(screen.getByTestId('save-button'));
    expect(requests(rendered.server, 'POST')).toHaveLength(0);
  });

  it('keeps a blank value on edit: it is neither required nor sent', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="tasks" id={id(1)} routes={ROUTES} />, {
      server: server(),
    });
    const control = await screen.findByTestId('field-apiKey');
    expect(control).toHaveValue('');
    expect(control).toHaveAttribute('placeholder', 'Leave blank to keep');
    await user.type(control, 'typed');
    await user.clear(control);
    await user.type(screen.getByTestId('field-title'), ' more');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(rendered.server, 'PATCH')).toHaveLength(1));
    expect(JSON.stringify(requests(rendered.server, 'PATCH')[0]?.body)).not.toContain('apiKey');
  });

  it('sends a new value on edit', async () => {
    const user = userEvent.setup();
    const rendered = renderBlock(<RecordForm collection="tasks" id={id(1)} routes={ROUTES} />, {
      server: server(),
    });
    await user.type(await screen.findByTestId('field-apiKey'), 'new-value');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(requests(rendered.server, 'PATCH')).toHaveLength(1));
    expect(JSON.stringify(requests(rendered.server, 'PATCH')[0]?.body)).toContain('new-value');
  });
});

const SUBTASKS = {
  ...TASKS,
  name: 'subtasks',
  displayName: 'Subtasks',
  fields: [
    ...AUDIT,
    field('title', 'STRING', { required: true }),
    field('hours', 'INTEGER'),
    field('task', 'LOOKUP', {
      reference: { target: 'tasks', targetField: 'id', relationshipType: 'MASTER_DETAIL', relationshipName: null },
    }),
  ],
};

const ATOMIC = 'application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"';

/** A create form with a draft grid, through the shared core (kn-dev spec p8/32). */
async function renderLines(answer: () => Response) {
  const list = component('lines', 'kn.related-list', {
    collection: 'subtasks',
    field: 'task',
    columns: ['title', 'hours'],
    create: true,
    delete: true,
  });
  const form = component(
    'form',
    'kn.record-form',
    { collection: 'tasks', routes: ROUTES },
    { slots: { lines: [list] } },
  );
  const allowed = { canCreate: true, canRead: true, canEdit: true, canDelete: true };
  return renderCoreView({
    definition: { nodes: [form] },
    manifest: {
      messages: Object.fromEntries(Object.entries(MESSAGES).filter(([, value]) => typeof value === 'string')),
      routes: [],
      principal: {
        id: 'u1',
        permissions: { objectPermissions: { tasks: allowed, subtasks: allowed }, systemPermissions: {} },
      },
    },
    server: {
      collections: [
        { schema: TASKS, records: [] },
        { schema: SUBTASKS, records: [] },
        { schema: PEOPLE, records: PEOPLE_RECORDS },
      ],
      fieldTypes: FIELD_TYPES,
      intercept: (request) => (request.path === '/api/operations' ? answer() : undefined),
    },
    wrap: (children) => (
      <BlocksProvider
        navigation={{ href: () => '/', navigate: () => {}, openExternal: () => {} }}
        permissions={ALL_ALLOWED}
        fallbacks={FALLBACKS}
        files={NO_FILES}
      >
        {children}
      </BlocksProvider>
    ),
  });
}

describe('RecordForm draft grid', () => {
  it('draft grid keyboard and no write on row leave', async () => {
    const user = userEvent.setup();
    const { server, settle } = await renderLines(() =>
      jsonResponse(200, {
        'atomic:results': [{ data: { type: 'tasks', id: 't1' } }, { data: { type: 'subtasks', id: 's1' } }],
      }),
    );
    const writes = () => server.requests.filter((request) => request.method !== 'GET');
    await user.click(await screen.findByTestId('related-add'));
    const grid = within(await screen.findByRole('grid'));
    const title = await grid.findByRole('textbox', { name: /title/i });
    // The line's control has its own id, apart from the form's field of the same name.
    expect(title).toHaveAttribute('id', 'record-field-title:n1');
    await user.type(title, 'First{Enter}');
    await settle();
    expect(writes()).toHaveLength(0);
    // Escape leaves the control; arrows move between cells.
    await user.type(title, '{Escape}');
    expect(screen.getByTestId('related-cell-0-title')).toHaveFocus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getByTestId('related-cell-0-hours')).toHaveFocus();
    // Leaving the row writes nothing and keeps what was typed.
    await user.click(screen.getByTestId('related-add'));
    await settle();
    expect(writes()).toHaveLength(0);
    expect(screen.getByTestId('related-cell-0-title')).toHaveTextContent('First');
    expect(screen.getByTestId('related-row-1')).toBeInTheDocument();

    await user.type(screen.getByLabelText(/^title/i, { selector: '#record-field-title' }), 'Order');
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(writes()).toHaveLength(1));
    const [sent] = writes();
    expect(sent?.path).toBe('/api/operations');
    expect(sent?.headers.get('Content-Type')).toBe(ATOMIC);
    expect(sent?.headers.get('Idempotency-Key')).toBeTruthy();
    // The blank second row is not sent.
    expect(sent).toMatchObject({ body: { 'atomic:operations': [{ op: 'add' }, { op: 'add' }] } });
  });

  it('a refused line shows its error at the cell and keeps the drafts', async () => {
    const user = userEvent.setup();
    await renderLines(() =>
      jsonResponse(422, {
        errors: [
          {
            status: '422',
            code: 'X',
            detail: 'Title is taken',
            source: { pointer: '/atomic:operations/1/data/attributes/title' },
          },
        ],
      }),
    );
    await user.type(await screen.findByLabelText(/^title/i), 'Order');
    await user.click(screen.getByTestId('related-add'));
    await user.type(await within(screen.getByRole('grid')).findByRole('textbox', { name: /title/i }), 'Dup');
    await user.click(screen.getByTestId('save-button'));
    expect((await screen.findAllByText('Title is taken')).length).toBeGreaterThan(0);
    expect(screen.getByTestId('related-row-0')).toBeInTheDocument();
  });
});
