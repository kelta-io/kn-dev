import type { RenderModelRelatedRecord, RenderModelRelatedRecordPeek } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { RelatedRecordNode } from './related-record/RelatedRecord.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RelatedRecord',
  meta: { components: ['kn.related-record'], nodes: ['kn.related-record'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-person',
  nodeId: 'person',
  props: { field: 'person' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const LINK = { route: 'record', params: { collection: 'people', id: 'p1' } };

const PEEK: RenderModelRelatedRecordPeek = {
  status: 'ready',
  title: 'Assigned to',
  value: { text: 'Ada Lovelace', icon: 'user', link: LINK },
  rows: [
    { field: 'email', label: 'Email', value: { text: 'ada@example.test', href: 'mailto:ada@example.test' } },
    { field: 'status', label: 'Status', value: { text: 'Active', tone: 'success' } },
    { field: 'phone', label: 'Phone', value: { text: '—', empty: true } },
  ],
  open: LINK,
  openLabel: 'Open',
};

const show =
  (model: RenderModelRelatedRecord): Story =>
  () => (
    <FakeBlocks server={sampleServer()}>
      <div className="p-4">
        <RelatedRecordNode {...node} model={model} />
      </div>
    </FakeBlocks>
  );

export const Card: Story = show({ status: 'ready', variant: 'card', title: 'Assigned to', peek: PEEK });
export const Chip: Story = show({ status: 'ready', variant: 'chip', title: 'Assigned to', peek: PEEK });
export const Loading: Story = show({
  status: 'ready',
  variant: 'card',
  title: 'Assigned to',
  peek: { status: 'loading', title: 'Assigned to', loadingLabel: 'Loading the record' },
});
export const Unavailable: Story = show({
  status: 'ready',
  variant: 'card',
  title: 'Assigned to',
  peek: { status: 'unavailable', title: 'Assigned to', value: { text: '', unavailable: 'Record unavailable' } },
});
export const None: Story = show({
  status: 'ready',
  variant: 'card',
  title: 'Assigned to',
  peek: { status: 'empty', title: 'Assigned to', value: { text: 'None', empty: true } },
});
