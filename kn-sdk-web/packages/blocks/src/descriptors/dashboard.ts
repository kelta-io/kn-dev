import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.dashboard`: tiles in a grid, in reading order (kn-dev spec p2/45 R41–R44). */
export const dashboardDescriptor: ComponentDescriptor = {
  key: 'kn.dashboard',
  displayName: 'Dashboard',
  description:
    "Tiles in a grid, flowing in their order: each tile's child reads its own data, so tiles load on their own and one tile's error stays in it. Narrow screens take fewer columns.",
  category: 'layout',
  icon: 'layout-grid',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'Dashboard' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      title: {
        type: 'string',
        title: 'Title',
        description: "The dashboard's heading and accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      columns: {
        type: 'integer',
        title: 'Columns',
        description: 'The columns of a wide dashboard.',
        enum: [3, 4, 6],
        default: 4,
        'x-kn-order': 1,
      },
    },
  },
  events: [],
  slots: [
    {
      name: 'tiles',
      description: 'The kn.dashboard-tile nodes, 1 to 48, in reading order.',
      multiple: true,
      accepts: ['kn.dashboard-tile'],
    },
    { name: 'toolbar', description: 'Controls over every tile, such as a kn.date-range-input.', multiple: true },
  ],
  testIds: { root: 'kn-dashboard', parts: [] },
  a11y: {
    pattern: 'region',
    keyboard: [],
    notes: 'A region named by its title. Tiles are in reading order in the DOM; no CSS reorders them.',
  },
};

/** `kn.dashboard-tile`: one tile of a dashboard (kn-dev spec p2/45 R41). */
export const dashboardTileDescriptor: ComponentDescriptor = {
  key: 'kn.dashboard-tile',
  displayName: 'Dashboard tile',
  description: 'One tile: a titled section holding one stat, chart, list or other block, over some columns and rows.',
  category: 'layout',
  icon: 'square',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'DashboardTile' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      title: {
        type: 'string',
        title: 'Title',
        description: "The tile's heading; without one, its child's title or label.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      span: {
        type: 'integer',
        title: 'Columns',
        description: "The columns the tile takes, up to the dashboard's.",
        minimum: 1,
        maximum: 6,
        default: 1,
        'x-kn-order': 1,
      },
      rows: {
        type: 'integer',
        title: 'Rows',
        description: "The tile's height in grid rows.",
        minimum: 1,
        maximum: 4,
        default: 1,
        'x-kn-order': 2,
      },
    },
  },
  events: [],
  slots: [
    {
      name: 'child',
      description: "The tile's one block.",
      multiple: false,
      accepts: ['kn.alert', 'kn.card', 'kn.chart', 'kn.map', 'kn.progress', 'kn.record-list', 'kn.stat', 'kn.timeline'],
    },
  ],
  testIds: {
    root: 'kn-dashboard-tile',
    parts: [],
  },
  a11y: {
    pattern: 'region',
    keyboard: [],
    notes: 'A section named by its title, with data-key (its node id) and data-span (its columns now).',
  },
};
