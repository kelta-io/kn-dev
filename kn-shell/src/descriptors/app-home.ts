import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.app-home` (kn-dev spec p1/11 → Home; p8/27 R1): empty below the chrome; the default home is the view `core.home`. */
export const appHomeDescriptor: ComponentDescriptor = {
  key: 'shell.app-home',
  displayName: 'App home',
  description:
    'A start page with nothing below the chrome, for a route a tenant points at it. The default home is the seeded view `core.home`; a tenant defines its own by retargeting the home route.',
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
