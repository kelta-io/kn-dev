/**
 * The record page blocks through the shared core (kn-dev spec p2/34, p2/46 R25, R27, R46):
 * `kn.record-detail`, `kn.record-section`, `kn.record-field`, `kn.record-header`,
 * `kn.related-list` and `kn.action-button` drawn from the core's models. The core's own fixtures
 * cover the reads and rules; these hold the DOM, the test ids and the events.
 */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useContext } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { ActionButtonNode } from './ActionButton.tsx';
import type { RecordAction, RecordActionProps } from './context.tsx';
import { blocksMessages } from './messages.ts';
import { RecordDetailNode } from './RecordDetail.tsx';
import { RecordFieldNode } from './RecordField.tsx';
import { RecordHeaderNode } from './RecordHeader.tsx';
import { RecordSectionNode } from './RecordSection.tsx';
import { RelatedListNode } from './RelatedList.tsx';
import { RecordContext, RecordPageProvider, type RecordPageProviderProps } from './record-page.tsx';
import { component, renderCoreView } from './testing/coreView.tsx';
import { errorResponse, type Intercept } from './testing/fakeServer.ts';
import {
  CURRENCIES,
  CURRENCY_RECORDS,
  FIELD_TYPES,
  id,
  PEOPLE,
  PEOPLE_RECORDS,
  TASK_RECORDS,
  TASKS,
  VENUE_RECORDS,
  VENUES,
} from './testing/fixtures.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { createViewRegistry, type ViewComponentProps } from './view-runtime/registry.tsx';
// The component loads this as a lazy chunk: loaded here, a query's wait never spends its time on it.
import './RecordActivity.tsx';

const NODES: Readonly<Record<string, (props: ViewComponentProps<never>) => ReactNode>> = {
  'kn.record-detail': RecordDetailNode,
  'kn.record-section': RecordSectionNode,
  'kn.record-field': RecordFieldNode,
  'kn.record-header': RecordHeaderNode,
  'kn.related-list': RelatedListNode,
  'kn.action-button': ActionButtonNode,
};

function registry() {
  const base = createViewRegistry();
  return new Map([
    ...base,
    ...Object.entries(NODES).map(([key, Component]) => {
      const entry = base.get(key);
      if (entry === undefined) throw new Error(`${key} is not compiled`);
      return [key, { ...entry, Component: Component as never }] as const;
    }),
  ]);
}

const MANIFEST = {
  messages: Object.fromEntries(Object.entries(blocksMessages).filter(([, value]) => typeof value === 'string')),
  principal: {
    id: 'u1',
    permissions: {
      objectPermissions: {
        tasks: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
        people: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
        venues: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
      },
    },
  },
  routes: [
    route('records.list', '/r/:collection', 'kn.record-list', { collection: { $route: 'collection' } }),
    // The record page's row: its routes and actions are a view detail's when it names none.
    route('records.detail', '/r/:collection/:id', 'kn.record-detail', {
      collection: { $route: 'collection' },
      routes: { list: 'records.list', detail: 'records.detail', edit: 'tasks.edit' },
      actions: ['test.act'],
    }),
    route('tasks.edit', '/tasks/:id/edit', 'kn.record-form', { collection: 'tasks' }),
  ],
};

function route(name: string, path: string, ref: string, params: Record<string, unknown>) {
  return { area: 'app', name, path, permissions: [], target: { kind: 'component', ref, params } };
}

const ROUTES = { list: 'records.list', detail: 'records.detail', edit: 'tasks.edit' };

const PEOPLE_WITH_TASKS = {
  ...PEOPLE,
  trackHistory: true,
  relatedLists: [{ collection: 'tasks', field: 'owner', displayName: 'Tasks' }],
};

function ActionDialog({ record, close }: RecordActionProps) {
  return (
    <div role="dialog" aria-label="Action">
      {record.id}
      <button type="button" onClick={close}>
        Done
      </button>
    </div>
  );
}

const ACTION_LABEL = String(blocksMessages['blocks.related.empty']);

const RECORD_ACTIONS: Readonly<Record<string, RecordAction>> = {
  'test.act': { key: 'test.act', labelKey: 'blocks.related.empty', Dialog: ActionDialog },
};

