import type { RenderModelRecordComposer } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { RecordComposerNode } from './record-composer/RecordComposer.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/RecordComposer',
  meta: { components: ['kn.record-composer'], nodes: ['kn.record-composer'] },
} satisfies StoryDefault;

const node = {
  testId: 'view-node-composer',
  nodeId: 'composer',
  props: { collection: 'tasks', record: 'r-1' },
  slots: {},
  slotIds: {},
  on: {},
  pending: false,
  dispatch: () => {},
};

const COLLAPSED: RenderModelRecordComposer = {
  shown: true,
  label: 'Add to this record',
  expanded: false,
  placeholder: 'Add a note',
  types: [
    { value: 'note', label: 'Note' },
    { value: 'task', label: 'Task' },
  ],
  type: 'note',
  fields: [],
  busy: false,
  canSubmit: false,
  submitLabel: 'Add',
  cancelLabel: 'Cancel',
  failure: null,
  attach: { label: 'Attach a file', busy: false, failure: null, done: null },
};

export const Collapsed: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <RecordComposerNode {...node} model={COLLAPSED} />
    </div>
  </FakeBlocks>
);

export const Expanded: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="p-4">
      <RecordComposerNode
        {...node}
        model={{
          ...COLLAPSED,
          expanded: true,
          type: 'task',
          fields: [
            {
              field: 'title',
              label: 'Title',
              renderer: 'text',
              value: 'Call back',
              error: null,
              required: true,
              help: null,
              disabled: false,
            },
          ],
          canSubmit: true,
        }}
      />
    </div>
  </FakeBlocks>
);
