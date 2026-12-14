import type { ComponentDescriptor } from '@kn/sdk';
import { ROUTE } from './layout-shared.ts';

/** `kn.org-node-usage`: an org node's usage against its caps, or each child's (kn-dev spec p9/13 R10–R12). */
export const orgNodeUsageDescriptor: ComponentDescriptor = {
  key: 'kn.org-node-usage',
  displayName: 'Org node usage',
  description:
    "One org node's usage against its caps, or each of its children's, with one health level per node: ok, near, full, suspended or offboarding.",
  category: 'data',
  icon: 'gauge',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'OrgNodeUsage' },
  propsSchema: {
    type: 'object',
    required: ['node'],
    additionalProperties: false,
    properties: {
      node: {
        type: 'string',
        title: 'Node',
        description: "The org node's id, often `$route.id`.",
        minLength: 1,
        maxLength: 64,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      mode: {
        type: 'string',
        title: 'Mode',
        description: '`node`: the node itself. `children`: one row per child, paged.',
        enum: ['node', 'children'],
        default: 'node',
        'x-kn-order': 1,
      },
      meters: {
        type: 'array',
        title: 'Meters',
        description:
          'The meters shown, in order: a meter name (`seats`, `portal-seats`, `nodes`, `api-calls`, `flow-runs`, `quota:<name>`) or `quota:*` for every served quota. Default: every served meter.',
        minItems: 1,
        maxItems: 10,
        items: { type: 'string', pattern: '^(?:[a-z][a-z0-9-]*|quota:(?:\\*|[a-z][a-z0-9.-]*))$', maxLength: 80 },
        'x-kn-order': 2,
      },
      open: {
        ...ROUTE,
        title: 'Open route',
        description: "The route a child row links to, with the child's `id` as its parameter.",
        'x-kn-order': 3,
      },
      pageSize: {
        type: 'integer',
        title: 'Page size',
        description: 'Children per page.',
        minimum: 1,
        maximum: 100,
        default: 25,
        'x-kn-order': 4,
      },
      compact: {
        type: 'boolean',
        title: 'Compact',
        description: 'In `node` mode, the health badge alone.',
        default: false,
        'x-kn-order': 5,
      },
      title: { type: 'string', title: 'Accessible name', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 6 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-org-usage',
    parts: [
      { id: 'kn-org-usage-badge', description: "A node's health badge: data-health its level." },
      { id: 'kn-org-usage-empty', description: 'No children on this page.' },
      { id: 'kn-org-usage-error', description: 'A read failed: the error with Retry.' },
      { id: 'kn-org-usage-loading', description: 'The placeholder while the reads run.' },
      { id: 'kn-org-usage-meter', description: 'One meter: data-meter its name.' },
      { id: 'kn-org-usage-next', description: 'The next page of children.' },
      { id: 'kn-org-usage-previous', description: 'The previous page of children.' },
      { id: 'kn-org-usage-row', description: 'One child: data-id its id.' },
      { id: 'kn-org-usage-unavailable', description: 'The usage read was refused.' },
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: "Moves through the children's links and the paging buttons." }],
    notes:
      'Node mode is a description list of meters; children mode a table with one row per child. A health level is a text badge, never color alone.',
  },
};
