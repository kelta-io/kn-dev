import type { Story, StoryDefault } from '@ladle/react';
import { useState } from 'react';
import { FieldDisplayEditor } from './FieldDisplayEditor.tsx';
import type { FieldDisplay } from './field-display/model.ts';
import { createFakeServer } from './testing/fakeServer.ts';
import { FakeBlocks } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/FieldDisplayEditor',
  meta: { components: ['kn.field-display-editor'] },
} satisfies StoryDefault;

const server = () => createFakeServer({ fieldTypes: [], collections: [] });

function Holder({
  type,
  start,
  disabled = false,
  error,
}: {
  readonly type: string;
  readonly start: FieldDisplay | null;
  readonly disabled?: boolean;
  readonly error?: string;
}) {
  const [value, setValue] = useState(start);
  return (
    <FakeBlocks server={server()}>
      <div className="max-w-xl p-4">
        <FieldDisplayEditor
          value={value}
          onChange={setValue}
          fieldType={type}
          fieldSchema={{ amount: { type: 'NUMBER', nullable: true } }}
          disabled={disabled}
          {...(error === undefined ? {} : { error })}
        />
      </div>
    </FakeBlocks>
  );
}

export const Default: Story = () => (
  <Holder
    type="CURRENCY"
    start={{ format: { kind: 'currency', currency: 'EUR', notation: 'compact' }, icon: 'coins', align: 'end' }}
  />
);

export const Empty: Story = () => <Holder type="NUMBER" start={null} />;

export const Flag: Story = () => <Holder type="STRING" start={{ valueIcon: 'flag' }} />;

export const Disabled: Story = () => (
  <Holder type="DATE" start={{ format: { kind: 'date', dateForm: 'full' } }} disabled />
);

export const ServerError: Story = () => (
  <Holder type="NUMBER" start={{ format: { kind: 'number' } }} error="The member does not fit the format's kind" />
);