function detail(collection: string, recordId: string, slots: Record<string, unknown[]> = {}) {
  return {
    nodes: [component('detail', 'kn.record-detail', { collection, id: recordId, routes: ROUTES }, { slots })],
  };
}

async function open(
  definition: Record<string, unknown>,
  page?: Omit<RecordPageProviderProps, 'children'>,
  recordActions: Readonly<Record<string, RecordAction>> = {},
  intercept?: Intercept,
) {
  const blocks = sampleServer();
  const harness = await renderCoreView({
    definition,
    server: {
      collections: [
        { schema: TASKS, records: TASK_RECORDS },
        { schema: PEOPLE_WITH_TASKS, records: PEOPLE_RECORDS },
        { schema: VENUES, records: VENUE_RECORDS },
        { schema: CURRENCIES, records: CURRENCY_RECORDS },
      ],
      fieldTypes: FIELD_TYPES,
      ...(intercept === undefined ? {} : { intercept }),
    },
    manifest: MANIFEST,
    registry: registry(),
    wrap: (children) => (
      <FakeBlocks server={blocks} recordActions={recordActions}>
        {page === undefined ? children : <RecordPageProvider {...page}>{children}</RecordPageProvider>}
      </FakeBlocks>
    ),
  });
  return { ...harness, blocks };
}

/** Host content in a route slot that reads `RecordContext`, as a shell slot view does. */
function Reader(): ReactNode {
  const context = useContext(RecordContext);
  return (
    <p data-testid="slot-reader">
      {context === null ? 'none' : `${context.collection}/${context.record.id}/${context.fields.length}`}
    </p>
  );
}

