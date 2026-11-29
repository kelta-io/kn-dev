import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.text-input`: A labelled text input that writes one view state entry (kn-dev spec p6/06 C17). */
export const textInputDescriptor: ComponentDescriptor = {
  key: 'kn.text-input',
  displayName: 'Text input',
  description:
    'A labelled text input or text area that writes one view state entry: each edit sets the entry, and a setState action clears it.',
  category: 'data',
  icon: 'text-cursor-input',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'TextInput',
  },
  propsSchema: {
    type: 'object',
    required: ['state', 'label'],
    properties: {
      state: {
        type: 'string',
        title: 'State entry',
        description: "The view state entry the text is written to: a string entry of the view's state.",
        pattern: '^[a-z][A-Za-z0-9]*$',
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 0,
      },
      label: {
        type: 'string',
        title: 'Label',
        description: 'The visible label and accessible name.',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      multiline: {
        type: 'boolean',
        title: 'Multiple lines',
        description: 'A text area instead of a one-line input.',
        default: false,
        'x-kn-order': 2,
      },
      rows: {
        type: 'integer',
        title: 'Rows',
        description: "The text area's visible lines.",
        minimum: 2,
        maximum: 20,
        default: 4,
        'x-kn-order': 3,
      },
      maxLength: {
        type: 'integer',
        title: 'Maximum length',
        description: "At most this many characters; the state entry's own maxLength caps it too.",
        minimum: 1,
        maximum: 100000,
        'x-kn-order': 4,
      },
      required: {
        type: 'boolean',
        title: 'Required',
        description: 'Marks the field required, in text. The action that reads the entry decides what empty means.',
        default: false,
        'x-kn-order': 5,
      },
      placeholder: {
        type: 'string',
        title: 'Placeholder',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 6,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'text-input',
    parts: [
      {
        id: 'text-input-control',
        description: 'The input or text area.',
      },
    ],
  },
  a11y: {
    pattern: 'textbox',
    keyboard: [
      {
        keys: 'Typing',
        action: 'Edits the text, which sets the state entry.',
      },
      {
        keys: 'Enter',
        action: 'In a text area, starts a new line.',
      },
    ],
    notes: 'The label names the control (label for the input id); a required field says so in text.',
  },
};
