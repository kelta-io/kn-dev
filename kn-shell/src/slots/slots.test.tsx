// Slot assignments in the shell (spec p2/34 R12, R18–R23).
import { act, screen, waitFor, within } from '@testing-library/react';
import type { ComponentType, ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import components from '../../catalog/components.json';
import { readUiManifest, type UiSlotRow } from '../boot/loads.ts';
import { RealtimeProvider } from '../realtime/provider.tsx';
import { SLUG } from '../testing/fakes.ts';
import { fakeSockets } from '../testing/realtime.ts';
import { type ApiHandler, apiError, jsonApi, list, renderShell, SEED_ROUTES } from '../testing/shell.tsx';
import { SLOT_COMPONENTS, SlotItem } from './slots.tsx';

const LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

function render(name: string, nodes: readonly unknown[]): Response {
  return jsonApi(200, {
    data: {
      type: 'view-renders',
      id: name,
      attributes: {
        contractVersion: 1,
        viewVersion: 1,
        area: 'app',
        contentHash: 'a'.repeat(64),
        definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes },
      },
      meta: {
        viewStamp: {
          subjectId: 'subject',
          tenantId: 'tenant',
          authzRevision: '1',
          catalogGeneration: '1',
          limitGeneration: '1',
          globalGeneration: '1',
        },
        effectiveLimits: LIMITS,
      },
    },
  });
}

// The core draws a field of a known type only.
const FIELD_TYPES = () =>
  list(
    [
      {
        type: 'field-types',
        id: 'STRING',
        attributes: {
          key: 'STRING',
          displayName: 'Text',
          renderer: 'text',
          formatter: null,
          storageType: 'string',
          companions: [],
          active: true,
        },
      },
    ],
    '/api/field-types',
  );

const API: Readonly<Record<string, ApiHandler>> = {
  'GET /api/field-types': () => FIELD_TYPES(),
  'GET /api/collection-definitions/events': () =>
    jsonApi(200, {
      data: {
        type: 'collection-definitions',
        id: 'events',
        attributes: {
          name: 'events',
          displayName: 'Events',
          displayField: 'kind',
          fields: [{ name: 'kind', type: 'STRING', displayName: 'Kind' }],
        },
        links: { self: `/${SLUG}/api/collection-definitions/events` },
      },
    }),
  'GET /api/events': () =>
    list(
      [{ type: 'events', id: 'e1', attributes: { kind: 'one' }, links: { self: `/${SLUG}/api/events/e1` } }],
      '/api/events',
    ),
  'GET /api/events/e1': () =>
    jsonApi(200, {
      data: { type: 'events', id: 'e1', attributes: { kind: 'one' }, links: { self: `/${SLUG}/api/events/e1` } },
    }),
};

const slot = (over: Partial<UiSlotRow> & Pick<UiSlotRow, 'name' | 'slot' | 'target'>): UiSlotRow => ({
  area: 'app',
  collection: 'events',
  title: null,
  sortOrder: 0,
  ...over,
});

const action = (label: string, params: object = {}) => ({
  kind: 'component',
  ref: 'kn.action-button',
  params: { label, route: 'core.app.home', ...params },
});

const node = (id: string, type: string, props: object, version: string, slots: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: version,
  props,
  slots,
  events: {},
});

const LEASE = '00000000-0000-7000-8000-00000000000a';
const TOKEN = { accessToken: () => 'token', refresh: () => Promise.resolve(true) };
const NO_TOKEN_FEED = () => () => {};

function realtime() {
  const { sockets, create } = fakeSockets();
  const wrap = (children: ReactNode): ReactNode => (
    <RealtimeProvider
      slug={SLUG}
      url="wss://example.test/ws"
      enabled
      token={TOKEN}
      tokenChanges={NO_TOKEN_FEED}
      createSocket={create}
    >
      {children}
    </RealtimeProvider>
  );
  const ack = async (): Promise<void> => {
    await waitFor(() => expect(sockets).toHaveLength(1));
    const socket = sockets[0];
    act(() => socket?.serverOpen());
    const frames = socket?.sent as { type: string; subscriptionId: string }[];
    await waitFor(() => expect(frames.some((frame) => frame.type === 'view.subscribe')).toBe(true));
    act(() =>
      socket?.serverSend({
        type: 'view.subscribed',
        subscriptionId: frames.filter((frame) => frame.type === 'view.subscribe').at(-1)?.subscriptionId ?? '',
        watchGeneration: LEASE,
        sequence: '1',
      }),
    );
  };
  return { wrap, ack };
}

