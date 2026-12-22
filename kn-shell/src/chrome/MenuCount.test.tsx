// Menu link count badges (kn-dev spec p3/12 C10).
import type { UiMenuItems } from '@kn/sdk';
import { createApiClient } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { act, screen, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { RecordChanged } from '../realtime/client.ts';
import { RealtimeRegistryProvider, Registry } from '../realtime/provider.tsx';
import { ORIGIN, SLUG } from '../testing/fakes.ts';
import {
  type ApiHandler,
  type ApiRequest,
  apiError,
  jsonApi,
  list,
  renderShell,
  renderWithShell,
  USER_ID,
} from '../testing/shell.tsx';
import { countQuery, countTotal, MenuCount, MenuCountSlots, menuCountOf } from './MenuCount.tsx';

const INTERVAL = 5000;

const row = (name: string, items: UiMenuItems) => ({
  id: name,
  name,
  displayName: name,
  region: 'app',
  sortOrder: 0,
  items,
});

/** A link whose `count` is `collection`'s rows assigned to the signed-in user. */
const counted = (key: string, collection: string) =>
  ({
    key,
    label: key,
    route: 'core.app.home',
    count: { collection, filters: [{ field: 'assignee', op: 'eq', value: { $user: 'id' } }] },
  }) as UiMenuItems[number];

const aggregate = (count: number) => () =>
  jsonApi(200, {
    data: { type: 'aggregates', id: 'tasks', attributes: { groups: count === 0 ? [] : [{ count }] } },
  });

const reads = (requests: readonly ApiRequest[], collection: string) =>
  requests.filter((request) => request.path === `/api/${collection}/_aggregate`);

let visibility: DocumentVisibilityState = 'visible';

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
  visibility = 'visible';
});

async function openMenu(
  items: UiMenuItems,
  api: Readonly<Record<string, ApiHandler>>,
  settings: Readonly<Record<string, unknown>> = {},
  open = true,
) {
  Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => visibility });
  const registry = new Registry();
  const shell = renderShell('/app/home', {
    api: { 'GET /api/collections': () => list([]), ...api },
    menus: [row('default', items)],
    settings: { 'ui.realtime.min-refetch-ms': INTERVAL, ...settings },
    wrap: (children: ReactNode) => (
      <RealtimeRegistryProvider registry={registry} watch={false}>
        {children}
      </RealtimeRegistryProvider>
    ),
  });
  const views = await screen.findByTestId('nav-views');
  if (open) {
    await shell.user.click(views);
  }
  const frame = (collection: string, changeType: RecordChanged['changeType'] = 'CREATED') =>
    act(() =>
      registry.dispatch(collection, {
        kind: 'changed',
        changes: [
          { type: 'record.changed', collection, changeType, recordId: 'x', timestamp: '2026-11-09T10:15:30.123Z' },
        ],
      }),
    );
  const stale = (collection: string) => act(() => registry.dispatch(collection, { kind: 'stale' }));
  return { shell, frame, stale };
}

const elapse = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

