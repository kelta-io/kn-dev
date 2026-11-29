import type { RenderModelRecordList } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { RecordList, RecordListNode } from './RecordList.tsx';
import { COMPUTED, COMPUTED_RECORD } from './testing/computed.ts';
import { createFakeServer, errorResponse } from './testing/fakeServer.ts';
import { DEAL_RECORDS, DEALS, FIELD_TYPES, id, listView, PEOPLE } from './testing/fixtures.ts';
import { dealsServer, FakeBlocks, ROUTES, STAY, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RecordList',
  meta: { components: ['kn.record-list'] },
} satisfies StoryDefault;

const FILTERS = [
  { field: 'title', control: 'text', op: 'icontains', label: 'Title' },
  {
    field: 'done',
    control: 'select',
    op: 'eq',
    label: 'Status',
    options: [
      { value: 'all', label: 'All' },
      { value: 'open', label: 'Open', filterValue: 'false' },
      { value: 'done', label: 'Done', filterValue: 'true' },
    ],
  },
] as const;

export const Default: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordList
        collection="tasks"
        routes={ROUTES}
        columns={['title', 'owner', 'estimate', 'done', 'dueOn']}
        filters={FILTERS}
        rowActions={['edit', 'delete']}
      />
    </FakeBlocks>
  );
};

export const FixedView: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordList
        collection="tasks"
        routes={ROUTES}
        title="Open tasks"
        defaultSort="-title"
        fixedFilters={[{ field: 'done', op: 'eq', value: false }]}
      />
    </FakeBlocks>
  );
};

export const Misconfigured: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordList collection="tasks" routes={ROUTES} fixedFilters={[{ field: 'done', op: 'unknown', value: false }]} />
    </FakeBlocks>
  );
};

export const Empty: Story = () => {
  const [server] = useState(() => sampleServer());
  return (
    <FakeBlocks server={server}>
      <RecordList collection="readings" routes={ROUTES} />
    </FakeBlocks>
  );
};

export const Loading: Story = () => {
  const [server] = useState(() => sampleServer({ hang: true }));
  return (
    <FakeBlocks server={server}>
      <RecordList collection="tasks" routes={ROUTES} />
    </FakeBlocks>
  );
};

export const LoadError: Story = () => {
  const [server] = useState(() =>
    sampleServer({
      intercept: (request) =>
        request.path === '/api/tasks'
          ? errorResponse(500, 'INTERNAL_ERROR', 'Internal Server Error', {}, 'req-story')
          : undefined,
    }),
  );
  return (
    <FakeBlocks server={server}>
      <RecordList collection="tasks" routes={ROUTES} />
    </FakeBlocks>
  );
};

export const ComputedValues: Story = () => {
  const [server] = useState(() =>
    createFakeServer({ collections: [{ schema: COMPUTED, records: [COMPUTED_RECORD] }], fieldTypes: FIELD_TYPES }),
  );
  return (
    <FakeBlocks server={server}>
      <RecordList collection="computations" routes={ROUTES} />
    </FakeBlocks>
  );
};

/**
 * The deals without their cover URLs: the harness runs under the shell's CSP (`img-src 'self'
 * data:`), which blocks another origin's image; the gallery then shows each title's initial.
 */
const COVERLESS = DEAL_RECORDS.map((record) => ({ ...record, attributes: { ...record.attributes, coverUrl: null } }));

/** A list with saved views and modes (spec p2/28) on a page with these query parameters. */
function ViewsStory({ query }: { readonly query: Readonly<Record<string, string>> }) {
  const [server] = useState(() =>
    dealsServer({
      collections: [{ schema: DEALS, records: COVERLESS }, { schema: PEOPLE }],
      listViews: {
        shared: [
          listView(id(901), 'deals', {
            name: 'open-deals',
            displayName: 'Open deals',
            isDefault: true,
            columns: ['title', 'amount', 'stage'],
            filters: [{ field: 'stage', op: 'eq', value: 'open' }],
          }),
        ],
        personal: [
          listView(id(902), 'deals', {
            name: 'by-stage',
            displayName: 'By stage',
            columns: ['title', 'amount', 'stage'],
            groupBy: 'stage',
          }),
        ],
      },
    }),
  );
  const [navigation] = useState(() => ({ ...STAY, query: (name: string) => query[name] ?? null }));
  return (
    <FakeBlocks server={server} navigation={navigation}>
      <RecordList collection="deals" routes={ROUTES} views />
    </FakeBlocks>
  );
}