describe('kn.record-detail through the core', () => {
  it('shows the display value as the h1, every field, Edit and More actions', async () => {
    await open(detail('tasks', id(1)));
    expect(await screen.findByRole('heading', { level: 1, name: 'Write the release notes' })).toBeInTheDocument();
    const values = screen.getByTestId('field-values');
    const labels = within(values)
      .getAllByRole('term')
      .map((term) => term.textContent);
    expect(labels.slice(0, 2)).toEqual(['Title', 'Notes']);
    expect(labels.slice(-4)).toEqual(['Created at', 'Created by', 'Updated at', 'Updated by']);
    expect(screen.getByTestId('edit-button')).toHaveAttribute('href', `#tasks.edit?collection=tasks&id=${id(1)}`);
    expect(screen.getByRole('button', { name: /more actions/i })).toBeInTheDocument();
    expect(screen.getByTestId('inline-field-title')).toBeInTheDocument();
    expect(screen.queryByTestId('inline-field-createdAt')).not.toBeInTheDocument();
  });

  it('commits an inline edit of one field with If-Match on Enter', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)));
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    const input = await screen.findByRole('textbox', { name: /title/i });
    await waitFor(() => expect(input).toHaveFocus());
    await user.clear(input);
    await user.type(input, 'Release notes, final{Enter}');
    await harness.settle();
    await waitFor(() => expect(screen.getByTestId('inline-field-title')).toHaveTextContent('Release notes, final'));
    const patch = harness.server.requests.find((request) => request.method === 'PATCH');
    expect(patch?.headers.get('If-Match')).toBeTruthy();
    expect(patch?.body).toEqual({ data: { type: 'tasks', id: id(1), attributes: { title: 'Release notes, final' } } });
  });

  // Kn-dev spec p10/03 R33, R35: the core reads the currencies; no manifest names them.
  it('offers the served currencies in an inline money edit', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('venues', id(201)));
    await user.click(await screen.findByRole('button', { name: /edit fee/i }));
    const code = await screen.findByTestId('field-fee-currency');
    await waitFor(() => expect(within(code).getByRole('option', { name: /USD/ })).toBeInTheDocument());
    expect(within(code).queryByRole('option', { name: /DEM/ })).not.toBeInTheDocument();
    await user.selectOptions(code, 'USD');
    await user.type(screen.getByTestId('field-fee'), '{Enter}');
    await harness.settle();
    const patch = harness.server.requests.find((request) => request.method === 'PATCH');
    expect(patch?.body).toEqual({
      data: { type: 'venues', id: id(201), attributes: { fee: { amount: '1234.50', currency: 'USD' } } },
    });
  });

  it('cancels an inline edit on Escape without a write', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)));
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    await user.type(await screen.findByRole('textbox', { name: /title/i }), ' more{Escape}');
    await harness.settle();
    expect(screen.queryByRole('textbox', { name: /title/i })).not.toBeInTheDocument();
    expect(harness.server.requests.some((request) => request.method === 'PATCH')).toBe(false);
  });

  // Kn-dev spec p8/28 R8b.
  it('shows a refusal about another field at the open one, and keeps working', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)), undefined, {}, (request) =>
      request.method === 'PATCH'
        ? errorResponse(422, 'VALIDATION_RULE_FAILED', 'Must be after the start', {
            source: { pointer: '/data/attributes/dueOn' },
          })
        : undefined,
    );
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    const input = await screen.findByRole('textbox', { name: /title/i });
    await user.clear(input);
    await user.type(input, 'Notes{Enter}');
    await harness.settle();
    const field = screen.getByTestId('inline-field-title');
    expect(field).toHaveTextContent('Due on: Must be after the start');
    expect(within(field).getByRole('textbox')).toHaveValue('Notes');
    expect(within(field).getByRole('textbox')).toBeEnabled();
    await user.type(within(field).getByRole('textbox'), '{Escape}');
    await harness.settle();
    expect(within(screen.getByTestId('inline-field-title')).queryByRole('textbox')).not.toBeInTheDocument();
  });

  it('opens a field clicked during a save once the save is done', async () => {
    const user = userEvent.setup();
    let release = (): void => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    const harness = await open(detail('tasks', id(1)), undefined, {}, async (request) => {
      if (request.method === 'PATCH') await held;
      return undefined;
    });
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    await user.type(await screen.findByRole('textbox', { name: /title/i }), ' 2');
    await user.click(within(screen.getByTestId('inline-field-notes')).getByRole('button'));
    expect(within(screen.getByTestId('inline-field-notes')).queryByRole('textbox')).not.toBeInTheDocument();
    release();
    await harness.settle();
    const notes = within(screen.getByTestId('inline-field-notes')).getByRole('textbox');
    expect(notes).toBeEnabled();
    expect(notes).toHaveFocus();
    expect(within(screen.getByTestId('inline-field-title')).queryByRole('textbox')).not.toBeInTheDocument();
  });

  it('asks before another field drops text that was not saved', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)));
    const confirm = vi.mocked(harness.host.confirm);
    confirm.mockResolvedValueOnce(false);
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    const input = await screen.findByRole('textbox', { name: /title/i });
    await user.clear(input);
    await user.click(within(screen.getByTestId('inline-field-notes')).getByRole('button'));
    await harness.settle();
    expect(confirm).toHaveBeenCalledTimes(1);
    expect(within(screen.getByTestId('inline-field-title')).getByRole('textbox')).toHaveValue('');
    await user.click(within(screen.getByTestId('inline-field-notes')).getByRole('button'));
    await harness.settle();
    expect(confirm).toHaveBeenCalledTimes(2);
    expect(within(screen.getByTestId('inline-field-notes')).getByRole('textbox')).toBeInTheDocument();
    expect(harness.server.requests.some((request) => request.method === 'PATCH')).toBe(false);
  });

  it('deletes after the confirmation and goes to the list', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)));
    await user.click(await screen.findByRole('button', { name: /more actions/i }));
    await user.click(await screen.findByTestId('delete-button'));
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await harness.settle();
    expect(harness.server.requests.some((request) => request.method === 'DELETE')).toBe(true);
    await waitFor(() => expect(harness.host.navigate).toHaveBeenCalled());
  });

  it('lists the related records with links', async () => {
    await open(detail('people', id(101)));
    const list = await screen.findByTestId('related-list');
    expect(within(list).getByRole('heading', { name: 'Tasks' })).toBeInTheDocument();
    const row = within(list).getByTestId('related-row-0');
    expect(within(row).getByRole('link', { name: 'Write the release notes' })).toHaveAttribute(
      'href',
      `#records.detail?collection=tasks&id=${id(1)}`,
    );
  });

  it('shows the record error with Retry', async () => {
    await open(detail('tasks', id(999)));
    expect(await screen.findByTestId('fallback-not-found-record')).toBeInTheDocument();
  });

  it('draws the body slot, a section, a field and the header', async () => {
    const user = userEvent.setup();
    const harness = await open(
      detail('tasks', id(1), {
        header: [component('header', 'kn.record-header', { titleFields: ['title'], metaFields: ['estimate'] })],
        body: [
          component(
            'main',
            'kn.record-section',
            { title: 'Main', columns: 2 },
            {
              slots: {
                children: [
                  component('f-title', 'kn.record-field', { field: 'title', label: 'What', help: 'A line' }),
                  component('f-missing', 'kn.record-field', { field: 'nope' }),
                ],
              },
            },
          ),
        ],
      }),
    );
    const header = await screen.findByTestId('record-header');
    expect(within(header).getByRole('heading', { level: 1, name: 'Write the release notes' })).toBeInTheDocument();
    expect(within(header).getByRole('listitem')).toHaveTextContent('3');
    expect(screen.queryByTestId('field-values')).not.toBeInTheDocument();
    const field = screen.getByTestId('record-field-title');
    expect(within(field).getByRole('term')).toHaveTextContent('What');
    expect(within(field).getByText('A line')).toBeInTheDocument();
    expect(screen.getByTestId('record-field-unknown')).toBeInTheDocument();
    // The section collapses through the core, which keeps the user's choice.
    await user.click(screen.getByRole('button', { name: 'Collapse Main' }));
    await harness.settle();
    expect(await screen.findByRole('button', { name: 'Expand Main' })).toHaveAttribute('aria-expanded', 'false');
  });

  it('draws a field edit through kn.record-field', async () => {
    const user = userEvent.setup();
    const harness = await open(
      detail('tasks', id(1), { body: [component('f-title', 'kn.record-field', { field: 'title' })] }),
    );
    await user.click(await screen.findByRole('button', { name: /edit title/i }));
    const input = await screen.findByRole('textbox', { name: /title/i });
    await user.clear(input);
    await user.type(input, 'Done{Enter}');
    await harness.settle();
    expect(harness.server.requests.find((request) => request.method === 'PATCH')?.body).toEqual({
      data: { type: 'tasks', id: id(1), attributes: { title: 'Done' } },
    });
  });

  it('draws a kn.record-field value with the Ledger field display (ops/ui-ledger R18)', async () => {
    const user = userEvent.setup();
    await open(
      detail('tasks', id(1), {
        body: [
          component('f-details', 'kn.record-field', { field: 'details', readOnly: true }),
          component('f-details-edit', 'kn.record-field', { field: 'details' }),
          component('f-done', 'kn.record-field', { field: 'done', readOnly: true }),
        ],
      }),
    );
    const [details, editable] = await screen.findAllByTestId('record-field-details');
    if (details === undefined || editable === undefined) throw new Error('two details fields');
    // A JSON object is key/value rows with a "View raw" toggle, not raw braces.
    expect(within(details).getByText('channel')).toBeInTheDocument();
    expect(within(details).getByText('docs')).toBeInTheDocument();
    expect(within(details).queryByText(/[{}]/)).not.toBeInTheDocument();
    await user.click(within(details).getByRole('button', { name: 'View raw' }));
    expect(within(details).getByText(/"channel": "docs"/)).toBeInTheDocument();
    // Inside the inline edit button the rows show without a nested toggle.
    expect(within(editable).getByText('channel')).toBeInTheDocument();
    expect(within(editable).queryByRole('button', { name: 'View raw' })).not.toBeInTheDocument();
    // False is a dash, with "No" for assistive technology.
    const done = screen.getByTestId('record-field-done');
    expect(within(done).getByText('—')).toBeInTheDocument();
    expect(within(done).getByText('No')).toHaveClass('sr-only');
  });

  it('shows the tabs slot sections as tabs after Details, and the route slot items', async () => {
    const user = userEvent.setup();
    await open(
      detail('tasks', id(1), {
        tabs: [
          component(
            'more',
            'kn.record-section',
            { title: 'More' },
            { slots: { children: [component('f-notes', 'kn.record-field', { field: 'notes' })] } },
          ),
        ],
        rail: [
          component('go', 'kn.action-button', {
            label: 'Open people',
            route: 'records.list',
            params: { collection: 'people' },
          }),
        ],
      }),
      {
        tabs: [{ name: 'extra', label: 'Extra', content: <p>Slot tab</p> }],
        slotActions: [{ key: 'slot', label: 'Slot action', route: 'records.list' }],
        rail: <p>Slot rail</p>,
      },
    );
    const tabs = await screen.findByTestId('record-tabs');
    expect(
      within(tabs)
        .getAllByRole('tab')
        .map((tab) => tab.textContent),
    ).toEqual(['Details', 'More', 'Extra']);
    await user.click(within(tabs).getByRole('tab', { name: 'More' }));
    expect(await screen.findByTestId('record-field-notes')).toBeInTheDocument();
    await user.click(within(tabs).getByRole('tab', { name: 'Extra' }));
    expect(await screen.findByText('Slot tab')).toBeInTheDocument();
    const rail = screen.getByTestId('record-rail');
    expect(rail).toBeVisible();
    expect(within(rail).getByTestId('action-button')).toHaveAttribute('href', '#records.list?collection=people');
    expect(within(rail).getByText('Slot rail')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /more actions/i }));
    expect(await screen.findByRole('menuitem', { name: 'Slot action' })).toBeInTheDocument();
  });

  it('takes the record page routes when the view names none, and opens a record action', async () => {
    const user = userEvent.setup();
    await open(
      { nodes: [component('detail', 'kn.record-detail', { collection: 'tasks', id: id(1) })] },
      undefined,
      RECORD_ACTIONS,
    );
    expect(await screen.findByTestId('edit-button')).toHaveAttribute(
      'href',
      `#tasks.edit?collection=tasks&id=${id(1)}`,
    );
    await user.click(screen.getByRole('button', { name: /more actions/i }));
    expect(await screen.findByTestId('delete-button')).toBeInTheDocument();
    await user.click(screen.getByRole('menuitem', { name: ACTION_LABEL }));
    const dialog = await screen.findByRole('dialog', { name: 'Action' });
    expect(dialog).toHaveTextContent(id(1));
    await user.click(within(dialog).getByRole('button', { name: 'Done' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Action' })).not.toBeInTheDocument());
  });

  it('hides a record action its visible rule refuses', async () => {
    const user = userEvent.setup();
    await open({ nodes: [component('detail', 'kn.record-detail', { collection: 'tasks', id: id(1) })] }, undefined, {
      'test.act': { ...RECORD_ACTIONS['test.act'], visible: () => false } as RecordAction,
    });
    await user.click(await screen.findByRole('button', { name: /more actions/i }));
    await screen.findByTestId('delete-button');
    expect(screen.queryByRole('menuitem', { name: ACTION_LABEL })).not.toBeInTheDocument();
  });

  it('draws the favorite, the Activity panel and the History tab', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('people', id(101)));
    expect(await screen.findByTestId('favorite-toggle')).toBeInTheDocument();
    // Activity is collapsed and reads only once opened.
    const summary = screen.getByText('Activity', { selector: 'summary' });
    await user.click(summary);
    expect(await screen.findByTestId('record-activity')).toBeInTheDocument();
    const tabs = screen.getByTestId('record-tabs');
    await user.click(within(tabs).getByRole('tab', { name: 'History' }));
    await harness.settle();
    await waitFor(() =>
      expect(harness.blocks.requests.some((request) => request.path === `/api/people/${id(101)}/_history`)).toBe(true),
    );
  });

  it('gives the route slot content the record through RecordContext', async () => {
    await open(detail('tasks', id(1)), { rail: <Reader /> });
    await waitFor(() => expect(screen.getByTestId('slot-reader')).toHaveTextContent(`tasks/${id(1)}/`));
    expect(screen.getByTestId('slot-reader').textContent).not.toMatch(/\/0$/);
  });

  it('gives RecordContext the record without reading its reference labels again', async () => {
    const harness = await open(detail('tasks', id(1)), { rail: <Reader /> });
    await waitFor(() => expect(screen.getByTestId('slot-reader')).toHaveTextContent(`tasks/${id(1)}/`));
    await harness.settle();
    // The core read the owner's label (`GET /api/people?filter[id][in]=…`); the context reads none.
    expect(harness.server.requests.some((request) => request.path === '/api/people')).toBe(true);
    expect(harness.blocks.requests.filter((request) => request.path.includes('people'))).toEqual([]);
  });

  it('closes the delete dialog when the collection is read-only', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)), undefined, {}, (request) =>
      request.method === 'DELETE'
        ? errorResponse(403, 'READ_ONLY_COLLECTION', 'This collection is read-only.')
        : undefined,
    );
    await user.click(await screen.findByRole('button', { name: /more actions/i }));
    await user.click(await screen.findByTestId('delete-button'));
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await harness.settle();
    await waitFor(() => expect(screen.queryByTestId('confirm-dialog-confirm')).not.toBeInTheDocument());
    expect(harness.host.toast).toHaveBeenCalled();
  });

  it('searches a reference in its inline edit through the core', async () => {
    const user = userEvent.setup();
    const harness = await open(detail('tasks', id(1)));
    await user.click(await screen.findByRole('button', { name: /edit owner/i }));
    const box = await screen.findByRole('combobox');
    await user.type(box, 'Al');
    await harness.settle();
    await waitFor(() =>
      expect(
        harness.server.requests.some((request) => request.method === 'GET' && request.path === '/api/people'),
      ).toBe(true),
    );
    expect(await screen.findByRole('option', { name: /Alex Kim/ })).toBeInTheDocument();
  });

  it('draws a tabs-slot group as a collapsible group of its own tabs below the fields', async () => {
    const user = userEvent.setup();
    const harness = await open(
      detail('tasks', id(1), {
        tabs: [
          component(
            'more',
            'kn.record-section',
            { title: 'More' },
            { slots: { children: [component('f-notes', 'kn.record-field', { field: 'notes' })] } },
          ),
          component(
            'group',
            'kn.record-section',
            { title: 'Related' },
            {
              slots: {
                children: [
                  component(
                    'g-a',
                    'kn.record-section',
                    { title: 'First' },
                    {
                      slots: { children: [component('g-a-f', 'kn.record-field', { field: 'estimate' })] },
                    },
                  ),
                  component(
                    'g-b',
                    'kn.record-section',
                    { title: 'Second' },
                    {
                      slots: { children: [component('g-b-f', 'kn.record-field', { field: 'budget' })] },
                    },
                  ),
                ],
              },
            },
          ),
        ],
      }),
    );
    const tabs = await screen.findByTestId('record-tabs');
    // The group is not a tab of the page.
    const pageTabs = within(screen.getByRole('tablist', { name: 'Record tabs' }))
      .getAllByRole('tab')
      .map((tab) => tab.textContent);
    expect(pageTabs).toContain('More');
    expect(pageTabs).not.toContain('Related');
    expect(tabs).toBeInTheDocument();
    const toggle = screen.getByRole('button', { name: 'Related' });
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const group = within(screen.getByRole('tablist', { name: 'Related' }));
    expect(group.getAllByRole('tab').map((tab) => tab.textContent)).toEqual(['First', 'Second']);
    expect(screen.getByTestId('record-field-estimate')).toBeInTheDocument();
    await user.click(group.getByRole('tab', { name: 'Second' }));
    await harness.settle();
    expect(await screen.findByTestId('record-field-budget')).toBeInTheDocument();
    await user.click(toggle);
    await harness.settle();
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Related' })).toHaveAttribute('aria-expanded', 'false'),
    );
    expect(
      screen
        .getAllByRole('tablist', { hidden: true })
        .map((list) => list.getAttribute('aria-label'))
        .filter((label) => label === 'Related'),
    ).toEqual([]);
  });
});
