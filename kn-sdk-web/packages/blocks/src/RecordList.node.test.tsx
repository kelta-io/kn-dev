/**
 * `kn.record-list` on the view path, through the shared core (kn-dev spec p1/11 → Record list,
 * p2/28, p2/46 R25, R40): the core reads and decides, `RecordListNode` draws its model with the
 * standalone list's test ids. The core's own fixtures (kn-protocol `ui/conformance/render/models/
 * kn.record-list*.json`) cover the query building, the URL state and the views API.
 */
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { RecordListNode } from './RecordList.tsx';
import { component, renderCoreView, text } from './testing/coreView.tsx';
import type { FakeRequest, FakeServerOptions } from './testing/fakeServer.ts';
import { DEAL_RECORDS, DEALS, FIELD_TYPES, PEOPLE, PEOPLE_RECORDS, TASK_RECORDS, TASKS } from './testing/fixtures.ts';
import { FakeBlocks, ROUTES, sampleServer } from './testing/harness.tsx';
import { MESSAGES } from './testing/render.tsx';
import { createViewRegistry } from './view-runtime/registry.tsx';
// The component loads this as a lazy chunk: loaded here, a query's wait never spends its time on it.
import './field-binder/FieldPicker.tsx';

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.record-list');
  if (entry === undefined) throw new Error('kn.record-list is not compiled');
  return new Map([...base, ['kn.record-list', { ...entry, Component: RecordListNode as never }]]);
}

const ALLOWED = { canCreate: true, canRead: true, canEdit: true, canDelete: true };

function route(name: string, path: string, ref: string, collection: unknown) {
  return { area: 'app', name, path, permissions: [], target: { kind: 'component', ref, params: { collection } } };
}

const MANIFEST = {
  messages: MESSAGES,
  principal: {
    id: 'u1',
    permissions: { objectPermissions: { tasks: ALLOWED, deals: ALLOWED, people: ALLOWED, 'list-views': ALLOWED } },
  },
  routes: [
    route(ROUTES.detail, '/r/:collection/:id', 'kn.record-detail', { $route: 'collection' }),
    route(ROUTES.edit, '/r/:collection/:id/edit', 'kn.record-form', { $route: 'collection' }),
    route(ROUTES.new, '/r/:collection/new', 'kn.record-form', { $route: 'collection' }),
    route(ROUTES.list, '/r/:collection', 'kn.record-list', { $route: 'collection' }),
  ],
};

/** `RouteLink` needs the host's navigation; the core's own reads go through its fake server. */
function links(children: ReactNode): ReactNode {
  return <FakeBlocks server={sampleServer()}>{children}</FakeBlocks>;
}

function tasks(extra: Partial<FakeServerOptions> = {}): FakeServerOptions {
  return {
    collections: [
      { schema: TASKS, records: TASK_RECORDS },
      { schema: PEOPLE, records: PEOPLE_RECORDS },
    ],
    fieldTypes: FIELD_TYPES,
    ...extra,
  };
}

function list(props: Record<string, unknown>) {
  return { nodes: [component('list', 'kn.record-list', { routes: ROUTES, ...props })] };
}

function reads(requests: readonly FakeRequest[], collection: string) {
  return requests.filter((request) => request.method === 'GET' && request.path === `/api/${collection}`);
}

function lastRead(requests: readonly FakeRequest[], collection = 'tasks') {
  const found = reads(requests, collection);
  const last = found[found.length - 1];
  if (last === undefined) throw new Error('no list request');
  return last.url.searchParams;
}

async function open(props: Record<string, unknown>, server: FakeServerOptions = tasks()) {
  return renderCoreView({
    definition: list(props),
    server,
    manifest: MANIFEST,
    registry: registry(),
    wrap: links,
  });
}

