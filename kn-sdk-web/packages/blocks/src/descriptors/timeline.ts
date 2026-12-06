import type { ComponentDescriptor } from '@kn/sdk';
import { RESULT_PATH, STATE_NAME } from './format-prop.ts';
import { stateEntry } from './layout-shared.ts';

const path = (title: string, description: string, order: number) => ({
  ...RESULT_PATH,
  title,
  description,
  'x-kn-order': order,
});

/** `kn.timeline`: dated entries grouped by day (kn-dev spec p2/44 R32–R36). */
export const timelineDescriptor: ComponentDescriptor = {
  key: 'kn.timeline',
  displayName: 'Timeline',
  description: "Dated entries, newest first, grouped by day: the record's activity or any source's rows.",
  category: 'data',
  icon: 'clock',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Timeline' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      activity: {
        type: 'boolean',
        title: 'Record activity',
        description: "The record in context's activity. Set this or a source, not both.",
        'x-kn-order': 0,
      },
      source: {
        type: 'string',
        title: 'Source',
        description: 'A source of the view whose rows are the entries.',
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-source': true,
        'x-kn-order': 1,
      },
      rows: path('Rows', "The path, from the source's result, to the array of rows.", 2),
      time: path('Time', 'In a row: an RFC 3339 instant or a date.', 3),
      title: path('Title', "In a row: the entry's title.", 4),
      detail: path('Detail', 'In a row: more text.', 5),
      actor: path('Actor', 'In a row: who did it.', 6),
      tone: path('Tone', 'In a row: info, success, warning, danger or neutral.', 7),
      icon: path('Icon', 'In a row: an icon name.', 8),
      key: path('Key', "In a row: the entry's key. Default: id.", 9),
      order: { type: 'string', title: 'Order', enum: ['desc', 'asc'], default: 'desc', 'x-kn-order': 10 },
      limit: { type: 'integer', title: 'Shown at first', minimum: 1, maximum: 200, default: 5, 'x-kn-order': 11 },
      step: { type: 'integer', title: 'Show more by', minimum: 1, maximum: 200, default: 5, 'x-kn-order': 12 },
      groupByDay: { type: 'boolean', title: 'Group by day', default: true, 'x-kn-order': 13 },
      selectState: {
        ...stateEntry('string', 'A string state entry: choosing an entry writes its key.'),
        'x-kn-order': 14,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-timeline',
    parts: [
      { id: 'kn-timeline-day', description: 'A day group.' },
      { id: 'kn-timeline-empty', description: 'No entries.' },
      { id: 'kn-timeline-entry', description: 'An entry: data-key its key.' },
      { id: 'kn-timeline-error', description: 'The source failed: the error with Retry.' },
      { id: 'kn-timeline-loading', description: 'The placeholder while the source reads.' },
      { id: 'kn-timeline-more', description: 'Show more entries.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [],
    notes:
      'An ordered list of day groups, each a heading and a nested list. Entries are buttons only with a selection entry; new entries are not announced.',
  },
};
