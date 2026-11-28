import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.view`: Renders one declarative view by name: the generic `/app/views/:view` route's page. */
export const viewDescriptor: ComponentDescriptor = {
  key: 'shell.view',
  displayName: 'View',
  description: "Renders one declarative view by name: the generic `/app/views/:view` route's page.",
  category: 'pages',
  icon: 'layout-grid',
  version: '1.0.0',
  placements: ['route'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      name: {
        type: 'string',
        title: 'View',
        description: "The view's name; a route binds it to a path parameter.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
    required: ['name'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'view-runtime',
    parts: [
      { id: 'view-runtime', description: "The runtime's root." },
      { id: 'view-loading', description: 'Shown until the view paints.' },
      { id: 'view-not-found', description: 'Shown for a missing or denied view.' },
      { id: 'view-error', description: 'Shown when the view cannot be read.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One h1, the page title; focus moves to it after navigation.',
  },
};
