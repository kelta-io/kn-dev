import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.badge`: A short status label with a tone, and an optional icon before it. */
export const badgeDescriptor: ComponentDescriptor = {
  key: 'kn.badge',
  displayName: 'Badge',
  description: 'A short status label with a tone, and an optional icon before it.',
  category: 'primitives',
  icon: 'star',
  version: '1.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/ui',
    name: 'Badge',
  },
  propsSchema: {
    type: 'object',
    properties: {
      tone: {
        enum: ['danger', 'info', 'neutral', 'primary', 'success', 'warning'],
        title: 'Tone',
        default: 'neutral',
        'x-kn-order': 0,
      },
      label: {
        type: 'string',
        title: 'Label',
        description: 'The text; the tone and the icon only repeat it.',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      icon: {
        type: 'string',
        title: 'Icon',
        description: 'A name of the icon set, drawn before the label in place of the dot.',
        maxLength: 50,
        'x-kn-icon': true,
        'x-kn-order': 2,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [
    {
      name: 'children',
      description: 'The label as content, from code; a view gives the label prop.',
      multiple: true,
    },
  ],
  testIds: {
    root: null,
    parts: [],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'Plain text; the tone is never the only signal. The icon is decorative.',
  },
};
