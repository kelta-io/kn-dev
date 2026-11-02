import type { ComponentDescriptor } from '@kn/sdk';

/** `core.resource-browser`: A card per collection the caller may read, system ones included, with a search over names. */
export const resourceBrowserDescriptor: ComponentDescriptor = {
  key: 'core.resource-browser',
  displayName: 'Resource browser',
  description: 'A card per collection the caller may read, system ones included, with a search over names.',
  category: 'pages',
  icon: 'folder-search',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'resource-browser-page',
    parts: [
      {
        id: 'collection-card-{index}',
        description: "A collection's card, which opens its records.",
      },
      {
        id: 'collection-search',
        description: 'Filters the cards.',
      },
      {
        id: 'results-count',
        description: 'The number of cards shown, announced.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'One h1, the page title; focus moves to it after navigation. The result count is a polite live region.',
  },
};