describe('kn.record-list through the core', () => {
  it('lists the records with the default columns, New, Edit and the test ids', async () => {
    await open({ collection: 'tasks', rowActions: ['edit', 'delete'] });
    const table = await screen.findByTestId('data-table');
    expect(screen.getByTestId('record-list')).toBeInTheDocument();
    expect(screen.getByRole('heading', { level: 1, name: 'Tasks' })).toBeInTheDocument();
    expect(within(table).getAllByRole('row')).toHaveLength(4);
    expect(screen.getByTestId('row-0')).toHaveTextContent('Write the release notes');
    const headers = within(table)
      .getAllByRole('columnheader')
      .map((header) => header.getAttribute('data-testid'))
      .filter((testId) => testId !== null);
    expect(headers[0]).toBe('header-title');
    expect(screen.getByTestId('new-button')).toHaveAttribute('href', expect.stringContaining(ROUTES.new));
    expect(screen.getByTestId('edit-button-0')).toHaveAttribute('href', expect.stringContaining(ROUTES.edit));
    expect(screen.getByTestId('delete-button-0')).toBeInTheDocument();
  });

  it('puts the favorite toggle for the list page in the header', async () => {
    await open({ collection: 'tasks' });
    await screen.findByTestId('data-table');
    expect(screen.getByTestId('favorite-toggle')).toBeInTheDocument();
  });

  it('takes a header from the tenant message, after a columnLayout label', async () => {
    await renderCoreView({
      definition: list({
        collection: 'tasks',
        columnLayout: [{ field: 'title', label: 'Task' }, { field: 'estimate' }, { field: 'done' }],
      }),
      server: tasks(),
      manifest: {
        ...MANIFEST,
        messages: {
          ...MESSAGES,
          'tenant.record-list.tasks.title': 'Ignored',
          'tenant.record-list.tasks.estimate': 'Hours',
        },
      },
      registry: registry(),
      wrap: links,
    });
    await screen.findByTestId('data-table');
    expect(screen.getByTestId('header-title')).toHaveTextContent('Task');
    expect(screen.getByTestId('header-estimate')).toHaveTextContent('Hours');
    expect(screen.getByTestId('header-done')).toHaveTextContent('Done');
  });

  it('searches the display field on the server after the pause', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'tasks' });
    await screen.findByTestId('data-table');
    await user.type(screen.getByTestId('search-input'), 'notes');
    await waitFor(() => expect(lastRead(harness.server.requests).get('filter[title][icontains]')).toBe('notes'));
  });

  it('sorts on the server and marks the header with aria-sort', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'tasks' });
    const header = await screen.findByTestId('header-title');
    await user.click(within(header).getByRole('button'));
    await harness.settle();
    expect(lastRead(harness.server.requests).get('sort')).toBe('title');
    await waitFor(() => expect(screen.getByTestId('header-title')).toHaveAttribute('aria-sort', 'ascending'));
    await user.click(within(screen.getByTestId('header-title')).getByRole('button'));
    await harness.settle();
    expect(lastRead(harness.server.requests).get('sort')).toBe('-title');
  });

  it('applies a select filter on the server', async () => {
    const user = userEvent.setup();
    const harness = await open({
      collection: 'tasks',
      filters: [
        {
          field: 'done',
          control: 'select',
          op: 'eq',
          label: 'State',
          options: [
            { value: 'all', label: 'All' },
            { value: 'open', label: 'Open', filterValue: 'false' },
          ],
        },
      ],
    });
    await screen.findByTestId('data-table');
    await user.selectOptions(screen.getByTestId('filter-done'), 'open');
    await harness.settle();
    expect(lastRead(harness.server.requests).get('filter[done][eq]')).toBe('false');
  });

  it('pages with Next from the list meta', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'tasks' }, tasks({ pageSize: 2 }));
    const pagination = await screen.findByTestId('pagination');
    await user.click(within(pagination).getByRole('button', { name: /next/i }));
    await harness.settle();
    expect(lastRead(harness.server.requests).get('page[number]')).toBe('2');
  });

  it('opens the detail route on a row click', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'tasks' });
    const row = await screen.findByTestId('row-0');
    await user.click(within(row).getAllByRole('cell')[1] as HTMLElement);
    await harness.settle();
    expect(harness.host.navigate).toHaveBeenCalled();
  });

  it('selectState writes the row id instead of navigating', async () => {
    const user = userEvent.setup();
    const harness = await renderCoreView({
      definition: {
        nodes: [
          component('list', 'kn.record-list', { collection: 'tasks', routes: ROUTES, selectState: 'chosen' }),
          text('shown', { $state: 'chosen' }),
        ],
        state: { chosen: { schema: { type: ['string', 'null'], maxLength: 100 }, default: null } },
      },
      server: tasks(),
      manifest: MANIFEST,
      registry: registry(),
      wrap: links,
    });
    const row = await screen.findByTestId('row-0');
    expect(row).toHaveAttribute('aria-selected', 'false');
    await user.click(within(row).getByText('Write the release notes'));
    await harness.settle();
    await waitFor(() => expect(screen.getByTestId('row-0')).toHaveAttribute('aria-selected', 'true'));
    expect(harness.host.navigate).not.toHaveBeenCalled();
    const id = TASK_RECORDS[0]?.id;
    expect(screen.getByTestId('view-node-shown')).toHaveTextContent(String(id));
  });

  it('deletes a row after the confirmation, asking again with the count on 409', async () => {
    const user = userEvent.setup();
    const first = TASK_RECORDS[0]?.id ?? '';
    const harness = await open({ collection: 'tasks', rowActions: ['delete'] }, tasks({ cascades: { [first]: 3 } }));
    await user.click(await screen.findByTestId('delete-button-0'));
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await harness.settle();
    const second = await screen.findByRole('alertdialog', { name: 'Delete the related records too?' });
    expect(second).toHaveTextContent('This will permanently delete 3 records.');
    await user.click(within(second).getByRole('button', { name: /delete/i }));
    await harness.settle();
    const deletes = harness.server.requests.filter((request) => request.method === 'DELETE');
    expect(deletes).toHaveLength(2);
    expect(deletes[1]?.url.searchParams.get('confirmDestructive')).toBe('true');
    expect(harness.host.toast).toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole('alertdialog')).toBeNull());
  });

  it('shows list-misconfigured and reads no record for a fixed filter the field refuses', async () => {
    const harness = await open({ collection: 'tasks', fixedFilters: [{ field: 'title', op: 'nope', value: 'x' }] });
    expect(await screen.findByTestId('list-misconfigured')).toBeInTheDocument();
    expect(reads(harness.server.requests, 'tasks')).toHaveLength(0);
  });

  it('holds its collection on the socket (spec p3/12 C11, p2/46 R40)', async () => {
    const harness = await open({ collection: 'tasks' });
    await screen.findByTestId('data-table');
    expect(harness.host.realtimeSend).toHaveBeenCalledWith(expect.objectContaining({ collection: 'tasks' }));
  });

  it('heads the page with a bound message title', async () => {
    await renderCoreView({
      definition: list({ collection: 'tasks', title: { $message: 'core.approvals.waiting' } }),
      server: tasks(),
      manifest: { ...MANIFEST, messages: { ...MESSAGES, 'core.approvals.waiting': 'Waiting on me' } },
      registry: registry(),
      wrap: links,
    });
    expect(await screen.findByRole('heading', { level: 1, name: 'Waiting on me' })).toBeInTheDocument();
  });
});

