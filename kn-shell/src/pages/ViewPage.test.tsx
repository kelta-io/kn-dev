import { useBlocks } from '@kn/blocks';
import { useNodeDraft } from '@kn/blocks/view-runtime';
import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { beforeAll, describe, expect, it } from 'vitest';
import type { UiRouteRow } from '../boot/loads.ts';
import { RealtimeProvider } from '../realtime/provider.tsx';
import { SLUG } from '../testing/fakes.ts';
import { fakeSockets } from '../testing/realtime.ts';
import {
  type ApiHandler,
  apiError,
  jsonApi,
  list,
  renderShell,
  renderWithShell,
  SEED_ROUTES,
} from '../testing/shell.tsx';
import { CoreRuntimeProvider } from '../views/CoreRuntimeProvider.tsx';
import { DefaultRecordView, SlotView } from './ViewPage.tsx';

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

const component = (id: string, type: string, props: object = {}) => ({
  kind: 'component',
  id,
  type,
  componentVersion: '1.0.0',
  props,
  slots: {},
  events: {},
});

function render(name: string, area: 'app' | 'setup', nodes: readonly unknown[], hash = 'a'): Response {
  return jsonApi(200, {
    data: {
      type: 'view-renders',
      id: name,
      attributes: {
        contractVersion: 1,
        viewVersion: 1,
        area,
        contentHash: hash.repeat(64),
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

const HEADING = [component('heading', 'kn.page-header', { title: 'Sample view' })];
const SCHEMA_API: Readonly<Record<string, ApiHandler>> = {
  'GET /api/field-types': () => list([], '/api/field-types'),
  'GET /api/collection-definitions/events': () =>
    jsonApi(200, {
      data: {
        type: 'collection-definitions',
        id: 'events',
        attributes: {
          name: 'events',
          displayName: 'Events',
          displayField: 'kind',
          fields: [{ name: 'kind', type: 'STRING' }],
        },
        links: { self: `/${SLUG}/api/collection-definitions/events` },
      },
    }),
};

function row(over: Partial<UiRouteRow> & Pick<UiRouteRow, 'name' | 'path' | 'target'>): UiRouteRow {
  return {
    id: over.name,
    area: 'app',
    chrome: 'app',
    title: over.name,
    description: null,
    icon: null,
    permissions: [],
    setupCategory: null,
    enabled: true,
    sortOrder: 0,
    ...over,
  };
}

const setupRow = row({
  name: 'core.setup.sample',
  path: '/setup/sample/:id',
  area: 'setup',
  target: { kind: 'view', ref: 'core.sample', params: { mode: 'edit' } },
});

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
  return { sockets, wrap };
}

const LEASE = '00000000-0000-7000-8000-00000000000a';

function subscribedId(socket: { sent: unknown[] }): string {
  const frames = socket.sent as { type: string; subscriptionId: string }[];
  return frames.filter((frame) => frame.type === 'view.subscribe').at(-1)?.subscriptionId ?? '';
}

// The page is a lazy chunk: load it once, so the first test's waits measure the gate, not the import.
beforeAll(async () => {
  await import('./ViewPage.tsx');
});

describe('shell.view routes', () => {
  it('view_target_route_permission_intersection', async () => {
    const guarded = row({
      name: 'core.guarded',
      path: '/guarded',
      permissions: ['MANAGE_SAMPLES'],
      target: { kind: 'view', ref: 'core.sample' },
    });
    const refused = renderShell('/guarded', {
      rows: [...SEED_ROUTES, guarded],
      system: {},
      api: { 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'app', HEADING) },
    });
    expect(await screen.findByTestId('not-found-page')).toBeInTheDocument();
    expect(refused.requests.filter((request) => request.path.includes('ui-views'))).toHaveLength(0);
    refused.unmount();

    // The route lets the caller in; the view refuses: the same not-found, on the view's own read.
    const { sockets, wrap } = realtime();
    const denied = renderShell('/guarded', {
      rows: [...SEED_ROUTES, guarded],
      system: { MANAGE_SAMPLES: true },
      wrap,
      api: { 'GET /api/ui-views/core.sample/render': () => apiError(404, 'VIEW_NOT_FOUND') },
    });
    await waitFor(() => expect(sockets).toHaveLength(1));
    const socket = sockets[0];
    act(() => socket?.serverOpen());
    await waitFor(() => expect(subscribedId(socket ?? { sent: [] })).not.toBe(''));
    act(() =>
      socket?.serverSend({
        type: 'view.subscribed',
        subscriptionId: subscribedId(socket),
        watchGeneration: LEASE,
        sequence: '1',
      }),
    );
    expect(await screen.findByTestId('view-not-found')).toBeInTheDocument();
    expect(screen.queryByText('Sample view')).not.toBeInTheDocument();
    expect(denied.requests.filter((request) => request.path.includes('ui-views'))).toHaveLength(1);
  });

  it('the generic route binds the name, and paints only after the ack', async () => {
    const { sockets, wrap } = realtime();
    const { requests } = renderShell('/app/views/core.sample', {
      wrap,
      api: { 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'app', HEADING) },
    });
    // The runtime's loading, then the root's pending: each is `view-loading`, so read the current one.
    await waitFor(() => expect(screen.getByTestId('view-loading')).toBeInTheDocument());
    await waitFor(() => expect(sockets).toHaveLength(1));
    const socket = sockets[0];
    act(() => socket?.serverOpen());
    await waitFor(() => expect(subscribedId(socket ?? { sent: [] })).not.toBe(''));
    expect(requests.filter((request) => request.path.includes('ui-views'))).toHaveLength(0);
    act(() =>
      socket?.serverSend({
        type: 'view.subscribed',
        subscriptionId: subscribedId(socket),
        watchGeneration: LEASE,
        sequence: '1',
      }),
    );
    expect(await screen.findByRole('heading', { name: 'Sample view' })).toBeInTheDocument();
  });

  it('a view target passes its literal params and path params to $route', async () => {
    const nodes = [
      { kind: 'text', id: 'mode', value: { $route: 'mode' } },
      { kind: 'text', id: 'id', value: { $route: 'id' } },
    ];
    renderShell('/setup/sample/r7', {
      rows: [...SEED_ROUTES, setupRow],
      api: { 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'setup', nodes) },
    });
    expect(await screen.findByTestId('view-node-mode')).toHaveTextContent('edit');
    expect(screen.getByTestId('view-node-id')).toHaveTextContent('r7');
  });
});

// Kn-dev spec p2/46 R51, p2/34 R5a: the host's `focus` effect, on the real core.
describe('a refused save', () => {
  it('a refused save moves focus to its field', async () => {
    const field = (name: string) => component(`c-${name}`, 'kn.record-control', { field: name });
    const section = (id: string, props: object, children: readonly unknown[]) => ({
      ...component(id, 'kn.record-section', { title: id, ...props }),
      slots: { children },
    });
    const form = {
      ...component('form', 'kn.record-form', { collection: 'events' }),
      slots: {
        sections: [section('Main', {}, [field('kind')]), section('More', { collapsed: true }, [field('place')])],
      },
    };
    const fields = [
      { name: 'kind', type: 'STRING' },
      { name: 'place', type: 'STRING' },
    ];
    renderShell('/setup/sample/r7', {
      rows: [...SEED_ROUTES, setupRow],
      api: {
        'GET /api/field-types': () => list([], '/api/field-types'),
        'GET /api/collection-definitions/events': () =>
          jsonApi(200, {
            data: {
              type: 'collection-definitions',
              id: 'events',
              attributes: { name: 'events', displayName: 'Events', displayField: 'kind', fields },
              links: { self: `/${SLUG}/api/collection-definitions/events` },
            },
          }),
        'GET /api/ui-views/core.sample/render': () => render('core.sample', 'setup', [form]),
        'POST /api/events': () => apiError(422, 'VALIDATION_RULE', 'was refused', '/data/attributes/place'),
      },
    });
    const user = userEvent.setup();
    await user.type(await screen.findByTestId('field-kind'), 'Talk');
    expect(screen.getByTestId('field-place')).not.toBeVisible();
    await user.click(screen.getByTestId('save-button'));
    await waitFor(() => expect(screen.getByTestId('field-place')).toHaveFocus());
    expect(screen.getByTestId('field-place')).toBeVisible();
    expect(screen.getByTestId('field-place')).toHaveAccessibleDescription(/was refused/);
  });
});

describe('the default page frame (kn-dev spec p8/35 R7)', () => {
  const api = { 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'app', HEADING) };
  /** Opens the socket and answers the view's lease, so the app view paints. */
  async function admit(sockets: ReturnType<typeof realtime>['sockets']): Promise<void> {
    await waitFor(() => expect(sockets).toHaveLength(1));
    const socket = sockets[0];
    act(() => socket?.serverOpen());
    await waitFor(() => expect(subscribedId(socket ?? { sent: [] })).not.toBe(''));
    act(() =>
      socket?.serverSend({
        type: 'view.subscribed',
        subscriptionId: subscribedId(socket),
        watchGeneration: LEASE,
        sequence: '1',
      }),
    );
  }
  const heading = () => screen.findByRole('heading', { name: 'Sample view' });
  /** The view under a core that has the test's socket. */
  const inRuntime = (feed: ReturnType<typeof realtime>, view: ReactNode): ReactNode =>
    feed.wrap(<CoreRuntimeProvider>{view}</CoreRuntimeProvider>);

  it('a view route frames content without a kn.page', async () => {
    const { sockets, wrap } = realtime();
    renderShell('/app/views/core.sample', { wrap, api });
    await admit(sockets);
    expect((await heading()).closest('.kn-page')).not.toBeNull();
  });

  it('a slot view has no frame, and one that stands in for the page has', async () => {
    const part = realtime();
    const slot = renderWithShell(inRuntime(part, <SlotView name="core.sample" area="app" />), { api });
    await admit(part.sockets);
    expect((await heading()).closest('.kn-page')).toBeNull();
    slot.unmount();

    const whole = realtime();
    renderWithShell(inRuntime(whole, <SlotView name="core.sample" area="app" page />), { api });
    await admit(whole.sockets);
    expect((await heading()).closest('.kn-page')).not.toBeNull();
  });

  it('a setup view leaves the margins to the setup chrome', async () => {
    renderShell('/setup/sample/r7', {
      rows: [...SEED_ROUTES, setupRow],
      api: { 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'setup', HEADING) },
    });
    expect((await heading()).closest('.kn-page')).toBeNull();
  });
});

