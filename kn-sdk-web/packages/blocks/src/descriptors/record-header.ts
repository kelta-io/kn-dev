import type { ComponentDescriptor } from '@kn/sdk';

/**
 * `kn.record-header`: The page's h1 from chosen fields, with an avatar, a status badge, key fields
 * and meta values (kn-dev spec ops/ui-ledger R22: 1.2.0 adds `statusField`, `highlightFields`,
 * `actions`).
 */
export const recordHeaderDescriptor: ComponentDescriptor = {
  key: 'kn.record-header',
  displayName: 'Record header',
  description:
    "The page's h1 from chosen fields, with an avatar, a status badge beside it, a strip of key fields and meta values.",
  category: 'data',
  icon: 'file',
  version: '1.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'RecordHeader',
  },
  propsSchema: {
    type: 'object',
    properties: {
      titleFields: {
        type: 'array',
        title: 'Title fields',
        description: 'Joined by a space into the h1; without a value, the display value.',
        items: {
          type: 'string',
        },
        uniqueItems: true,
        'x-kn-order': 0,
      },
      avatarField: {
        type: 'string',
        title: 'Avatar field',
        description: 'A field holding an image URL.',
        'x-kn-order': 1,
      },
      metaFields: {
        type: 'array',
        title: 'Meta fields',
        description: 'Shown under the title; an empty one drops.',
        items: {
          type: 'string',
        },
        uniqueItems: true,
        'x-kn-order': 2,
      },
      statusField: {
        type: 'string',
        title: 'Status field',
        description: 'A picklist field drawn as a tone badge beside the title; an empty one drops.',
        'x-kn-order': 3,
      },
      highlightFields: {
        type: 'array',
        title: 'Key fields',
        description: 'Up to six fields drawn as a labelled strip under the title; an empty one drops.',
        items: {
          type: 'string',
        },
        maxItems: 6,
        uniqueItems: true,
        'x-kn-order': 4,
      },
      actions: {
        type: 'array',
        title: 'Actions',
        description: 'Record actions of the page drawn as buttons beside the title; the first is primary.',
        items: {
          type: 'string',
        },
        maxItems: 3,
        uniqueItems: true,
        'x-kn-order': 5,
      },
    },
    additionalProperties: false,
    required: [],
  },
  events: [],
  slots: [],
  testIds: {
    root: 'record-header',
    parts: [
      { id: 'record-header-action', description: 'An action button: data-key its key.' },
      { id: 'record-header-highlights', description: 'The strip of key fields.' },
      { id: 'record-header-status', description: "The status field's badge." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      'The title is the h1; the avatar is an image named by the title. The status badge shows a dot and a label, never color alone; key fields are a description list.',
  },
};
