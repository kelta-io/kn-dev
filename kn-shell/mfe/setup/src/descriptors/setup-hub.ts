import type { ComponentDescriptor } from '@kn/sdk';

/** `core.setup-hub`: Setup's start page: the setup categories and their routes, search, pinned and recent entries, and counts of chosen collections. */
export const setupHubDescriptor: ComponentDescriptor = {
  key: 'core.setup-hub',
  displayName: 'Setup hub',
  description:
    "Setup's start page: the setup categories and their routes, search, pinned and recent entries, and counts of chosen collections.",
  category: 'pages',
  icon: 'settings',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      stats: {
        type: 'array',
        title: 'Counts',
        description: 'Collections whose record count the hub shows.',
        'x-kn-order': 0,
        items: {
          type: 'object',
          additionalProperties: false,
          required: ['label', 'collection'],
          properties: {
            collection: {
              type: 'string',
              'x-kn-ref': {
                type: 'collections',
                by: 'key',
                scope: 'tenant',
                onDelete: 'restrict',
              },
            },
            filter: {
              type: 'object',
              description: 'Field to value, sent as filter[<field>][eq].',
              additionalProperties: {
                type: ['string', 'number', 'boolean'],
              },
            },
            label: {
              type: 'string',
            },
          },
        },
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'setup-home-page',
    parts: [
      {
        id: 'setup-category-{name}',
        description: "A setup category's section, by category name.",
      },
      {
        id: 'setup-item-{name}',
        description: "A setup route's entry, by route name.",
      },
      {
        id: 'setup-search-input',
        description: 'Filters the entries.',
      },
      {
        id: 'setup-stats',
        description: 'The counts of params.stats.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: '/',
        action: 'Moves focus to the search.',
      },
    ],
    notes: 'One h1, the page title; focus moves to it after navigation. Each category is a section with an h2.',
  },
};