function SampleBlock(): ReactNode {
  return <p data-testid="sample-block">From the bundle</p>;
}

/** A setup block that keeps what is typed in the host's draft port. */
function DraftBlock({ nodeId }: { readonly nodeId: string }): ReactNode {
  const { draft, onDraft } = useNodeDraft(nodeId);
  const [value, setValue] = useState(typeof draft?.text === 'string' ? draft.text : '');
  return (
    <input
      data-testid="draft-input"
      aria-label="Draft"
      value={value}
      onChange={(event) => {
        setValue(event.target.value);
        onDraft?.({ text: event.target.value });
      }}
    />
  );
}

function NoDialog(): ReactNode {
  return null;
}

/** Lists the record actions the blocks provider holds for the keys its `actions` prop names. */
function ActionsBlock({ props }: { readonly props: Readonly<Record<string, unknown>> }): ReactNode {
  const { recordActions } = useBlocks();
  const names = (props.actions as readonly string[]).filter((key) => recordActions[key] !== undefined);
  return <p data-testid="actions-block">{names.join(' ')}</p>;
}

describe('setup blocks', () => {
  // The core admits a node against the catalog's contracts, so each mock block borrows a real
  // setup key; its code is the test's, loaded through the bundle loader.
  const block = {
    key: 'kn.config-dictionary',
    version: '1.0.0',
    bundle: 'setup' as const,
    props: { type: 'object', properties: {}, additionalProperties: false },
    slots: [],
    events: [],
    messages: { 'sample.block': 'From the bundle' },
    Component: SampleBlock,
  };
  const BLOCK_NODES = [component('block', 'kn.config-dictionary')];
  const answers = {
    ...SCHEMA_API,
    'GET /api/ui-views/core.sample/render': () => render('core.sample', 'setup', BLOCK_NODES),
  };

  function bundles(load: (key: string) => Promise<unknown>) {
    const loads: string[] = [];
    return {
      loads,
      keys: {
        kindOf: (key: string) => (key === block.key ? ('block' as const) : undefined),
        load: (key: string) => {
          loads.push(key);
          return load(key);
        },
      },
    };
  }

  it('a setup view loads the blocks its tree names', async () => {
    const { keys, loads } = bundles(() => Promise.resolve(block));
    renderShell('/setup/sample/one', { rows: [...SEED_ROUTES, setupRow], api: answers, bundles: keys });
    expect(await screen.findByTestId('sample-block')).toBeInTheDocument();
    expect(loads).toEqual([block.key]);
  });

  it('a block in an app row loads nothing', async () => {
    const appRow = row({ name: 'core.plain', path: '/plain', target: { kind: 'view', ref: 'core.sample' } });
    const { keys, loads } = bundles(() => Promise.resolve(block));
    const { sockets, wrap } = realtime();
    renderShell('/plain', {
      rows: [...SEED_ROUTES, appRow],
      bundles: keys,
      wrap,
      api: { ...SCHEMA_API, 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'app', BLOCK_NODES) },
    });
    await waitFor(() => expect(sockets).toHaveLength(1));
    const socket = sockets[0];
    act(() => socket?.serverOpen());
    await waitFor(() => expect(subscribedId(socket ?? { sent: [] })).not.toBe(''));
    act(() =>
      socket?.serverSend({
        type: 'view.subscribed',
        subscriptionId: subscribedId(socket),
        watchGeneration: LEASE,
        sequence: '1',
      }),
    );
    expect(await screen.findByTestId('view-runtime')).toBeInTheDocument();
    expect(screen.queryByTestId('sample-block')).not.toBeInTheDocument();
    expect(loads).toEqual([]);
  });

  it('a setup view loads the record actions its props name, for the blocks provider', async () => {
    const actionsBlock = {
      ...block,
      key: 'kn.config-editor',
      props: {
        type: 'object',
        properties: { actions: { type: 'array', items: { type: 'string' } } },
        additionalProperties: false,
      },
      Component: ActionsBlock,
    };
    const action = {
      key: 'core.users.invite',
      labelKey: 'core.sample.invite',
      Dialog: NoDialog,
      messages: { 'core.sample.invite': 'Invite' },
    };
    const loads: string[] = [];
    const keys = {
      kindOf: (key: string) =>
        key === actionsBlock.key ? ('block' as const) : key.startsWith('core.users.') ? ('action' as const) : undefined,
      load: (key: string) => {
        loads.push(key);
        return Promise.resolve(key === actionsBlock.key ? actionsBlock : action);
      },
    };
    const nodes = [
      {
        ...component('block', 'kn.config-editor', {
          configType: 'users',
          listRoute: 'x.all',
          recordRoute: 'x.one',
          actions: ['core.users.invite', 'core.users.unknown', 'nope'],
        }),
        componentVersion: '1.2.0',
      },
    ];
    renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      bundles: keys,
      api: { ...SCHEMA_API, 'GET /api/ui-views/core.sample/render': () => render('core.sample', 'setup', nodes) },
    });
    expect(await screen.findByTestId('actions-block')).toHaveTextContent('core.users.invite core.users.unknown');
    expect([...loads].sort()).toEqual(['core.users.invite', 'core.users.unknown', 'kn.config-editor']);
  });

  it('a block that fails to load offers a retry, which loads it', async () => {
    let fail = true;
    const { keys } = bundles(() => (fail ? Promise.reject(new Error('gone')) : Promise.resolve(block)));
    const { user } = renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      api: answers,
      bundles: keys,
    });
    const retry = await screen.findByRole('button', { name: 'Retry' });
    fail = false;
    await user.click(retry);
    expect(await screen.findByTestId('sample-block')).toBeInTheDocument();
  });
});