const RECORD = '/app/o/events/e1';

const Broken: ComponentType = () => {
  throw new Error('broken item');
};

const BROKEN_ROW = slot({ name: 'tenant.bad', slot: 'detail.rail', target: { kind: 'component', ref: 'x.broken' } });

function PageWithBrokenItem(): ReactNode {
  return (
    <>
      <SlotItem row={BROKEN_ROW} components={{ 'x.broken': Broken }} />
      <p>The page stands</p>
    </>
  );
}

describe('the manifest', () => {
  it('reads slotAssignments in order, and drops a row without a slot', () => {
    const read = readUiManifest({
      data: {
        type: 'ui-manifests',
        id: 'u',
        relationships: {
          slotAssignments: {
            data: [
              { type: 'ui-slot-assignments', id: 'b' },
              { type: 'ui-slot-assignments', id: 'a' },
              { type: 'ui-slot-assignments', id: 'c' },
            ],
          },
        },
      },
      included: [
        {
          type: 'ui-slot-assignments',
          id: 'a',
          attributes: { name: 'tenant.a', slot: 'shell.header', collection: null, target: action('A'), sortOrder: 2 },
        },
        {
          type: 'ui-slot-assignments',
          id: 'b',
          attributes: { name: 'tenant.b', slot: 'detail.tab', area: 'setup', collection: 'events', title: 'B' },
        },
        { type: 'ui-slot-assignments', id: 'c', attributes: { name: 'tenant.c' } },
      ],
    });
    expect(read.slotAssignments.map((row) => row.name)).toEqual(['tenant.b', 'tenant.a']);
    expect(read.slotAssignments[0]).toMatchObject({ area: 'setup', collection: 'events', title: 'B' });
    expect(read.slotAssignments[1]).toMatchObject({ area: 'app', collection: null, sortOrder: 2 });
  });

  it('answers no rows for an older manifest', () => {
    expect(readUiManifest({ data: { type: 'ui-manifests', id: 'u' } }).slotAssignments).toEqual([]);
  });
});

/** A `view` route over `events` records whose view is one `kn.record-detail` (spec p2/34 R19). */
function viewRoute(slots: boolean) {
  const seed = SEED_ROUTES.find((row) => row.name === 'core.app.record');
  if (seed === undefined) {
    throw new Error('no core.app.record seed');
  }
  return {
    ...seed,
    name: 'tenant.arranged',
    path: '/arranged/:id',
    target: { kind: 'view', ref: 'tenant.events', params: { slots } },
  };
}

const VIEW_ROUTE_API: Readonly<Record<string, ApiHandler>> = {
  ...API,
  'GET /api/ui-views/tenant.events/render': () =>
    render('tenant.events', [
      node(
        'record',
        'kn.record-detail',
        { collection: 'events', id: { $route: 'id' }, routes: { list: 'core.app.records', detail: 'core.app.record' } },
        '1.2.0',
      ),
    ]),
  'GET /api/ui-views/tenant.page/render': () =>
    render('tenant.page', [
      node('record', 'kn.record-detail', { collection: 'events', id: { $route: 'id' } }, '1.2.0', {
        body: [node('main', 'kn.record-section', { title: 'Arranged' }, '1.0.0', { children: [] })],
      }),
    ]),
};

const VIEW_ROUTE_PAGE = slot({
  name: 'tenant.detail',
  slot: 'detail.page',
  target: { kind: 'view', ref: 'tenant.page' },
});

