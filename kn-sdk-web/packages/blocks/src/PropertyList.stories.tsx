import type { Story, StoryDefault } from '@ladle/react';
import { PropertyList } from './property-list/PropertyList.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/PropertyList',
  meta: { components: ['kn.property-list'] },
} satisfies StoryDefault;

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <PropertyList
        title="Attributes"
        value={{ 'http.method': 'GET', 'http.status_code': 200, 'db.statement': 'select 1', retried: false }}
      />
    </div>
  </FakeBlocks>
);