describe('setup drafts', () => {
  // A setup block keeps its draft through the host's draft port (`useNodeDraft`); the core keeps
  // none, and a core-held form's values end with its session (spec p2/46 → What PR 3 recorded).
  const draftBlock = {
    key: 'kn.config-dictionary',
    version: '1.0.0',
    bundle: 'setup' as const,
    props: { type: 'object', properties: {}, additionalProperties: false },
    slots: [],
    events: [],
    Component: DraftBlock,
  };
  const DRAFT_NODES = [component('block', 'kn.config-dictionary')];
  const draftBundles = {
    kindOf: (key: string) => (key === draftBlock.key ? ('block' as const) : undefined),
    load: () => Promise.resolve(draftBlock),
  };
  const drawn = () => render('core.sample', 'setup', DRAFT_NODES);

  /** A setup route whose render the test swaps; `recheck` keeps the tick short. */
  function setup(answer: () => Response | Promise<Response>, over: Parameters<typeof renderShell>[1] = {}) {
    return renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      settings: { 'ui.manifest.recheck-seconds': 0.02 },
      bundles: draftBundles,
      api: { ...SCHEMA_API, 'GET /api/ui-views/core.sample/render': answer },
      ...over,
    });
  }

  it('draft_survives_a_close', async () => {
    let answer: () => Response = drawn;
    const { user } = setup(() => answer());
    await user.type(await screen.findByTestId('draft-input'), 'typed');

    // A failed tick closes the gate, and no tree stays behind it (a 503 would keep it, p2/41 D10).
    answer = () => apiError(500, 'INTERNAL_ERROR');
    expect(await screen.findByTestId('view-error')).toBeInTheDocument();
    expect(screen.queryByTestId('draft-input')).not.toBeInTheDocument();

    answer = drawn;
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(screen.getByTestId('draft-input')).toHaveValue('typed'));
  });

  it('draft_dropped_on_principal_change', async () => {
    let answer: () => Response = drawn;
    const harness = setup(() => answer());
    await harness.user.type(await screen.findByTestId('draft-input'), 'typed');
    answer = () => apiError(500, 'INTERNAL_ERROR');
    expect(await screen.findByTestId('view-error')).toBeInTheDocument();
    answer = drawn;

    // Another principal in the same tree: a new host, with nothing of the old one's.
    const next = { ...harness.shell, principal: { ...harness.shell.principal, userId: 'another' } };
    Object.assign(harness.shell, next);
    act(() => harness.rerender(harness.tree()));
    expect(await screen.findByTestId('draft-input')).toHaveValue('');
  });

  it('draft_keyed_by_route_params', async () => {
    const { router, user } = setup(drawn);
    await user.type(await screen.findByTestId('draft-input'), 'typed');
    await act(() => router.navigate('/setup/sample/two'));
    await waitFor(() => expect(screen.getByTestId('draft-input')).toHaveValue(''));
    await act(() => router.navigate('/setup/sample/one'));
    await waitFor(() => expect(screen.getByTestId('draft-input')).toHaveValue(''));
  });
});

