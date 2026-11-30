import type { Story, StoryDefault } from '@ladle/react';
import type { ReactNode } from 'react';
import { ScanInputNode } from './scan/ScanInput.tsx';
import { SliderInputNode } from './slider/SliderInput.tsx';
import { TagInputNode } from './tags/TagInput.tsx';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';
import { ToggleInputNode } from './toggle/ToggleInput.tsx';

/** Keyboard and ARIA notes: each component's descriptor `a11y` (kn-dev spec p2/45 §B, §F). */
export default {
  title: 'blocks/ValueInputs',
  meta: {
    components: ['kn.toggle-input', 'kn.slider-input', 'kn.tag-input', 'kn.scan-input'],
    nodes: ['kn.toggle-input', 'kn.slider-input', 'kn.tag-input', 'kn.scan-input'],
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

const base = { status: 'ready', mode: 'state', required: false, error: null, help: null, disabled: false } as const;

export const Default: Story = () =>
  frame(
    <>
      <ToggleInputNode
        {...node('notify')}
        props={{ state: 'notify', label: 'Notify the customer' }}
        model={{ ...base, label: 'Notify the customer', value: true } as never}
      />
      <SliderInputNode
        {...node('confidence')}
        props={{ state: 'confidence', label: 'Confidence', min: 0, max: 100, step: 5, showInput: true }}
        model={
          {
            ...base,
            label: 'Confidence',
            value: 60,
            now: 60,
            min: 0,
            max: 100,
            step: 5,
            position: 0.6,
            valueText: '60%',
            showInput: true,
            numberLabel: 'Confidence value',
            marks: [],
          } as never
        }
      />
      <TagInputNode
        {...node('labels')}
        props={{ state: 'labels', label: 'Labels', options: [] }}
        model={
          {
            ...base,
            label: 'Labels',
            value: ['bug', 'old'],
            source: 'options',
            chips: [
              { value: 'bug', label: 'Bug', known: true, removeLabel: 'Remove Bug' },
              { value: 'old', label: 'old', known: false, removeLabel: 'Remove old' },
            ],
            options: [
              { value: 'bug', label: 'Bug', selected: true, disabled: false },
              { value: 'idea', label: 'Idea', selected: false, disabled: false },
            ],
            query: '',
            search: 'idle',
            maxItems: 3,
            full: false,
            maxText: 'Up to 3 values',
            placeholder: 'Add a value',
            announce: null,
            sheetTitle: 'Labels',
            doneLabel: 'Done',
          } as never
        }
      />
      <ScanInputNode
        {...node('serial')}
        props={{ state: 'serial', label: 'Serial number' }}
        model={
          {
            ...base,
            label: 'Serial number',
            value: null,
            scanner: true,
            manual: true,
            scanLabel: 'Scan',
            scanning: false,
            unavailableText: null,
            announce: null,
          } as never
        }
      />
    </>,
  );
