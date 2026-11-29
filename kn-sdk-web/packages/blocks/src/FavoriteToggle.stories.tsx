import type { Story, StoryDefault } from '@ladle/react';
import { FavoriteToggleNode } from './FavoriteToggle.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/FavoriteToggle',
  meta: { components: ['kn.favorite-toggle'] },
} satisfies StoryDefault;

const node = { testId: 'view-node-fav', nodeId: 'fav', props: {}, slots: {}, slotIds: {}, on: {}, pending: false };
const dispatch = () => {};
const model = { shown: true, status: 'ready', active: false, pending: false, failed: false } as const;

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <FavoriteToggleNode {...node} dispatch={dispatch} model={model} />
  </FakeBlocks>
);

export const Active: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <FavoriteToggleNode {...node} dispatch={dispatch} model={{ ...model, active: true }} />
  </FakeBlocks>
);

export const Loading: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <FavoriteToggleNode {...node} dispatch={dispatch} model={{ ...model, status: 'pending' }} />
  </FakeBlocks>
);