describe('safe mode and the safe-mode link (kn-dev spec p2/41)', () => {
  it('a broken setup view shows view-error with the safe-mode link for an eligible caller', async () => {
    renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      safeModeAvailable: true,
      api: { 'GET /api/ui-views/core.sample/render': () => apiError(503, 'VIEW_UNAVAILABLE') },
    });
    expect(await screen.findByTestId('view-error')).toBeInTheDocument();
    expect(screen.getByTestId('open-safe-mode')).toBeInTheDocument();
  });

  it('no link for a caller the manifest does not call eligible, nor inside safe mode', async () => {
    renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      api: { 'GET /api/ui-views/core.sample/render': () => apiError(503, 'VIEW_UNAVAILABLE') },
    });
    expect(await screen.findByTestId('view-error')).toBeInTheDocument();
    expect(screen.queryByTestId('open-safe-mode')).not.toBeInTheDocument();
  });

  it('safe mode reads the package view, with no watch, and paints it', async () => {
    const { sockets, wrap } = realtime();
    const { requests } = renderShell('/setup/sample/one', {
      rows: [...SEED_ROUTES, setupRow],
      safeMode: true,
      safeModeAvailable: true,
      wrap,
      api: { 'GET /api/ui/safe/views/core.sample': () => render('core.sample', 'setup', HEADING) },
    });
    expect(await screen.findByRole('heading', { name: 'Sample view' })).toBeInTheDocument();
    expect(requests.map((request) => request.path)).not.toContain('/api/ui-views/core.sample/render');
    expect(
      sockets.flatMap((socket) => socket.sent as { type: string }[]).filter((f) => f.type === 'view.subscribe'),
    ).toEqual([]);
    expect(screen.queryByTestId('open-safe-mode')).not.toBeInTheDocument();
  });
});

