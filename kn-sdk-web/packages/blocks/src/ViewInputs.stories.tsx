import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import { ChoiceInputNode } from './ChoiceInput.tsx';
import { RecordInputNode } from './RecordInput.tsx';
import { TextInputNode } from './TextInput.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/ViewInputs',
  meta: {
    components: ['kn.text-input', 'kn.choice-input', 'kn.record-input'],
    nodes: ['kn.text-input', 'kn.choice-input', 'kn.record-input'],
  },
} satisfies StoryDefault;

/** What every node gets besides its props and model; a story sends no event anywhere. */
const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const frame = (children: ReactNode) => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-md flex-col gap-4">{children}</div>
  </FakeBlocks>
);

export const Default: Story = () =>
  frame(
    <>
      <TextInputNode
        {...node('reply')}
        props={{ state: 'replyBody', label: 'Reply', multiline: true, required: true }}
        model={{ value: 'Thanks, looking into it.' }}
      />
      <ChoiceInputNode
        {...node('priority')}
        props={{
          state: 'priority',
          label: 'Priority',
          options: [
            { value: 'LOW', label: 'Low' },
            { value: 'HIGH', label: 'High' },
          ],
        }}
        model={{ value: 'HIGH' }}
      />
      <RecordInputNode
        {...node('assignee')}
        props={{ state: 'assignee', label: 'Assignee', collection: 'people', displayFields: ['name', 'email'] }}
        model={{
          value: 'p1',
          selectedLabel: 'Sam Rivera sam@example.com',
          options: [{ value: 'p1', label: 'Sam Rivera sam@example.com' }],
          status: 'ready',
          placeholder: 'Search records',
        }}
      />
    </>,
  );

export const Empty: Story = () =>
  frame(
    <>
      <TextInputNode
        {...node('subject')}
        props={{ state: 'subject', label: 'Subject', placeholder: 'A short subject', maxLength: 120 }}
        model={{ value: null }}
      />
      <RecordInputNode
        {...node('assignee')}
        props={{ state: 'assignee', label: 'Assignee', collection: 'people', displayFields: ['name'] }}
        model={{ value: null, selectedLabel: null, options: [], status: 'idle', placeholder: 'Search records' }}
      />
    </>,
  );
