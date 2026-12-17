import type { RenderModelDefinedValues } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { DefinedValuesNode } from './defined/DefinedValues.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/DefinedValues',
  meta: { components: ['kn.defined-values'] },
} satisfies StoryDefault;

/** What a node gets besides its props and model: these stories draw fixed models, nothing reads. */
const node = (id: string) => ({
  testId: `view-node-${id}`,
  nodeId: id,
  slots: {},
  slotIds: {},
  on: {},
  dispatch: () => {},
  pending: false,
});

const READY: RenderModelDefinedValues = {
  status: 'ready',
  label: 'Details',
  disabled: false,
  readOnly: false,
  set: 'set-de',
  groups: [
    {
      label: null,
      items: [
        {
          key: 'married',
          label: 'Married',
          control: 'toggle',
          type: 'BOOLEAN',
          required: false,
          help: null,
          value: true,
          options: [],
          error: null,
        },
      ],
    },
    {
      label: 'Tax',
      items: [
        {
          key: 'taxId',
          label: 'Tax id',
          control: 'text',
          type: 'STRING',
          required: true,
          help: 'As printed on the assessment.',
          value: '',
          options: [],
          error: 'This value is required.',
        },
        {
          key: 'class',
          label: 'Tax class',
          control: 'select',
          type: 'PICKLIST',
          required: false,
          help: null,
          value: 'III',
          options: [
            { value: 'I', label: 'Class I' },
            { value: 'III', label: 'Class III' },
          ],
          error: null,
        },
        {
          key: 'channels',
          label: 'Channels',
          control: 'multiselect',
          type: 'MULTI_PICKLIST',
          required: false,
          help: null,
          value: ['mail'],
          options: [
            { value: 'mail', label: 'Mail' },
            { value: 'sms', label: 'SMS' },
          ],
          error: null,
        },
      ],
    },
  ],
};

export const Default: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-xl flex-col gap-4 p-4">
      <DefinedValuesNode {...node('values')} props={{ state: 'details' }} model={READY} />
    </div>
  </FakeBlocks>
);

export const NoSet: Story = () => (
  <FakeBlocks server={sampleServer()}>
    <div className="flex max-w-xl flex-col gap-4 p-4">
      <DefinedValuesNode
        {...node('none')}
        props={{ state: 'details' }}
        model={{ status: 'noSet', text: 'No set of values applies yet.' }}
      />
    </div>
  </FakeBlocks>
);
