import type { ComponentDescriptor } from '@kn/sdk';

const STATE = { type: 'string', pattern: '^[a-z][A-Za-z0-9]*$', maxLength: 64, 'x-kn-state': 'string' } as const;

/** `kn.tree`: a `ui-hierarchies` tree, read a level at a time (kn-dev spec p2/42). */
export const treeDescriptor: ComponentDescriptor = {
  key: 'kn.tree',
  displayName: 'Tree',
  description:
    "A tree a ui-hierarchies row defines. It reads the root level, then each node's children when it is expanded, a page at a time, with child counts; it draws only the rows in view. Search runs on the server and shows each match with its path. Selecting a node writes its id, level and collection to view state entries.",
  category: 'data',
  icon: 'layers',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'Tree',
  },
  propsSchema: {
    type: 'object',
    required: ['hierarchy'],
    properties: {
      hierarchy: {
        type: 'string',
        title: 'Tree',
        description: 'The ui-hierarchies row, by name.',
        minLength: 1,
        maxLength: 100,
        'x-kn-ref': { type: 'ui-hierarchies', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
      selection: {
        type: 'string',
        enum: ['none', 'single', 'multi', 'checkbox'],
        title: 'Selection',
        description:
          'none: nodes only expand. single: one node. multi: several. checkbox: checking a node checks its loaded descendants, and the selection says it is partial when some are not loaded.',
        default: 'single',
        'x-kn-order': 1,
      },
      state: {
        ...STATE,
        title: 'Selected id entry',
        description:
          "The view state entry the selected record's id is written to; with multi or checkbox, the ids joined by commas.",
        'x-kn-order': 2,
      },
      levelState: {
        ...STATE,
        title: 'Selected level entry',
        description: "The view state entry the selected node's level key is written to.",
        'x-kn-order': 3,
      },
      collectionState: {
        ...STATE,
        title: 'Selected collection entry',
        description:
          "The view state entry the selected node's collection is written to, for a record block beside the tree.",
        'x-kn-order': 4,
      },
      pageSize: {
        type: 'integer',
        title: 'Page size',
        description:
          "Each level's page size; a Show more row reads the next page. Clamped to query.page-size.max-http.",
        minimum: 1,
        maximum: 200,
        default: 50,
        'x-kn-order': 5,
      },
      searchLimit: {
        type: 'integer',
        title: 'Search limit',
        description: 'The most matches search reads per level.',
        minimum: 1,
        maximum: 200,
        default: 50,
        'x-kn-order': 6,
      },
      search: {
        type: 'boolean',
        title: 'Search',
        description: 'Shows the search box.',
        default: true,
        'x-kn-order': 7,
      },
      reparent: {
        type: 'boolean',
        title: 'Reparent',
        description:
          "Lets a user drag a node onto a node of its parent level (or its own, when the level recurses), or use Move to…: one write of the node's parent lookup, under the record's and field's edit permissions. A refused write puts the node back.",
        default: false,
        'x-kn-order': 8,
      },
      breadcrumbs: {
        type: 'boolean',
        title: 'Breadcrumbs',
        description: "Shows the selected node's ancestor path above the tree; choosing one selects it.",
        default: false,
        'x-kn-order': 9,
      },
      presets: {
        type: 'array',
        title: 'Presets',
        description:
          "Quick filters: a level's nodes whose status field holds one of the statuses, shown with their paths.",
        maxItems: 20,
        items: {
          type: 'object',
          required: ['key', 'label', 'level', 'statuses'],
          additionalProperties: false,
          properties: {
            key: { type: 'string', pattern: '^[a-z][a-zA-Z0-9-]*$', maxLength: 50 },
            label: { type: 'string', minLength: 1, maxLength: 100 },
            level: { type: 'string', pattern: '^[a-z][a-zA-Z0-9]*$', maxLength: 50 },
            statuses: { type: 'array', minItems: 1, maxItems: 20, items: { type: 'string', maxLength: 100 } },
          },
        },
        'x-kn-order': 10,
      },
      persistKey: {
        type: 'string',
        title: 'Remembered as',
        description:
          "The key the user's expanded nodes, selection and scroll are kept under, in their own ui.tree.state setting. Absent: the tree's name. Empty: not kept.",
        maxLength: 150,
        'x-kn-order': 11,
      },
      height: {
        type: 'integer',
        title: 'Height',
        description: "The row list's height, in pixels.",
        minimum: 120,
        maximum: 2000,
        default: 480,
        'x-kn-order': 12,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'tree',
    parts: [
      { id: 'tree-breadcrumbs', description: "The selected node's path." },
      { id: 'tree-empty', description: 'The tree has no root nodes.' },
      { id: 'tree-error', description: 'The tree could not be read.' },
      { id: 'tree-loading', description: 'A list being read.' },
      { id: 'tree-missing', description: 'No ui-hierarchies row has that name.' },
      { id: 'tree-more', description: 'A Show more row: reads the next page of its list.' },
      { id: 'tree-move', description: 'Move to…, for the focused node.' },
      { id: 'tree-move-dialog', description: 'The Move to… dialog, with a tree to pick the new parent.' },
      { id: 'tree-move-error', description: "A refused move's message." },
      { id: 'tree-no-matches', description: 'Search found nothing.' },
      { id: 'tree-node-{key}', description: 'One node row (role treeitem); `key` is `<level>/<id>`.' },
      { id: 'tree-preset', description: 'The preset choice.' },
      { id: 'tree-rows', description: 'The row list (role tree).' },
      { id: 'tree-search', description: 'The search box.' },
      { id: 'tree-toggle-{key}', description: "A node's expander; `key` is `<level>/<id>`." },
      { id: 'tree-truncated', description: 'Search read the limit: only the first matches show.' },
    ],
  },
  a11y: {
    pattern: 'tree',
    keyboard: [
      { keys: 'Down, Up', action: 'Moves to the next or previous visible row.' },
      { keys: 'Right', action: 'Expands a collapsed node; on an expanded one, moves to its first child.' },
      { keys: 'Left', action: 'Collapses an expanded node; otherwise moves to its parent.' },
      { keys: 'Home, End', action: 'Moves to the first or last visible row.' },
      { keys: '*', action: 'Expands every sibling of the focused node.' },
      {
        keys: 'Enter, Space',
        action: 'Selects the node (toggles it with multi or checkbox); on Show more, reads the next page.',
      },
      { keys: 'Typing', action: 'Moves to the next node whose label starts with the typed text.' },
    ],
    notes:
      'A WAI-ARIA tree: focus stays on the tree, which names the focused row with aria-activedescendant. Each row is a treeitem with aria-level, aria-setsize and aria-posinset (kept right while only the rows in view are drawn), aria-expanded on a node with children, aria-selected, or aria-checked with checkbox selection. Move to… is the keyboard way to reparent.',
  },
};