describe('the default record page (kn-dev spec ops/ui-ledger R23)', () => {
  const STANDALONE = <p data-testid="standalone-page">standalone</p>;
  const RECORD_API: Readonly<Record<string, ApiHandler>> = {
    ...SCHEMA_API,
    'GET /api/events/e1': () =>
      jsonApi(200, {
        data: { type: 'events', id: 'e1', attributes: { kind: 'one' }, links: { self: `/${SLUG}/api/events/e1` } },
      }),
  };
  const definitionReads = (requests: readonly { method: string; path: string }[]) =>
    requests.filter((request) => request.method === 'GET' && request.path === '/api/collection-definitions/events');

  it("opens the core's recordPage target: the core's page, its definition read once", async () => {
    const { requests } = renderWithShell(<DefaultRecordView collection="events" id="e1" fallback={STANDALONE} />, {
      api: RECORD_API,
    });
    // The rail's collapsed activity is the core's default page.
    expect(await screen.findByTestId('view-node-activity')).toBeInTheDocument();
    expect(await screen.findByTestId('field-values')).toBeInTheDocument();
    expect(definitionReads(requests)).toHaveLength(1);
    expect(screen.queryByTestId('standalone-page')).not.toBeInTheDocument();
  });

  it.each([
    [404, 'NOT_FOUND'],
    [500, 'INTERNAL'],
  ])('a definition read answered %i shows the standalone page', async (status, code) => {
    renderWithShell(<DefaultRecordView collection="events" id="e1" fallback={STANDALONE} />, {
      api: { ...RECORD_API, 'GET /api/collection-definitions/events': () => apiError(status, code) },
    });
    expect(await screen.findByTestId('standalone-page')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-record')).not.toBeInTheDocument();
  });
});
