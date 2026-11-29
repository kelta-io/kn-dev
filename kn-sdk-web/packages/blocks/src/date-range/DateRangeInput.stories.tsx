import type { RenderModelDateRangeInput } from '@kn/protocol';
import type { Story, StoryDefault } from '@ladle/react';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import { DateRangeInputNode } from './DateRangeInput.tsx';

/** Keyboard and ARIA notes: the descriptor's `a11y` (Ladle's descriptor panel, spec p2/09 K6). */
export default {
  title: 'blocks/DateRangeInput',
  meta: { components: ['kn.date-range-input'] },
} satisfies StoryDefault;

const KEYS = ['1h', '24h', '7d', '30d', '90d', 'this-month', 'last-month'];

/** A fixed model, as the core draws it (`render-models/kn.date-range-input.v1`). */
function dateRangeModel(
  selected: string | null,
  overrides: Partial<RenderModelDateRangeInput> = {},
): RenderModelDateRangeInput {
  return {
    presets: KEYS.map((key) => ({ key, text: null, selected: key === selected })),
    inline: 5,
    selected,
    custom: true,
    granularity: 'datetime',
    from: '2026-03-24T12:00',
    to: '2026-03-31T12:00',
    problem: null,
    ...overrides,
  };
}

const node = (model: RenderModelDateRangeInput) => (
  <FakeBlocks server={sampleServer()}>
    <DateRangeInputNode
      testId="view-node-range"
      nodeId="range"
      props={{ fromState: 'from', toState: 'to' }}
      model={model}
      slots={{}}
      slotIds={{}}
      on={{}}
      dispatch={() => {}}
      pending={false}
    />
  </FakeBlocks>
);

export const Default: Story = () => node(dateRangeModel('7d'));

export const InMenu: Story = () => node(dateRangeModel('last-month', { inline: 3 }));

export const DatesOnly: Story = () =>
  node(dateRangeModel('this-month', { granularity: 'date', custom: false, from: '2026-03-01', to: '2026-04-01' }));
