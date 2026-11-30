import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.surface`: A bordered surface for a block of content. */
export const surfaceDescriptor: ComponentDescriptor = {
  key: 'kn.surface',
  displayName: 'Surface',
  description: 'A bordered surface for a block of content.',
  category: 'layout',
  icon: 'square',
  version: '1.0.0',
  placements: [],
  codeExport: {
    module: '@kn/ui',
    name: 'Surface',
  },
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [
    {
      name: 'children',
      description: "The surface's content.",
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
    notes: 'A plain region of content.',
  },
};
