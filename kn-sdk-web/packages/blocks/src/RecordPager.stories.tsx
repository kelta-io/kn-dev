import type { RenderModelRecordPager } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { RecordPagerNode } from './record-pager/RecordPager.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RecordPager',
  meta: { components: ['kn.record-pager'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-pager',
  nodeId: 'pager',
  props: { selectionState: 'picked' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const show =
  (model: RenderModelRecordPager): Story =>
  () => (
    <FakeBlocks server={sampleServer()}>
      <div className="p-4">
        <RecordPagerNode {...node} model={model} />
      </div>
    </FakeBlocks>
  );

const keys = { next: 'j', previous: 'k' } as const;

export const Middle: Story = show({
  previous: { label: 'Previous', disabled: false },
  next: { label: 'Next', disabled: false },
  position: '12 of 57',
  busy: false,
  keys,
});
export const First: Story = show({
  previous: { label: 'Previous', disabled: true },
  next: { label: 'Next', disabled: false },
  position: '1 of 57',
  busy: false,
  keys,
});
export const Unordered: Story = show({
  previous: { label: 'Previous', disabled: true },
  next: { label: 'Next', disabled: true },
  reason: 'This list has no record order.',
  busy: false,
  keys,
});