export const Views: Story = () => <ViewsStory query={{}} />;

export const Grouped: Story = () => <ViewsStory query={{ view: id(902) }} />;

export const Board: Story = () => <ViewsStory query={{ view: '', mode: 'kanban' }} />;

export const Calendar: Story = () => <ViewsStory query={{ view: '', mode: 'calendar' }} />;

export const Gallery: Story = () => <ViewsStory query={{ view: '', mode: 'gallery' }} />;

export const ViewUnavailable: Story = () => <ViewsStory query={{ view: id(999) }} />;

// The view path: `RecordListNode` drawn from a fixed core model, so these stories read nothing.
const node = { testId: 'view-node-list', nodeId: 'list', props: {}, slots: {}, slotIds: {}, on: {}, pending: false };
const dispatch = () => {};
const link = (route: string, recordId: string) => ({ route, params: { collection: 'deals', id: recordId } });

const READY: RenderModelRecordList = {
  status: 'ready',
  title: 'Deals',
  create: { label: 'New', link: { route: ROUTES.new, params: { collection: 'deals' } } },
  search: { label: 'Search Deals', placeholder: 'Search', text: '' },
  filters: [],
  filtersLabel: 'Filters',
  list: { status: 'ready', fetching: false, error: null },
  columns: [
    { field: 'title', label: 'Title', sortable: true, sort: 'asc' },
    { field: 'amount', label: 'Amount', sortable: true, sort: null },
    { field: 'stage', label: 'Stage', sortable: true, sort: null },
  ],
  rows: [
    {
      key: 'd1',
      link: link(ROUTES.detail, 'd1'),
      cells: [{ text: 'Alpha' }, { text: '1,200' }, { text: 'Open' }],
      edit: { label: 'Edit Alpha', link: link(ROUTES.edit, 'd1') },
      delete: { label: 'Delete Alpha' },
    },
    {
      key: 'd2',
      link: link(ROUTES.detail, 'd2'),
      cells: [{ text: 'Beta' }, { text: '—', empty: true }, { text: 'Won' }],
      edit: { label: 'Edit Beta', link: link(ROUTES.edit, 'd2') },
      delete: { label: 'Delete Beta' },
    },
  ],
  actionsLabel: 'Actions',
  pagination: { page: 1, pages: 1, total: 2, clampedSize: null },
};

export const NodeReady: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordListNode {...node} dispatch={dispatch} model={READY} />
  </FakeBlocks>
);

export const NodeLoading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordListNode {...node} dispatch={dispatch} model={{ status: 'loading', title: '', loadingText: 'Loading' }} />
  </FakeBlocks>
);

export const NodeEmpty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordListNode {...node} dispatch={dispatch} model={{ ...READY, rows: [], emptyText: 'No records yet' }} />
  </FakeBlocks>
);

export const NodeError: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordListNode
      {...node}
      dispatch={dispatch}
      model={{ ...READY, list: { status: 'error', fetching: false, error: { status: 500, requestId: 'req-1' } } }}
    />
  </FakeBlocks>
);

export const NodeBoard: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecordListNode
      {...node}
      dispatch={dispatch}
      model={{
        status: 'ready',
        title: 'Deals',
        create: null,
        search: null,
        views: {
          status: 'ready',
          shared: [],
          personal: [],
          current: null,
          actions: [],
          save: 'Save as',
          publish: null,
          error: null,
          toolbarLabel: 'Views',
        },
        mode: {
          value: 'kanban',
          options: [
            { value: 'table', label: 'Table' },
            { value: 'kanban', label: 'Board' },
          ],
        },
        body: {
          kind: 'kanban',
          fetching: false,
          canMove: true,
          lanes: [
            {
              key: 'open',
              label: 'Open',
              count: 1,
              cards: [{ key: 'd1', title: 'Alpha', link: link(ROUTES.detail, 'd1'), fields: [] }],
            },
            { key: 'won', label: 'Won', count: 0, cards: [] },
          ],
        },
      }}
    />
  </FakeBlocks>
);
