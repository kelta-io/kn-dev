import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';

/** A path into a row, as a source binding's. */
const PATH: ComponentDescriptorProp = {
  type: 'array',
  minItems: 1,
  maxItems: 16,
  items: { type: ['string', 'integer'] },
};

/** `kn.interval-tree`: Rows as nested bars on one time axis (kn-dev spec p4/16 G6). */
export const intervalTreeDescriptor: ComponentDescriptor = {
  key: 'kn.interval-tree',
  displayName: 'Interval tree',
  description:
    "A source's rows as nested bars on one time axis, a waterfall or a Gantt: each row has an id, a parent, a start and a duration. Choosing a row writes its id to a state entry.",
  category: 'data',
  icon: 'gantt-chart',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'IntervalTree' },
  propsSchema: {
    type: 'object',
    required: ['source'],
    additionalProperties: false,
    properties: {
      source: {
        type: 'string',
        title: 'Source',
        description: "A source of the view; its result's data list is the rows.",
        pattern: '^[a-z][A-Za-z0-9]*$',
        maxLength: 64,
        'x-kn-source': true,
        'x-kn-order': 0,
      },
      id: { ...PATH, title: 'Id', default: ['id'], 'x-kn-order': 1 },
      parent: { ...PATH, title: 'Parent', description: "The parent row's id.", default: ['parentId'], 'x-kn-order': 2 },
      start: {
        ...PATH,
        title: 'Start',
        description: 'Milliseconds, or a date-time string.',
        default: ['start'],
        'x-kn-order': 3,
      },
      duration: { ...PATH, title: 'Duration', description: 'Milliseconds.', default: ['duration'], 'x-kn-order': 4 },
      label: { ...PATH, title: 'Label', default: ['name'], 'x-kn-order': 5 },
      select: {
        type: 'string',
        title: 'Selection entry',
        description: 'A string state entry: choosing a row writes its id.',
        pattern: '^[a-z][A-Za-z0-9]*$',
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 6,
      },
      title: { type: 'string', title: 'Accessible name', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 7 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'interval-tree',
    parts: [
      { id: 'interval-tree-axis', description: 'The time axis: five ticks from zero to the span.' },
      { id: 'interval-tree-bar', description: "A row's bar." },
      { id: 'interval-tree-empty', description: 'Shown when there are no rows.' },
      { id: 'interval-tree-error', description: 'The source failed, with Retry.' },
      { id: 'interval-tree-loading', description: 'The placeholder while the source reads.' },
      { id: 'interval-tree-row', description: 'One row; `data-depth` is its nesting.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the rows.' },
      { keys: 'Enter, Space', action: 'Chooses the row, when select is set.' },
    ],
    notes:
      'A list of buttons, each named by its label and duration; a chosen row has `aria-pressed`. The bars are decorative: the duration is in the name.',
  },
};
