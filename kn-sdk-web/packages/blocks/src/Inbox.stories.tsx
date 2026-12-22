import type { RenderModelFavorites, RenderModelInbox, RenderModelRecentItems } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { InboxNode } from './inbox/Inbox.tsx';
import { FavoritesNode, RecentItemsNode } from './record-links/RecordLinks.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/Home sections',
  meta: {
    components: ['kn.inbox', 'kn.recent-items', 'kn.favorites'],
    nodes: ['kn.inbox', 'kn.recent-items', 'kn.favorites'],
  },
} satisfies StoryDefault;

const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  props: {},
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
});

const INBOX: RenderModelInbox = {
  status: 'ready',
  title: 'Notifications',
  items: [
    {
      key: 'n1',
      title: 'Task assigned',
      body: 'Call the customer',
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

const LINKS = {
  status: 'ready',
  title: 'Recently opened',
  items: [{ key: 'a', label: 'Order 1001', icon: 'file', link: { route: 'core.app.record', params: { id: '1' } } }],
} as const;

export const Inbox: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <InboxNode {...node('inbox')} model={INBOX} />
  </FakeBlocks>
);

export const RecentItems: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <RecentItemsNode {...node('recent')} model={LINKS as unknown as RenderModelRecentItems} />
  </FakeBlocks>
);

export const Favorites: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <FavoritesNode
      {...node('favorites')}
      model={{ ...LINKS, title: 'Favorites', items: [], emptyText: 'Nothing yet' } as unknown as RenderModelFavorites}
    />
  </FakeBlocks>
);
