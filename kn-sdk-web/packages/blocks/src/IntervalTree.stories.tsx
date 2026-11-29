import type { RenderModelIntervalTree } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { IntervalTreeNode } from './interval-tree/IntervalTree.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/IntervalTree',
  meta: { components: ['kn.interval-tree'], nodes: ['kn.interval-tree'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-spans',
  nodeId: 'spans',
  props: { source: 'spans', title: 'Spans' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const row = (key: string, label: string, depth: number, start: number, duration: number) => ({
  key,
  label,
  depth,
  duration,
  durationText: `${duration} ms`,
  left: (start / 420) * 100,
  width: (duration / 420) * 100,
  selected: false,
});

const READY: RenderModelIntervalTree = {
  data: 'ready',
  empty: false,
  rows: [
    row('a', 'GET /orders', 0, 0, 420),
    row('b', 'authorize', 1, 5, 40),
    row('c', 'query orders', 1, 50, 300),
    row('d', 'pool acquire', 2, 52, 12),
    row('e', 'render', 1, 355, 60),
  ],
  span: 420,
  ticks: [0, 105, 210, 315, 420].map((at) => ({ at, text: `${at} ms` })),
  selectable: false,
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <IntervalTreeNode {...node} model={READY} />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <IntervalTreeNode {...node} model={{ ...READY, empty: true, rows: [], ticks: [] }} />
    </div>
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <IntervalTreeNode {...node} model={{ data: 'pending' }} />
    </div>
  </FakeBlocks>
);
