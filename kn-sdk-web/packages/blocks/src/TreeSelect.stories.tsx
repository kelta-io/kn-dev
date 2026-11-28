import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { TreeSelect } from './TreeSelect.tsx';
import { FakeBlocks } from './testing/harness.tsx';
import { treeServer } from './testing/treeFixtures.ts';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/TreeSelect',
  meta: { components: ['kn.tree-select'] },
} satisfies StoryDefault;

function Holder({ start, disabled = false }: { start: string | null; disabled?: boolean }) {
  const [value, setValue] = useState(start);
  return (
    <TreeSelect
      collection="folders"
      field="parentFolder"
      label="name"
      value={value}
      recordId="f3"
      fieldLabel="Parent folder"
      disabled={disabled}
      onChange={setValue}
    />
  );
}

export const Default: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Holder start="f2" />
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Holder start={null} />
  </FakeBlocks>
);

export const Disabled: Story = () => (
  <FakeBlocks server={treeServer()}>
    <Holder start="f2" disabled />
  </FakeBlocks>
);
