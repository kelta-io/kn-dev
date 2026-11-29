import type { Story, StoryDefault } from '@ladle/react';
import { PropertyListNode } from './property-list/PropertyList.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/PropertyList',
  meta: { components: ['kn.property-list'], nodes: ['kn.property-list'] },
} satisfies StoryDefault;

const node = { testId: 'view-node-attrs', nodeId: 'attrs', slots: {}, slotIds: {}, on: {}, pending: false };
const dispatch = () => {};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <PropertyListNode
        {...node}
        dispatch={dispatch}
        props={{ title: 'Attributes' }}
        model={{
          pairs: [
            { name: 'db.statement', value: 'select 1' },
            { name: 'http.method', value: 'GET' },
            { name: 'http.status_code', value: '200' },
            { name: 'retried', value: 'false' },
          ],
        }}
      />
    </div>
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <PropertyListNode {...node} dispatch={dispatch} props={{ title: 'Attributes' }} model={{ pairs: [] }} />
    </div>
  </FakeBlocks>
);
