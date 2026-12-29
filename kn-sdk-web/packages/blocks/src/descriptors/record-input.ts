import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.record-input`: A labelled record lookup that writes one view state entry (kn-dev spec p6/06 C17). */
export const recordInputDescriptor: ComponentDescriptor = {
  key: 'kn.record-input',
  displayName: 'Record input',
  description:
    "A labelled search over a collection, as the signed-in user, that writes the chosen record's id to one view state entry.",
  category: 'data',
  icon: 'search',
  version: '1.1.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'RecordInput',
  },
  propsSchema: {
    type: 'object',
    required: ['state', 'label', 'collection', 'displayFields'],
    properties: {
      state: {
        type: 'string',
        title: 'State entry',
        description: "The view state entry the record's id is written to: a string entry of the view's state.",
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
      collection: {
        type: 'string',
        title: 'Collection',
        description: 'The collection searched, through the records API as the signed-in user.',
        'x-kn-ref': {
          type: 'collections',
          by: 'key',
          scope: 'tenant',
          onDelete: 'restrict',
        },
        'x-kn-order': 2,
      },
      displayFields: {
        type: 'array',
        title: 'Display fields',
        description: 'The fields a row shows, in order. Typing searches the first one (icontains).',
        minItems: 1,
        maxItems: 5,
        items: {
          type: 'string',
          pattern: '^[a-zA-Z][a-zA-Z0-9_]*$',
          maxLength: 100,
          'x-kn-field': { of: { prop: 'collection' } },
        },
        'x-kn-order': 3,
      },
      filters: {
        type: 'object',
        title: 'Fixed filters',
        description: 'Equality filters every search carries, by field name.',
        additionalProperties: {
          type: 'string',
          maxLength: 200,
        },
        'x-kn-order': 4,
      },
      required: {
        type: 'boolean',
        title: 'Required',
        description: 'Marks the field required, in text. The action that reads the entry decides what empty means.',
        default: false,
        'x-kn-order': 5,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'record-input',
    parts: [
      {
        id: 'record-input-control',
        description: 'The search combobox.',
      },
    ],
  },
  a11y: {
    pattern: 'combobox',
    keyboard: [
      {
        keys: 'Typing',
        action: 'Searches the collection.',
      },
      {
        keys: 'Down, Up',
        action: 'Moves through the matching records.',
      },
      {
        keys: 'Enter',
        action: 'Chooses the record, which sets the state entry to its id.',
      },
      {
        keys: 'Escape',
        action: 'Closes the list and keeps the choice.',
      },
    ],
    notes: 'A WAI-ARIA combobox with a listbox popup, named by its label; a required field says so in text.',
  },
};
