import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.search-results`: Searches every collection the user can read and lists the hits grouped by collection. */
export const searchResultsDescriptor: ComponentDescriptor = {
  key: 'shell.search-results',
  displayName: 'Search results',
  description:
    'Searches every collection the user can read for the route query parameter q, on load and after each pause in typing, and lists the hits grouped by collection; a hit opens its record.',
  category: 'pages',
  icon: 'search',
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
    root: 'search-results-page',
    parts: [
      {
        id: 'search-input',
        description: 'The search text; searches after a 300 ms pause and keeps it in the URL as q.',
      },
      {
        id: 'search-results',
        description: 'The hits, one section per collection.',
      },
      {
        id: 'search-group-{collection}',
        description: "One collection's hits, labelled by its display name.",
      },
      {
        id: 'search-hit-{id}',
        description: "A hit's link to its record.",
      },
      {
        id: 'search-empty',
        description: 'Shown when the search found nothing.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Escape',
        action: 'Clears the search text.',
      },
    ],
    notes:
      'One h1, the page title; focus moves to it after navigation. Each collection is a region named by its display name. A failed search is an alert, never an empty result.',
  },
};
