import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import type { FieldBinderProps } from './field-binder/FieldBinder.tsx';
import { FieldBinder } from './field-binder/LazyFieldBinder.tsx';
import { TASK_RECORDS } from './testing/fixtures.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/FieldBinder',
  meta: { components: ['kn.field-binder'] },
} satisfies StoryDefault;

const [RECORD] = TASK_RECORDS;
const SAMPLE = RECORD === undefined ? undefined : { collection: 'tasks', record: RECORD };

function Example({ initial, ...props }: { readonly initial?: unknown } & Partial<FieldBinderProps>) {
  const [server] = useState(() => sampleServer());
  const [value, setValue] = useState<unknown>(initial);
  return (
    <FakeBlocks server={server}>
      <div className="flex max-w-md flex-col gap-2 p-4 text-fg">
        <FieldBinder label="Field" collection="tasks" sample={SAMPLE} value={value} onChange={setValue} {...props} />
        <output data-testid="story-value">{JSON.stringify(value) ?? ''}</output>
      </div>
    </FakeBlocks>
  );
}

export const Single: Story = () => <Example hops={2} />;
export const Chosen: Story = () => <Example hops={2} initial="owner.email" />;
export const Unknown: Story = () => <Example initial="removed_field" />;
export const OnlySomeTypes: Story = () => <Example types={['DATE', 'DATETIME']} />;
export const List: Story = () => (
  <Example multiple uniqueItems maxItems={3} hops={2} takesValues initial={['title', 'owner.name']} />
);
export const Values: Story = () => (
  <Example
    multiple
    hops={2}
    takesValues
    initial={[
      { path: 'estimate', label: 'Hours', format: { kind: 'number', digits: 1 } },
      { formula: 'estimate * 2', label: 'Doubled' },
    ]}
  />
);
export const FillFirst: Story = () => <Example collection={undefined} fillFirst="Collection" initial="title" />;
export const Disabled: Story = () => <Example disabled initial="title" />;