describe('a record route', () => {
  it('renders nothing unless the route asks', async () => {
    const rows = SEED_ROUTES.map((row) => {
      const target = row.target as { params?: Record<string, unknown> };
      return row.name === 'core.app.record'
        ? { ...row, target: { ...target, params: { ...target.params, slots: false } } }
        : row;
    });
    renderShell(RECORD, {
      api: API,
      rows,
      slotAssignments: [
        slot({ name: 'tenant.tab', slot: 'detail.tab', title: 'Extra', target: { kind: 'view', ref: 'tenant.v' } }),
      ],
    });
    await screen.findByTestId('field-values');
    expect(screen.queryByRole('tab')).not.toBeInTheDocument();
  });

  it('renders only rows of its area and collection', async () => {
    renderShell(RECORD, {
      api: API,
      slotAssignments: [
        slot({ name: 'tenant.setup', slot: 'detail.rail', area: 'setup', target: action('Setup only') }),
        slot({ name: 'tenant.other', slot: 'detail.rail', collection: 'others', target: action('Other collection') }),
      ],
    });
    await screen.findByTestId('field-values');
    expect(screen.queryByRole('link', { name: 'Setup only' })).not.toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'Other collection' })).not.toBeInTheDocument();
  });

  it('adds actions, tabs and rail items, with the tab in the URL', async () => {
    const { router, user } = renderShell(RECORD, {
      api: API,
      slotAssignments: [
        slot({
          name: 'tenant.first',
          slot: 'detail.actions',
          target: action('First', { params: { id: { $route: 'id' } } }),
        }),
        slot({ name: 'tenant.second', slot: 'detail.actions', target: action('Second') }),
        slot({ name: 'tenant.ghost', slot: 'detail.actions', target: { kind: 'component', ref: 'kn.ghost' } }),
        slot({ name: 'tenant.tab', slot: 'detail.tab', title: 'Extra', target: action('In the tab') }),
        slot({ name: 'tenant.rail', slot: 'detail.rail', target: action('On the rail') }),
      ],
    });
    await screen.findByTestId('field-values');
    expect(within(screen.getByTestId('record-rail')).getByRole('link', { name: 'On the rail' })).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: 'Extra' }));
    expect(await screen.findByRole('link', { name: 'In the tab' })).toBeInTheDocument();
    await waitFor(() => expect(router.state.location.search).toBe('?tab=tenant.tab'));
    await user.click(screen.getByRole('button', { name: /more actions/i }));
    const items = await screen.findAllByRole('menuitem');
    expect(items.map((item) => item.textContent).slice(-3)).toEqual([
      'First',
      'Second',
      "This item names the component 'kn.ghost', which this version does not have.",
    ]);
    expect(items.at(-1)).toHaveAttribute('aria-disabled', 'true');
  });

  it('opens the tab a deep link names', async () => {
    renderShell(`${RECORD}?tab=tenant.tab`, {
      api: API,
      slotAssignments: [slot({ name: 'tenant.tab', slot: 'detail.tab', title: 'Extra', target: action('In the tab') })],
    });
    expect(await screen.findByRole('link', { name: 'In the tab' })).toBeInTheDocument();
  });

  it('puts toolbar items in the list and form sections after the fields', async () => {
    const rows = [
      slot({ name: 'tenant.tool', slot: 'list.toolbar', target: action('From the slot') }),
      slot({ name: 'tenant.more', slot: 'form.section', target: action('Below the fields') }),
    ];
    const listPage = renderShell('/app/o/events', { api: API, slotAssignments: rows });
    expect(await screen.findByRole('link', { name: 'From the slot' })).toBeInTheDocument();
    listPage.unmount();
    renderShell(`${RECORD}/edit`, { api: API, slotAssignments: rows });
    expect(await screen.findByRole('link', { name: 'Below the fields' })).toBeInTheDocument();
  });

  it('renders the assigned detail.page view with the route names from the host', async () => {
    const { wrap, ack } = realtime();
    const fieldTypes = vi.fn(FIELD_TYPES);
    const { requests } = renderShell(RECORD, {
      wrap,
      api: {
        ...API,
        'GET /api/field-types': fieldTypes,
        'GET /api/ui-views/tenant.page/render': () =>
          render('tenant.page', [
            node('record', 'kn.record-detail', { collection: 'events', id: { $route: 'id' } }, '1.2.0', {
              body: [
                node('main', 'kn.record-section', { title: 'Arranged' }, '1.0.0', {
                  children: [node('kind', 'kn.record-field', { field: 'kind', label: 'What' }, '1.0.0')],
                }),
              ],
            }),
          ]),
      },
      slotAssignments: [
        slot({ name: 'tenant.detail', slot: 'detail.page', target: { kind: 'view', ref: 'tenant.page' } }),
      ],
    });
    await ack();
    expect(await screen.findByRole('heading', { name: 'Arranged' })).toBeInTheDocument();
    expect(await screen.findByRole('button', { name: /edit what/i })).toBeInTheDocument();
    // A view's blocks read through the core (spec p2/46): the page around it reads nothing the
    // core reads, so each resource is read once.
    const reads = (path: string) => requests.filter((request) => request.method === 'GET' && request.path === path);
    expect(fieldTypes).toHaveBeenCalledTimes(1);
    expect(reads('/api/events/e1')).toHaveLength(1);
    expect(reads('/api/collection-definitions/events')).toHaveLength(1);
    expect(screen.getByTestId('edit-button')).toHaveAttribute('href', expect.stringContaining('/app/o/events/e1/edit'));
    expect(screen.queryByTestId('field-values')).not.toBeInTheDocument();
  });

  it('renders the assigned form.page view on the new route, with no id', async () => {
    const { wrap, ack } = realtime();
    renderShell('/app/o/events/new', {
      wrap,
      api: {
        ...API,
        'GET /api/ui-views/tenant.form/render': () =>
          render('tenant.form', [
            node('form', 'kn.record-form', { collection: 'events', id: { $route: 'id' } }, '1.2.0', {
              sections: [
                node('fill', 'kn.record-section', { title: 'Fill in' }, '1.0.0', {
                  children: [node('kind', 'kn.record-control', { field: 'kind' }, '1.0.0')],
                }),
              ],
            }),
          ]),
      },
      slotAssignments: [slot({ name: 'tenant.form', slot: 'form.page', target: { kind: 'view', ref: 'tenant.form' } })],
    });
    await ack();
    expect(await screen.findByRole('heading', { name: 'Fill in' })).toBeInTheDocument();
    expect(screen.getByLabelText('Kind')).toBeInTheDocument();
  });

  it('gives a view route that asks its slots: the page slot replaces the view (R19)', async () => {
    const { sockets, create } = fakeSockets();
    const acked = new Set<string>();
    const opened = new Set<unknown>();
    // The view's close can empty the socket, so the slot's view may watch on a fresh one: open each.
    const ackAll = (): void => {
      for (const socket of sockets) {
        if (!opened.has(socket)) {
          opened.add(socket);
          act(() => socket.serverOpen());
        }
        const frames = socket.sent as { type: string; subscriptionId: string }[];
        for (const frame of frames.filter((item) => item.type === 'view.subscribe')) {
          if (!acked.has(frame.subscriptionId)) {
            acked.add(frame.subscriptionId);
            act(() =>
              socket.serverSend({
                type: 'view.subscribed',
                subscriptionId: frame.subscriptionId,
                watchGeneration: LEASE,
                sequence: '1',
              }),
            );
          }
        }
      }
    };
    renderShell('/arranged/e1', {
      rows: [...SEED_ROUTES, viewRoute(true)],
      wrap: (children) => (
        <RealtimeProvider
          slug={SLUG}
          url="wss://example.test/ws"
          enabled
          token={TOKEN}
          tokenChanges={NO_TOKEN_FEED}
          createSocket={create}
        >
          {children}
        </RealtimeProvider>
      ),
      api: VIEW_ROUTE_API,
      slotAssignments: [VIEW_ROUTE_PAGE],
    });
    await waitFor(() => expect(sockets).toHaveLength(1));
    await waitFor(() => {
      ackAll();
      expect(document.querySelector('main')?.textContent ?? '').toContain('Arranged');
    });
  });

  it('leaves a view route that does not ask as it is', async () => {
    const { wrap, ack } = realtime();
    renderShell('/arranged/e1', {
      rows: [...SEED_ROUTES, viewRoute(false)],
      wrap,
      api: VIEW_ROUTE_API,
      slotAssignments: [VIEW_ROUTE_PAGE],
    });
    await ack();
    expect(await screen.findByTestId('field-values')).toBeInTheDocument();
    expect(screen.queryByRole('heading', { name: 'Arranged' })).not.toBeInTheDocument();
  });

  it('falls back to the default page when the view answers VIEW_NOT_FOUND', async () => {
    const { wrap, ack } = realtime();
    renderShell(RECORD, {
      wrap,
      api: { ...API, 'GET /api/ui-views/tenant.page/render': () => apiError(404, 'VIEW_NOT_FOUND') },
      slotAssignments: [
        slot({ name: 'tenant.detail', slot: 'detail.page', target: { kind: 'view', ref: 'tenant.page' } }),
      ],
    });
    await ack();
    expect(await screen.findByTestId('field-values')).toBeInTheDocument();
    expect(screen.queryByTestId('view-not-found')).not.toBeInTheDocument();
  });

  it('loads no bundle on a member walk through assigned pages', async () => {
    const load = vi.fn(() => Promise.reject(new Error('no bundle')));
    renderShell(RECORD, {
      api: API,
      bundles: { kindOf: () => undefined, load },
      slotAssignments: [
        slot({ name: 'tenant.rail', slot: 'detail.rail', target: action('On the rail') }),
        slot({ name: 'tenant.ghost', slot: 'detail.rail', target: { kind: 'component', ref: 'core.setup-hub' } }),
      ],
    });
    expect(await screen.findByTestId('slot-unknown')).toBeInTheDocument();
    expect(load).not.toHaveBeenCalled();
  });
});

