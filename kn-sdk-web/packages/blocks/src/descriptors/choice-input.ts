import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.choice-input`: A labelled select that writes one view state entry (kn-dev spec p6/06 C17). */
export const choiceInputDescriptor: ComponentDescriptor = {
  key: 'kn.choice-input',
  displayName: 'Choice input',
  description:
    "A labelled select that writes the chosen option's value to one view state entry; its first option, no choice, clears it.",
  category: 'data',
  icon: 'list',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'ChoiceInput',
  },
  propsSchema: {
    type: 'object',
    required: ['state', 'label', 'options'],
    properties: {
      state: {
        type: 'string',
        title: 'State entry',
        description: "The view state entry the chosen value is written to: a string entry of the view's state.",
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
      options: {
        type: 'array',
        title: 'Options',
        description: 'The choices, in order: the value written and the label shown.',
        minItems: 1,
        maxItems: 50,
        items: {
          type: 'object',
          required: ['value', 'label'],
          properties: {
            value: {
              type: 'string',
              title: 'Value',
              minLength: 1,
              maxLength: 200,
            },
            label: {
              type: 'string',
              title: 'Label',
              maxLength: 200,
              'x-kn-bindable': true,
            },
          },
          additionalProperties: false,
        },
        'x-kn-order': 2,
      },
      required: {
        type: 'boolean',
        title: 'Required',
        description: 'Marks the field required, in text. The action that reads the entry decides what empty means.',
        default: false,
        'x-kn-order': 3,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'choice-input',
    parts: [
      {
        id: 'choice-input-control',
        description: 'The select.',
      },
    ],
  },
  a11y: {
    pattern: 'listbox',
    keyboard: [
      {
        keys: 'Up, Down',
        action: 'Moves the choice, which sets the state entry.',
      },
      {
        keys: 'Enter, Space',
        action: 'Opens the list of options.',
      },
    ],
    notes: 'A native select named by its label; a required field says so in text.',
  },
};
