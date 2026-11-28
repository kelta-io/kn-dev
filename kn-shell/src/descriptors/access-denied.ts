import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.access-denied`: Tells a signed-in caller that the page needs a permission they do not hold, with a way back home. */
export const accessDeniedDescriptor: ComponentDescriptor = {
  key: 'shell.access-denied',
  displayName: 'Access denied',
  description: 'Tells a signed-in caller that the page needs a permission they do not hold, with a way back home.',
  category: 'pages',
  icon: 'shield-alert',
  version: '1.0.0',
  placements: ['route'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'unauthorized-page',
    parts: [],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One h1, the page title; focus moves to it after navigation.',
  },
};
