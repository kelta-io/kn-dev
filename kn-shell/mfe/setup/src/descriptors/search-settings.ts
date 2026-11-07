import type { ComponentDescriptor } from '@kn/sdk';

/** `core.search-settings`: The search index's status per collection, with reindex of one collection or of all. */
export const searchSettingsDescriptor: ComponentDescriptor = {
  key: 'core.search-settings',
  displayName: 'Search settings',
  description:
    "The search index's status per collection (indexable, indexed, missing, stale, orphan and failed records, last check) and the total indexed, with a reindex of one collection or of all, followed until it ends.",
  category: 'pages',
  icon: 'search',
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
    root: 'search-settings-page',
    parts: [
      {
        id: 'search-index-row-{collection}',
        description: "A collection's counts, its reindex state and its Reindex button.",
      },
      {
        id: 'search-indexes-empty',
        description: 'Shown when there is no user collection.',
      },
      {
        id: 'search-indexes-table',
        description: 'The index status of every user collection.',
      },
      {
        id: 'search-job-state-{collection}',
        description: "The state of the collection's reindex job: Pending, Running, Done or Failed.",
      },
      {
        id: 'search-job-state-all',
        description: 'The state of the reindex of every collection started from this page.',
      },
      {
        id: 'search-reindex-{collection}',
        description: 'Starts a reindex of the collection.',
      },
      {
        id: 'search-reindex-all',
        description: 'Starts a reindex of every collection.',
      },
      {
        id: 'search-total-indexed',
        description: 'The number of records indexed across every collection.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      'One h1, the page title; focus moves to it after navigation. Each Reindex button is named with its collection. The table is a keyboard-scrollable region.',
  },
};
