import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.tree-select`: the control of a hierarchical self lookup (kn-dev spec p2/42 R24). */
export const treeSelectDescriptor: ComponentDescriptor = {
  key: 'kn.tree-select',
  displayName: 'Tree select',
  description:
    "A hierarchical lookup's control: the chosen record's path, and a tree of the collection to choose another. The record being edited and its subtree are never offered.",
  category: 'data',
  icon: 'layers',
  version: '1.0.0',
  placements: [],
  codeExport: {
    module: '@kn/blocks',
    name: 'TreeSelect',
  },
  propsSchema: {
    type: 'object',
    required: ['collection', 'field', 'label', 'value', 'fieldLabel'],
    properties: {
      collection: {
        type: 'string',
        title: 'Collection',
        description: 'The collection of the record and of the lookup.',
        'x-kn-order': 0,
      },
      field: {
        type: 'string',
        title: 'Field',
        description: 'The hierarchical self lookup.',
        'x-kn-order': 1,
      },
      label: {
        type: 'string',
        title: 'Label field',
        description: "The field a node shows: the collection's display field.",
        'x-kn-order': 2,
      },
      value: {
        type: ['string', 'null'],
        title: 'Value',
        description: "The chosen parent's id, or null.",
        'x-kn-order': 3,
      },
      recordId: {
        type: 'string',
        title: 'Record id',
        description: 'The record being edited; absent for a new record.',
        'x-kn-order': 4,
      },
      disabled: {
        type: 'boolean',
        title: 'Disabled',
        default: false,
        'x-kn-order': 5,
      },
      fieldLabel: {
        type: 'string',
        title: 'Field label',
        description: "The field's visible label, for the dialog's title.",
        'x-kn-order': 6,
      },
      id: {
        type: 'string',
        title: 'Control id',
        'x-kn-order': 7,
      },
    },
    additionalProperties: false,
  },
  events: [
    {
      name: 'change',
      description: "The chosen parent's id, or null when cleared.",
      payloadSchema: { type: ['string', 'null'] },
    },
  ],
  slots: [],
  testIds: {
    root: 'tree-select',
    parts: [
      { id: 'tree-select-cancel', description: 'Closes the dialog and keeps the value.' },
      { id: 'tree-select-clear', description: 'Clears the value.' },
      { id: 'tree-select-confirm', description: 'Chooses the selected node.' },
      { id: 'tree-select-dialog', description: 'The dialog with the tree.' },
      { id: 'tree-select-open', description: 'Opens the dialog.' },
      { id: 'tree-select-path', description: "The value's path from the root." },
      { id: 'tree-select-tree', description: "The dialog's `kn.tree`, with its parts under this id." },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [
      { keys: 'Enter, Space', action: 'On Choose…, opens the dialog.' },
      { keys: 'Down, Up, Right, Left', action: "Move through the dialog's tree and expand or collapse a node." },
      { keys: 'Enter', action: 'Selects the focused node.' },
      { keys: 'Escape', action: 'Closes the dialog and keeps the value.' },
    ],
    notes:
      "The value's path is an output named by the field's label; the dialog is modal, titled by the field, and holds a WAI-ARIA tree.",
  },
};
