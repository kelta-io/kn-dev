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
  version: '1.3.0',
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
      end: { ...PATH, title: 'End', description: 'An end instant. When set, it replaces duration.', 'x-kn-order': 8 },
      clockZone: {
        type: 'string',
        title: 'Clock time zone',
        maxLength: 64,
        description: 'Use local clock labels in this IANA zone. Use "view" for the view’s time zone.',
        'x-kn-bindable': true,
        'x-kn-order': 9,
      },
      group: { ...PATH, title: 'Work area or group label', 'x-kn-order': 10 },
      detail: { ...PATH, title: 'Secondary row label', 'x-kn-order': 11 },
      missingDetail: { type: 'string', title: 'Missing secondary label', maxLength: 200, 'x-kn-order': 12 },
      flag: { ...PATH, title: 'Boolean row flag', 'x-kn-order': 13 },
      flagLabel: { type: 'string', title: 'Flag label', maxLength: 200, 'x-kn-order': 14 },
      move: {
        type: 'object',
        title: 'Move records',
        description:
          'Drag a record to another time or lane, or use Move…. Needs a query source, From and To; Start, End, Duration, Group and Parent are then not used.',
        required: ['startField'],
        additionalProperties: false,
        properties: {
          startField: { type: 'string', title: 'Start field', minLength: 1, maxLength: 64 },
          endField: { type: 'string', title: 'End field', minLength: 1, maxLength: 64 },
          laneField: {
            type: 'string',
            title: 'Lane field',
            description: 'A reference or picklist field: one lane per value.',
            minLength: 1,
            maxLength: 64,
          },
          snapMinutes: { type: 'integer', title: 'Snap, in minutes', minimum: 1, maximum: 1440, default: 15 },
          lanes: {
            type: 'object',
            title: 'Lanes',
            description: "A source of the lane field's records, so that empty lanes are drawn.",
            required: ['source'],
            additionalProperties: false,
            properties: {
              source: {
                type: 'string',
                title: 'Source',
                maxLength: 64,
              },
              label: { type: 'string', title: 'Label field', minLength: 1, maxLength: 64 },
            },
          },
        },
        'x-kn-order': 15,
      },
      from: {
        type: 'string',
        title: 'From',
        description: 'The instant the axis starts, with Move records.',
        maxLength: 64,
        'x-kn-bindable': true,
        'x-kn-order': 16,
      },
      to: {
        type: 'string',
        title: 'To',
        description: 'The instant the axis ends, with Move records.',
        maxLength: 64,
        'x-kn-bindable': true,
        'x-kn-order': 17,
      },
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
      { id: 'interval-tree-lane', description: 'With move: one lane, a drop target.' },
      { id: 'interval-tree-loading', description: 'The placeholder while the source reads.' },
      { id: 'interval-tree-move', description: "With move: a bar's menu, with Move…." },
      { id: 'interval-tree-move-dialog', description: 'With move: the Move… dialog.' },
      { id: 'interval-tree-move-error', description: 'With move: why the last move was refused, announced.' },
      { id: 'interval-tree-row', description: 'One row; `data-depth` is its nesting.' },
      { id: 'interval-tree-undo', description: 'With move: the Undo bar of the last move.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the rows.' },
      { keys: 'Enter, Space', action: 'Chooses the row, when select is set; opens the menu on a move trigger.' },
    ],
    notes:
      'A list of buttons, each named by its label and duration; a chosen row has `aria-pressed`. The bars are decorative: the duration is in the name. With `move`, a movable bar has a menu with Move…, the keyboard path for every drag; a refusal is announced.',
  },
};
