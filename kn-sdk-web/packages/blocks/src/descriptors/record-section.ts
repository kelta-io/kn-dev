import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.record-section`: A titled, collapsible grid of fields and blocks on a record page or form. It shows nothing when no child shows. */
export const recordSectionDescriptor: ComponentDescriptor = {
  key: 'kn.record-section',
  displayName: 'Record section',
  description:
    'A titled, collapsible grid of fields and blocks on a record page or form. It shows nothing when no child shows.',
  category: 'data',
  icon: 'list',
  version: '1.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'RecordSection',
  },
  propsSchema: {
    type: 'object',
    properties: {
      title: {
        type: 'string',
        title: 'Title',
        maxLength: 200,
        'x-kn-order': 0,
      },
      columns: {
        type: 'integer',
        title: 'Columns',
        description: 'A phone shows one.',
        minimum: 1,
        maximum: 4,
        default: 2,
        'x-kn-order': 1,
      },
      collapsed: {
        type: 'boolean',
        title: 'Collapsed',
        description: "The state until the user changes it; then the user's own state wins, on every device.",
        default: false,
        'x-kn-order': 2,
      },
      count: {
        type: ['integer', 'null'],
        title: 'Count',
        description:
          "As a tab of a record page: a count beside its title, such as a related list's size; usually a source binding. Zero stays visible.",
        minimum: 0,
        'x-kn-bindable': true,
        'x-kn-order': 3,
      },
    },
    additionalProperties: false,
    required: [],
  },
  events: [],
  slots: [
    {
      name: 'children',
      description: 'Record fields, record controls and other blocks.',
      multiple: true,
    },
  ],
  testIds: {
    root: 'record-section',
    parts: [],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Enter',
        action: 'On the collapse button, collapses or expands the section.',
      },
    ],
    notes: 'A section labelled by its h2. The collapse button has aria-expanded.',
  },
};
