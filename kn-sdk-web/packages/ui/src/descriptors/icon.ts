import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.icon`: An icon of the catalog's set by name; an unknown name shows the default icon. */
export const iconDescriptor: ComponentDescriptor = {
  key: 'kn.icon',
  displayName: 'Icon',
  description: "An icon of the catalog's set by name; an unknown name shows the default icon.",
  category: 'primitives',
  icon: 'star',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/ui',
    name: 'Icon',
  },
  propsSchema: {
    type: 'object',
    properties: {
      name: {
        type: ['string', 'null'],
        title: 'Name',
        description: 'A name of the icon set: a Lucide name, an alias or flag:<code>.',
        maxLength: 50,
        'x-kn-icon': true,
        'x-kn-order': 0,
      },
      label: {
        type: 'string',
        title: 'Label',
        description: 'An accessible name; without one the icon is decorative.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      tone: {
        enum: ['danger', 'info', 'neutral', 'success', 'warning'],
        title: 'Tone',
        description: "The icon's color; without one it takes the text's.",
        'x-kn-order': 2,
      },
      size: {
        enum: ['lg', 'md', 'sm'],
        title: 'Size',
        default: 'md',
        'x-kn-order': 3,
      },
    },
    additionalProperties: false,
    required: ['name'],
  },
  events: [],
  slots: [],
  testIds: {
    root: null,
    parts: [],
  },
  a11y: {
    pattern: 'img',
    keyboard: [],
    notes: 'Decorative (aria-hidden) without a label; role="img" with one. Not focusable.',
  },
};
