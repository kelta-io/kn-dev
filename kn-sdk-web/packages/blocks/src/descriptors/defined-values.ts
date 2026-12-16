import type { ComponentDescriptor } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** `kn.defined-values`: the form of a `DEFINED_VALUES` field (kn-dev spec p10/11 R36). */
export const definedValuesDescriptor: ComponentDescriptor = {
  key: 'kn.defined-values',
  displayName: 'Defined values',
  description:
    "The form of a defined-values field: its items drawn from the resolved definition set, each as the control its type uses, in group and order, with required markers, help text and the item's label. It writes the whole values object to an object view state entry and never the pin; a key whose visibleWhen is false is not drawn and is dropped.",
  category: 'data',
  icon: 'list-checks',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'DefinedValues' },
  propsSchema: {
    type: 'object',
    required: ['state', 'definition'],
    additionalProperties: false,
    properties: {
      state: {
        type: 'string',
        title: 'State entry',
        description: 'The object view state entry the values are written to: the field’s values, not its pin.',
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-state': 'object',
        'x-kn-order': 0,
      },
      definition: {
        type: ['object', 'null'],
        title: 'Definition',
        description:
          'The resolved set: the document GET /api/<collection>/_defined-fields/<field> answers (or a pinned set read with its items). Null shows that no set applies.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      label: {
        type: 'string',
        title: 'Label',
        description: 'The visible label of the group of values.',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      disabled: {
        type: 'boolean',
        title: 'Disabled',
        default: false,
        'x-kn-bindable': true,
        'x-kn-order': 3,
      },
      readOnly: {
        type: 'boolean',
        title: 'Read only',
        description: 'Shows the values without a way to change them.',
        default: false,
        'x-kn-bindable': true,
        'x-kn-order': 4,
      },
      showErrors: {
        type: 'boolean',
        title: 'Show errors',
        description:
          'Shows the client checks (required, pattern, range, options) under each value. The server decides on save.',
        default: false,
        'x-kn-bindable': true,
        'x-kn-order': 5,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-defined-values',
    parts: [
      { id: 'kn-defined-values-group', description: 'One group of items; data-group holds its heading.' },
      { id: 'kn-defined-values-item', description: 'One item; data-key holds its key.' },
      { id: 'kn-defined-values-control', description: "An item's control." },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves between the values.' }],
    notes:
      'Each value is a labelled control; the help text and the error are its accessible description, a required value is marked, and a group is a fieldset named by its heading.',
  },
};
