import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { IconPicker } from './icon-picker/IconPicker.tsx';
import { createFakeServer } from './testing/fakeServer.ts';
import { FakeBlocks } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/IconPicker',
  meta: { components: ['kn.icon-picker'] },
} satisfies StoryDefault;

function Holder({ start, disabled = false }: { readonly start: string | null; readonly disabled?: boolean }) {
  const [value, setValue] = useState(start);
  return (
    <div className="p-4">
      <IconPicker value={value} onChange={setValue} disabled={disabled} />
    </div>
  );
}

const server = () => createFakeServer({ fieldTypes: [], collections: [] });

export const Default: Story = () => (
  <FakeBlocks server={server()} settings={{ 'ui.icons.recent': ['house', 'rocket', 'star'] }}>
    <Holder start="house" />
  </FakeBlocks>
);

export const Empty: Story = () => (
  <FakeBlocks server={server()}>
    <Holder start={null} />
  </FakeBlocks>
);

export const Disabled: Story = () => (
  <FakeBlocks server={server()}>
    <Holder start="lock" disabled />
  </FakeBlocks>
);
