import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.app-home`: The signed-in workspace's start page: the collections the caller may open and their recently viewed records. */
export const appHomeDescriptor: ComponentDescriptor = {
  key: 'shell.app-home',
  displayName: 'App home',
  description:
    "The signed-in workspace's start page: the collections the caller may open and their recently viewed records.",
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
    parts: [
      {
        id: 'recent-empty',
        description: 'Shown when no record was viewed yet.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One h1, the page title; focus moves to it after navigation.',
  },
};
