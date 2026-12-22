/** The home sections' renderers (kn-dev spec p8/27 R3, R5, R30): hand-made models, events out. */
import type { RenderModelInbox, RenderModelRecentItems, RenderModelRecordList } from '@kn/protocol';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { RecordListNode } from '../list/RecordListNode.tsx';
import { FavoritesNode, RecentItemsNode } from '../record-links/RecordLinks.tsx';
import { renderBlock } from '../testing/render.tsx';
import { InboxNode } from './Inbox.tsx';

function draw(component: (props: never) => ReactNode, model: unknown) {
  const dispatch = vi.fn();
  const Node = component as unknown as (props: Record<string, unknown>) => ReactNode;
  const { container } = renderBlock(
    <Node
      testId="view-node-x"
      nodeId="x"
      props={{}}
      model={model}
      slots={{}}
      slotIds={{}}
      on={{}}
      pending={false}
      dispatch={dispatch}
    />,
  );
  return { dispatch, container };
}

const INBOX: RenderModelInbox = {
  status: 'ready',
  title: 'Notifications',
  items: [
    {
      key: 'n1',
      title: 'Task assigned',
      body: 'Call back',
      unread: true,
      unreadLabel: 'Unread',
      createdAt: '2027-01-15T08:00:00Z',
      createdText: '2 min ago',
      opens: true,
    },
    {
      key: 'n2',
      title: 'Note added',
      body: null,
      unread: false,
      unreadLabel: null,
      createdAt: '2027-01-14T08:00:00Z',
      createdText: 'Yesterday',
      opens: false,
    },
  ],
  viewAll: { label: 'View all', link: { route: 'core.app.records', params: { collection: 'notifications' } } },
  more: null,
  markAll: { label: 'Mark all read', busy: false, failed: false },
};

describe('kn.inbox', () => {
  it('marks an unread row for assistive technology and sends open, markAll', async () => {
    const user = userEvent.setup();
    const { dispatch } = draw(InboxNode as never, INBOX);
    const rows = screen.getAllByTestId('inbox-row');
    expect(rows[0]).toHaveAttribute('data-unread', 'true');
    expect(within(rows[0] as HTMLElement).getByText(/Unread/)).toBeInTheDocument();
    expect(rows[1]).toHaveAttribute('data-unread', 'false');
    await user.click(within(rows[0] as HTMLElement).getByTestId('inbox-open'));
    expect(dispatch).toHaveBeenCalledWith('open', { key: 'n1' });
    await user.click(screen.getByTestId('inbox-mark-all'));
    expect(dispatch).toHaveBeenCalledWith('markAll');
    expect(screen.getByTestId('inbox-view-all')).toHaveAttribute('href');
  });

  it('draws nothing when hidden, and Retry sends $retry on an error', async () => {
    draw(InboxNode as never, { status: 'hidden', title: 'Notifications' });
    expect(screen.queryByTestId('inbox-block')).toBeNull();
    expect(screen.queryByRole('heading')).toBeNull();
  });

  it('retries a failed read', async () => {
    const user = userEvent.setup();
    const { dispatch } = draw(InboxNode as never, {
      status: 'error',
      title: 'Notifications',
      errorText: 'Could not read',
      retryLabel: 'Retry',
    });
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    expect(dispatch).toHaveBeenCalledWith('$retry');
  });

  it('says so when there is nothing', () => {
    draw(InboxNode as never, {
      status: 'ready',
      title: 'Notifications',
      items: [],
      emptyText: "You're all caught up.",
    });
    expect(screen.getByTestId('inbox-empty')).toBeVisible();
  });
});

describe('kn.recent-items and kn.favorites', () => {
  const RECENT: RenderModelRecentItems = {
    status: 'ready',
    title: 'Recently opened',
    items: [{ key: 'a', label: 'Order 1001', icon: 'file', link: { route: 'core.app.record', params: { id: '1' } } }],
  };

  it('draws a real link and sends open on a plain click', async () => {
    const user = userEvent.setup();
    const { dispatch } = draw(RecentItemsNode as never, RECENT);
    const link = screen.getByRole('link', { name: /Order 1001/ });
    expect(link).toHaveAttribute('href');
    await user.click(link);
    expect(dispatch).toHaveBeenCalledWith('open', { key: 'a' });
  });

  it('draws nothing when hidden and an empty text when empty', () => {
    draw(FavoritesNode as never, { status: 'hidden', title: 'Favorites' });
    expect(screen.queryByTestId('favorites-block')).toBeNull();
    expect(screen.queryByRole('heading')).toBeNull();
  });

  it('says so when empty', () => {
    draw(FavoritesNode as never, { status: 'ready', title: 'Favorites', items: [], emptyText: 'Nothing yet.' });
    expect(screen.getByTestId('favorites-empty')).toBeVisible();
  });
});

describe('kn.record-list with limit', () => {
  it('draws a section with View all, no toolbar, and nothing when hidden', () => {
    const model = {
      status: 'ready',
      title: 'Open tasks',
      limit: 5,
      list: { status: 'ready', fetching: false, error: null },
      columns: [{ field: 'name', label: 'Name', sortable: false, sort: null }],
      rows: [{ key: 'a', link: null, cells: [{ text: 'Alpha' }], selected: false, title: 'Alpha' }],
      viewAll: { label: 'View all', link: { route: 'core.app.records', params: { collection: 'tasks' } } },
    } as unknown as RenderModelRecordList;
    const shown = draw(RecordListNode as never, model);
    expect(screen.getByTestId('list-view-all')).toHaveAttribute('href');
    expect(screen.queryByTestId('search-input')).toBeNull();
    expect(screen.queryByTestId('pagination')).toBeNull();
    shown.container.remove();
  });

  it('draws nothing when hidden', () => {
    draw(RecordListNode as never, { status: 'hidden', title: 'Open tasks', limit: 5 });
    expect(screen.queryByTestId('record-list')).toBeNull();
    expect(screen.queryByRole('heading')).toBeNull();
  });
});