describe('the chrome', () => {
  const rows = [
    slot({ name: 'tenant.head', slot: 'shell.header', collection: null, target: action('In the header') }),
    slot({ name: 'tenant.over', slot: 'shell.overlay', collection: null, target: action('Over the page') }),
    slot({
      name: 'tenant.setup',
      slot: 'shell.header',
      area: 'setup',
      collection: null,
      target: action('Setup header'),
    }),
  ];

  it('renders app rows in the header before the user menu, and the overlay after main', async () => {
    renderShell('/app/home', { api: API, slotAssignments: rows });
    const link = await screen.findByRole('link', { name: 'In the header' });
    const header = link.closest('header') as HTMLElement;
    expect(header).toBeInTheDocument();
    const menu = within(header).getAllByRole('button').at(-1) as HTMLElement;
    expect(link.compareDocumentPosition(menu) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const overlay = screen.getByRole('link', { name: 'Over the page' });
    expect(screen.getByRole('main').compareDocumentPosition(overlay) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByRole('link', { name: 'Setup header' })).not.toBeInTheDocument();
  });

  it('shows the placeholder for an unknown component', async () => {
    renderShell('/app/home', {
      api: API,
      slotAssignments: [
        slot({
          name: 'tenant.head',
          slot: 'shell.header',
          collection: null,
          target: { kind: 'component', ref: 'kn.ghost' },
        }),
      ],
    });
    expect(await screen.findByTestId('slot-unknown')).toHaveTextContent('kn.ghost');
  });
});

describe('a slot item', () => {
  it('slot_item_error_stays_local', async () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => {});
    renderShell('/x', {
      api: API,
      rows: [
        {
          ...SEED_ROUTES[0],
          name: 'x.page',
          path: '/x',
          target: { kind: 'component', ref: 'x.page', params: {} },
        } as (typeof SEED_ROUTES)[number],
      ],
      registry: { 'x.page': () => Promise.resolve(PageWithBrokenItem) },
    });
    expect(await screen.findByTestId('slot-failed')).toBeInTheDocument();
    expect(screen.getByText('The page stands')).toBeInTheDocument();
    quiet.mockRestore();
  });

  it('holds every table key to a catalog entry with the placement slot', () => {
    const records = components.records as readonly { readonly key: string; readonly placements: readonly string[] }[];
    for (const key of Object.keys(SLOT_COMPONENTS)) {
      expect(records.find((entry) => entry.key === key)?.placements).toContain('slot');
    }
  });
});