describe('menu counts (kn-dev spec p3/12 C10)', () => {
  it('shows the count, 99+, nothing at 0', async () => {
    const { shell } = await openMenu(
      [counted('tasks', 'tasks'), counted('cases', 'cases'), counted('leads', 'leads')],
      {
        'GET /api/tasks/_aggregate': aggregate(7),
        'GET /api/cases/_aggregate': aggregate(250),
        'GET /api/leads/_aggregate': aggregate(0),
      },
    );
    expect(await screen.findByTestId('nav-count-tasks')).toHaveTextContent('7');
    expect(await screen.findByTestId('nav-count-cases')).toHaveTextContent('99+');
    await waitFor(() => expect(reads(shell.requests, 'leads')).toHaveLength(1));
    expect(screen.queryByTestId('nav-count-leads')).not.toBeInTheDocument();
    // `{"$user": "id"}` is the signed-in user's id.
    expect([...(reads(shell.requests, 'tasks')[0]?.query ?? [])]).toEqual([['filter[assignee][eq]', USER_ID]]);
  });

  it('hides on 403 and 404; a 401 goes to the session', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const { shell } = await openMenu([counted('a', 'secret'), counted('b', 'gone'), counted('c', 'broken')], {
      'GET /api/secret/_aggregate': () => apiError(403, 'FORBIDDEN'),
      'GET /api/gone/_aggregate': () => apiError(404, 'NOT_FOUND'),
      'GET /api/broken/_aggregate': () => apiError(500, 'INTERNAL'),
    });
    await waitFor(() => expect(reads(shell.requests, 'broken')).toHaveLength(1));
    await waitFor(() => expect(warn).toHaveBeenCalledTimes(1));
    expect(warn.mock.calls[0]?.[0]).toContain('broken');
    expect(reads(shell.requests, 'secret')).toHaveLength(1);
    expect(reads(shell.requests, 'gone')).toHaveLength(1);
    expect(screen.queryByTestId('nav-count-a')).not.toBeInTheDocument();
    expect(screen.queryByTestId('nav-count-b')).not.toBeInTheDocument();
    expect(screen.queryByTestId('nav-count-c')).not.toBeInTheDocument();
    shell.unmount();

    // A 401: the standard client's session takes it (one refresh, then the end of the session).
    const unauthorized = vi.fn();
    const fetchImpl = vi.fn(async () => apiError(401, 'UNAUTHORIZED'));
    const client = createApiClient({
      slug: SLUG,
      origin: ORIGIN,
      timeoutMs: () => 5_000,
      fetch: fetchImpl as unknown as typeof fetch,
      sleep: () => Promise.resolve(),
      session: { accessToken: () => 'token', refresh: () => Promise.resolve(false), unauthorized },
    });
    renderWithShell(
      <ApiProvider client={client}>
        <MenuCount
          itemKey="mine"
          count={{ collection: 'tasks', filters: [{ field: 'assignee', op: 'eq', value: { $user: 'id' } }] }}
        />
      </ApiProvider>,
    );
    await waitFor(() => expect(unauthorized).toHaveBeenCalledTimes(1));
    expect(screen.queryByTestId('nav-count-mine')).not.toBeInTheDocument();
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it('sends nothing without a signed-in user', async () => {
    const fetchSpy = vi.fn(aggregate(1));
    renderWithShell(
      <MenuCount
        itemKey="mine"
        count={{ collection: 'tasks', filters: [{ field: 'assignee', op: 'eq', value: { $user: 'id' } }] }}
      />,
      { userId: null, api: { 'GET /api/tasks/_aggregate': fetchSpy } },
    );
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(screen.queryByTestId('nav-count-mine')).not.toBeInTheDocument();
  });

  it('refetches on frames at most once per interval, only while visible', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    let count = 1;
    const { shell, frame } = await openMenu([counted('tasks', 'tasks')], {
      'GET /api/tasks/_aggregate': () => aggregate(count)(),
    });
    expect(await screen.findByTestId('nav-count-tasks')).toHaveTextContent('1');
    const tasks = () => reads(shell.requests, 'tasks').length;

    // Inside the interval after the first read: one read at its end, however many frames.
    count = 2;
    frame('tasks');
    frame('tasks', 'UPDATED');
    frame('tasks', 'DELETED');
    await elapse(0);
    expect(tasks()).toBe(1);
    await elapse(INTERVAL);
    await waitFor(() => expect(screen.getByTestId('nav-count-tasks')).toHaveTextContent('2'));
    expect(tasks()).toBe(2);

    // Another collection's frame: nothing.
    frame('cases');
    await elapse(INTERVAL);
    expect(tasks()).toBe(2);

    // Past the interval: at once.
    frame('tasks');
    await elapse(0);
    expect(tasks()).toBe(3);

    // Hidden: nothing; one read on becoming visible.
    visibility = 'hidden';
    await elapse(INTERVAL * 2);
    frame('tasks');
    frame('tasks');
    await elapse(INTERVAL * 2);
    expect(tasks()).toBe(3);
    visibility = 'visible';
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await elapse(0);
    expect(tasks()).toBe(4);

    // Never on a timer.
    await elapse(INTERVAL * 10);
    expect(tasks()).toBe(4);
  });

  it('renders at most max-counts badges across menus', async () => {
    const items: UiMenuItems = [
      counted('one', 'tasks'),
      { key: 'plain', label: 'Plain', route: 'core.app.home' },
      { key: 'g', label: 'Group', children: [counted('two', 'tasks')] },
      counted('three', 'tasks'),
    ];
    const { shell } = await openMenu(
      items,
      { 'GET /api/tasks/_aggregate': aggregate(3) },
      { 'ui.menus.max-counts': 2 },
    );
    expect(await screen.findByTestId('nav-count-one')).toHaveTextContent('3');
    expect(screen.getByTestId('nav-group-g')).toHaveAttribute('aria-expanded', 'true');
    expect(await screen.findByTestId('nav-count-two')).toHaveTextContent('3');
    expect(screen.queryByTestId('nav-count-three')).not.toBeInTheDocument();
    expect(reads(shell.requests, 'tasks')).toHaveLength(2);

    // Across menus: menus in document order, then item order.
    const slots = new MenuCountSlots(3);
    const first = document.createElement('ul');
    const second = document.createElement('ul');
    document.body.append(first, second);
    slots.register('second', second, ['c', 'd']);
    slots.register('first', first, ['a', 'b']);
    expect([...(slots.snapshot().get('first') ?? [])]).toEqual(['a', 'b']);
    expect([...(slots.snapshot().get('second') ?? [])]).toEqual(['c']);
    slots.setMax(0);
    expect([...(slots.snapshot().get('first') ?? [])]).toEqual([]);
    first.remove();
    second.remove();
  });

  it('refreshes on focus, and after resync with jitter', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    vi.spyOn(Math, 'random').mockReturnValue(0.5);
    const { shell, stale } = await openMenu([counted('tasks', 'tasks')], { 'GET /api/tasks/_aggregate': aggregate(1) });
    await screen.findByTestId('nav-count-tasks');
    const tasks = () => reads(shell.requests, 'tasks').length;
    await elapse(INTERVAL);

    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    await elapse(0);
    expect(tasks()).toBe(2);

    // Focus again inside the interval: through the same bound.
    act(() => {
      window.dispatchEvent(new Event('focus'));
    });
    await elapse(0);
    expect(tasks()).toBe(2);
    await elapse(INTERVAL);
    expect(tasks()).toBe(3);

    // A resync waits a random part of the interval (0.5 here), then asks through the bound.
    await elapse(INTERVAL);
    stale('tasks');
    await elapse(INTERVAL / 2 - 1);
    expect(tasks()).toBe(3);
    await elapse(1);
    expect(tasks()).toBe(4);
  });
  it('shows the sum on the closed Views button and follows it live (Craig, 2026-11-23)', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    let tasks = 2;
    const { shell, frame } = await openMenu(
      [counted('tasks', 'tasks'), { key: 'g', label: 'Group', children: [counted('cases', 'cases')] }],
      {
        'GET /api/tasks/_aggregate': () => aggregate(tasks)(),
        'GET /api/cases/_aggregate': aggregate(3),
      },
      {},
      false,
    );
    const total = await screen.findByTestId('nav-views-count');
    expect(total).toHaveTextContent('5');
    expect(screen.queryByTestId('nav-views-panel')).not.toBeInTheDocument();
    expect(screen.queryByTestId('nav-count-tasks')).not.toBeInTheDocument();

    // A frame of a counted collection moves the closed button's badge.
    await elapse(INTERVAL);
    tasks = 4;
    frame('tasks');
    await elapse(0);
    await waitFor(() => expect(screen.getByTestId('nav-views-count')).toHaveTextContent('7'));

    // Opening shows each link's value without reading it again: one read per link.
    await shell.user.click(screen.getByTestId('nav-views'));
    expect(await screen.findByTestId('nav-count-tasks')).toHaveTextContent('4');
    expect(await screen.findByTestId('nav-count-cases')).toHaveTextContent('3');
    expect(reads(shell.requests, 'tasks')).toHaveLength(2);
    expect(reads(shell.requests, 'cases')).toHaveLength(1);

    // Nothing waits: no badge.
    await elapse(INTERVAL);
    tasks = 0;
    frame('tasks');
    await elapse(0);
    await waitFor(() => expect(screen.getByTestId('nav-views-count')).toHaveTextContent('3'));
  });

  it('the closed button counts only what max-counts lets the menu show', async () => {
    const { shell } = await openMenu(
      [counted('one', 'tasks'), counted('two', 'cases'), counted('three', 'leads')],
      {
        'GET /api/tasks/_aggregate': aggregate(1),
        'GET /api/cases/_aggregate': aggregate(2),
        'GET /api/leads/_aggregate': aggregate(4),
      },
      { 'ui.menus.max-counts': 2 },
      false,
    );
    expect(await screen.findByTestId('nav-views-count')).toHaveTextContent('3');
    expect(reads(shell.requests, 'leads')).toHaveLength(0);
  });

  it('sums known counts only, 99+ above 99, nothing at 0', async () => {
    expect(countTotal([2, null, 0, 5])).toBe(7);
    expect(countTotal([])).toBe(0);
    const { shell } = await openMenu(
      [counted('a', 'tasks'), counted('b', 'cases')],
      { 'GET /api/tasks/_aggregate': aggregate(60), 'GET /api/cases/_aggregate': aggregate(50) },
      {},
      false,
    );
    expect(await screen.findByTestId('nav-views-count')).toHaveTextContent('99+');
    shell.unmount();
    await openMenu([counted('a', 'tasks')], { 'GET /api/tasks/_aggregate': aggregate(0) }, {}, false);
    await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
    expect(screen.queryByTestId('nav-views-count')).not.toBeInTheDocument();
  });
});

describe('menu count isnull filters (kn-dev spec p8/27 R14)', () => {
  const link = {
    key: 'bell',
    route: 'core.app.home',
    count: { collection: 'notifications', filters: [{ field: 'readAt', op: 'isnull', value: true }] },
  } as unknown as UiMenuItems[number];

  it('isnull', () => {
    const count = menuCountOf(link);
    expect(count?.filters[0]).toEqual({ field: 'readAt', op: 'isnull', value: true });
    expect(count === null ? null : countQuery(count, USER_ID)).toEqual([['filter[readAt][isnull]', 'true']]);
  });

  it('refuses a non-boolean isnull value and an unknown op', () => {
    const bad = (op: string, value: unknown) =>
      menuCountOf({
        ...link,
        count: { collection: 'n', filters: [{ field: 'f', op, value }] },
      } as unknown as UiMenuItems[number]);
    expect(bad('isnull', 'true')).toBeNull();
    expect(bad('gt', 1)).toBeNull();
  });
});
