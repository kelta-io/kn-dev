import type { ComponentDescriptor } from '@kn/sdk';

/** `core.collection-detail`: One collection's settings and its fields, with the field dialog, Edit and Delete. */
export const collectionDetailDescriptor: ComponentDescriptor = {
  key: 'core.collection-detail',
  displayName: 'Collection detail',
  description: "One collection's settings and its fields, with the field dialog, Edit and Delete.",
  category: 'pages',
  icon: 'database',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Collection id',
        description: "The record's id; a route binds it to a path parameter.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
    required: ['id'],
  },
  events: [],
  slots: [],
  testIds: {
    root: 'collection-detail-page',
    parts: [
      {
        id: 'collection-api-name',
        description: "The collection's API name.",
      },
      {
        id: 'delete-button',
        description: 'Deletes the collection after confirmation.',
      },
      {
        id: 'edit-button',
        description: 'Opens the edit route.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One h1, the page title; focus moves to it after navigation.',
  },
};
