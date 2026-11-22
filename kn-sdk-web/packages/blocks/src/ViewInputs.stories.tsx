import type { Story, StoryDefault } from '@ladle/react';
import { ChoiceInput } from './ChoiceInput.tsx';
import { RecordInput } from './RecordInput.tsx';
import { TextInput } from './TextInput.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { fakeStatePort, WithState } from './testing/statePort.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ViewInputs',
  meta: { components: ['kn.text-input', 'kn.choice-input', 'kn.record-input'] },
} satisfies StoryDefault;

const port = () =>
  fakeStatePort({
    replyBody: { schema: { type: 'string', maxLength: 4000 }, default: '' },
    priority: { schema: { type: ['string', 'null'], maxLength: 20 }, default: null },
    assignee: { schema: { type: ['string', 'null'], maxLength: 64 }, default: null },
  });

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <WithState port={port()}>
      <div className="flex max-w-md flex-col gap-4">
        <TextInput state="replyBody" label="Reply" multiline required />
        <ChoiceInput
          state="priority"
          label="Priority"
          options={[
            { value: 'LOW', label: 'Low' },
            { value: 'HIGH', label: 'High' },
          ]}
        />
        <RecordInput state="assignee" label="Assignee" collection="people" displayFields={['name', 'email']} />
      </div>
    </WithState>
  </FakeBlocks>
);

export const OneLine: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <WithState port={port()}>
      <TextInput state="replyBody" label="Subject" placeholder="A short subject" maxLength={120} />
    </WithState>
  </FakeBlocks>
);