describe('kn.record-list with views through the core', () => {
  const deals = (): FakeServerOptions => ({
    collections: [
      { schema: DEALS, records: DEAL_RECORDS },
      { schema: PEOPLE, records: PEOPLE_RECORDS },
    ],
    fieldTypes: FIELD_TYPES,
  });

  it('draws the view toolbar, the options and the table', async () => {
    await open({ collection: 'deals', views: true }, deals());
    expect(await screen.findByTestId('data-table')).toBeInTheDocument();
    expect(screen.getByTestId('view-selector')).toBeInTheDocument();
    expect(screen.getByTestId('mode-switcher')).toBeInTheDocument();
    expect(screen.getByTestId('column-chooser')).toBeInTheDocument();
    expect(screen.getByTestId('group-by')).toBeInTheDocument();
    expect(screen.getByTestId('filter-builder')).toBeInTheDocument();
    expect(screen.getByTestId('save-view-button')).toBeInTheDocument();
  });

  it('groups with the totals from one aggregate request', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'deals', views: true }, deals());
    await screen.findByTestId('data-table');
    await user.selectOptions(screen.getByTestId('group-by'), 'stage');
    await harness.settle();
    expect(harness.server.requests.some((request) => request.path === '/api/deals/_aggregate')).toBe(true);
    expect(await screen.findByTestId('group-header-open')).toBeInTheDocument();
  });

  it('switches to the board', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'deals', views: true }, deals());
    await screen.findByTestId('data-table');
    await user.click(screen.getByTestId('mode-switcher'));
    await user.click(await screen.findByTestId('mode-kanban'));
    await act(async () => {
      await harness.settle();
    });
    expect(await screen.findByTestId('kanban-board')).toBeInTheDocument();
    expect(screen.getByTestId('kanban-lane-open')).toBeInTheDocument();
  });

  it('adds a filter builder row and sends it after the pause', async () => {
    const user = userEvent.setup();
    const harness = await open({ collection: 'deals', views: true }, deals());
    await screen.findByTestId('data-table');
    await user.click(screen.getByTestId('filter-add'));
    const row = await screen.findByTestId('filter-row-0');
    await user.click(within(row).getByTestId('filter-field-0'));
    await user.click(await screen.findByTestId('field-binder-row-title'));
    await user.type(within(row).getByRole('textbox'), 'Beta');
    await waitFor(() => expect(lastRead(harness.server.requests, 'deals').get('filter[title][eq]')).toBe('Beta'), {
      timeout: 2000,
    });
  });
});
