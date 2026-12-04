import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.app-home` (kn-dev spec p1/11 → Home): the default start page, empty below the chrome. */
export const appHomeDescriptor: ComponentDescriptor = {
  key: 'shell.app-home',
  displayName: 'App home',
  description:
    'The default start page: nothing below the chrome. A tenant defines its home by retargeting the home route to a view.',
  category: 'pages',
  icon: 'home',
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
    root: 'app-home-page',
    parts: [],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One visually hidden h1, the page title; focus moves to it after navigation.',
  },
};
