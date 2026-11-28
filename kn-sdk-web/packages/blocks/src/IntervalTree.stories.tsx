import type { Story, StoryDefault } from '@ladle/react';
import { IntervalTree } from './interval-tree/IntervalTree.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { StaticSources } from './testing/sources.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/IntervalTree',
  meta: { components: ['kn.interval-tree'] },
} satisfies StoryDefault;

const SPANS = {
  data: [
    { id: 'a', name: 'GET /orders', start: 0, duration: 420 },
    { id: 'b', parentId: 'a', name: 'authorize', start: 5, duration: 40 },
    { id: 'c', parentId: 'a', name: 'query orders', start: 50, duration: 300 },
    { id: 'd', parentId: 'c', name: 'pool acquire', start: 52, duration: 12 },
    { id: 'e', parentId: 'a', name: 'render', start: 355, duration: 60 },
  ],
  meta: null,
  error: null,
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <StaticSources sources={{ spans: SPANS }}>
      <div className="p-4">
        <IntervalTree source="spans" title="Spans" />
      </div>
    </StaticSources>
  </FakeBlocks>
);
