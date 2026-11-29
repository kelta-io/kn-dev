import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.property-list`: Label and value pairs from an object (kn-dev spec p4/16 G9). */
export const propertyListDescriptor: ComponentDescriptor = {
  key: 'kn.property-list',
  displayName: 'Property list',
  description: 'The name and value pairs of an object, by name, every value as plain text.',
  category: 'display',
  icon: 'list',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'PropertyList' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      value: {
        type: ['object', 'null'],
        title: 'Value',
        description: 'Bind an object: each own property is one pair.',
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      title: { type: 'string', title: 'Accessible name', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 1 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'property-list',
    parts: [
      { id: 'property-list-empty', description: 'Shown when there is no pair.' },
      { id: 'property-list-item', description: 'One name and value pair.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'A description list: each name a `dt`, each value a `dd`.',
  },
};
