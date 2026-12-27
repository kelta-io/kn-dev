import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.tab-list`: A tab list that switches between panels. */
export const tabListDescriptor: ComponentDescriptor = {
  key: 'kn.tab-list',
  displayName: 'Tab list',
  description: 'A tab list that switches between panels.',
  category: 'layout',
  icon: 'folder',
  version: '1.2.0',
  placements: [],
  codeExport: {
    module: '@kn/ui',
    name: 'TabList',
  },
  propsSchema: {
    type: 'object',
    properties: {
      value: {
        type: 'string',
        title: 'Value',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      label: {
        type: 'string',
        title: 'Label',
        'x-kn-order': 1,
      },
      tabs: {
        type: 'array',
        title: 'Tabs',
        items: {
          type: 'object',
          properties: {
            value: {
              type: 'string',
            },
            label: {
              type: 'string',
            },
            testId: {
              type: 'string',
            },
            count: {
              type: 'integer',
              minimum: 0,
            },
          },
          additionalProperties: false,
          required: ['label', 'value'],
        },
        'x-kn-order': 2,
      },
    },
    additionalProperties: false,
    required: ['label', 'tabs', 'value'],
  },
  events: [
    {
      name: 'valueChange',
      description: 'The user selected a tab.',
      payloadSchema: {
        type: 'string',
      },
    },
  ],
  slots: [
    {
      name: 'children',
      description: 'The tab panels.',
      multiple: true,
    },
    {
      name: 'links',
      description: 'Links to other pages, after the tabs in the same row: not tabs.',
      multiple: true,
    },
  ],
  testIds: {
    root: null,
    parts: [],
  },
  a11y: {
    pattern: 'tabs',
    keyboard: [
      {
        keys: 'Left, Right',
        action: 'Move and select.',
      },
      {
        keys: 'Home, End',
        action: 'Jump to the first or last tab.',
      },
    ],
    notes: 'A labelled tablist of tabs controlling tabpanels.',
  },
};
