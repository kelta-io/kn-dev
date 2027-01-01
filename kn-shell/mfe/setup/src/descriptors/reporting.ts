// The Reporting page's setup block (kn-dev spec p11/07 R24, R25).
import type { SetupDescriptor } from './types.ts';

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

/** `kn.reporting-setup`: who may do what with reports, AI, limits and the slowest reports. */
export const reportingSetupDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'kn.reporting-setup',
  displayName: 'Reporting',
  description:
    "A table of profiles against the five report permissions, the switches for what a model is sent, the limits with the most each may be, the outside domains of report copies, and the slowest reports of the last 7 or 30 days. Each control writes the permission row or setting value that exists, with its own permission; Save writes the changed ones one after another, keeps what was saved and shows a refusal at its control. A built-in profile's boxes are off. A part the person may not read says so in its place; the slowest reports and the links need MANAGE_REPORTS.",
  category: 'setup',
  icon: 'chart-column',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      profileRoute: {
        type: 'string',
        title: 'Profile page',
        description: "The route a profile's name opens, with the profile's id as its id parameter.",
        'x-kn-ref': routeRef,
        'x-kn-order': 0,
      },
      reportsRoute: {
        type: 'string',
        title: 'All reports',
        description: 'The route of the link to all reports.',
        'x-kn-ref': routeRef,
        'x-kn-order': 1,
      },
      schedulesRoute: {
        type: 'string',
        title: 'All schedules',
        description: 'The route of the link to all schedules.',
        'x-kn-ref': routeRef,
        'x-kn-order': 2,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'reporting',
    parts: [
      { id: 'reporting-access', description: 'Who can do what.' },
      { id: 'reporting-access-table', description: 'The profiles against the five permissions.' },
      { id: 'reporting-ai', description: 'What a model is sent.' },
      { id: 'reporting-limits', description: 'The limits and the outside domains.' },
      { id: 'reporting-personal-dialog', description: 'Asks before personal data may be sent to the model.' },
      { id: 'reporting-save', description: 'Writes the changed controls one after another.' },
      { id: 'reporting-usage', description: 'The slowest reports.' },
      { id: 'reporting-usage-empty', description: 'Nobody ran a report in the period.' },
      { id: 'reporting-usage-table', description: 'The slowest reports, slowest first.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the boxes, the switches, the limits, Save and the period.' },
      { keys: 'Space', action: 'Ticks a box or turns a switch.' },
    ],
    notes:
      'Each box is named by its profile and permission; an error is tied to its control; what Save did is announced in a status region; each table scrolls in its own frame.',
  },
};
