import type { ComponentDescriptor } from '@kn/sdk';
import { FIELD_DISPLAY } from './format-prop.ts';

/** `kn.record-field`: One field of the page's record, with its formatter and inline edit. A field the caller may not read renders nothing. */
export const recordFieldDescriptor: ComponentDescriptor = {
  key: 'kn.record-field',
  displayName: 'Record field',
  description:
    "One field of the page's record, with its formatter and inline edit. A field the caller may not read renders nothing.",
  category: 'data',
  icon: 'file',
  version: '1.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'RecordField',
  },
  propsSchema: {
    type: 'object',
    properties: {
      field: {
        type: 'string',
        title: 'Field',
        description: "The field's name in the record's collection.",
        'x-kn-order': 0,
        'x-kn-field': { of: 'record' },
      },
      label: {
        type: 'string',
        title: 'Label',
        description: "Replaces the field's name on this page.",
        maxLength: 200,
        'x-kn-order': 1,
      },
      help: {
        type: 'string',
        title: 'Help',
        maxLength: 500,
        'x-kn-order': 2,
      },
      span: {
        type: 'integer',
        title: 'Span',
        description: 'Columns of its section the field takes; never more than the section has.',
        minimum: 1,
        maximum: 4,
        default: 1,
        'x-kn-order': 3,
      },
      readOnly: {
        type: 'boolean',
        title: 'Read only',
        description: 'Removes inline edit. It can only narrow what the caller may do.',
        'x-kn-order': 4,
      },
      required: {
        type: 'boolean',
        title: 'Required',
        description: 'Adds a client check to inline edit; the server keeps its own rules.',
        'x-kn-order': 5,
      },
      display: {
        ...FIELD_DISPLAY,
        description:
          "How the value shows here: each member replaces the field's own display (kn-dev spec p8/14 R24); rules are replaced whole.",
        'x-kn-order': 6,
      },
    },
    additionalProperties: false,
    required: ['field'],
  },
  events: [],
  slots: [],
  testIds: {
    root: null,
    parts: [
      {
        id: 'inline-field-{field}',
        description: 'The value with its inline edit button, or its control while editing.',
      },
      {
        id: 'record-field-unknown',
        description: 'The placeholder of a field the collection does not have.',
      },
      {
        id: 'record-field-{field}',
        description: 'The label and value.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Enter',
        action: 'On the value, opens its control; in the control, saves (Ctrl+Enter in a multi-line control).',
      },
      {
        keys: 'Escape',
        action: 'Cancels an inline edit.',
      },
    ],
    notes: 'A description list of one term and its value.',
  },
};
