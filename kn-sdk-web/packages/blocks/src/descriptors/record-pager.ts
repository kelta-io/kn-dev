import type { ComponentDescriptor } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** `kn.record-pager`: Previous, the position and Next over the list beside a record (kn-dev spec p8/30). */
export const recordPagerDescriptor: ComponentDescriptor = {
  key: 'kn.record-pager',
  displayName: 'Record pager',
  description:
    "Previous and Next over the record list of the view that writes the same state entry, in that list's own order (its view, filters, sort and page size), with the position. j and k do the same while focus is in the split view.",
  category: 'navigation',
  icon: 'arrow-right',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'RecordPager' },
  propsSchema: {
    type: 'object',
    required: ['selectionState'],
    additionalProperties: false,
    properties: {
      selectionState: {
        type: 'string',
        title: 'Selection entry',
        description:
          "The string state entry of the chosen record: the same one the split view and the list's selectState use.",
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 0,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-record-pager',
    parts: [
      {
        id: 'kn-record-pager-full-page',
        description: "In a split list: the link to the record's own page.",
      },
      { id: 'kn-record-pager-next', description: 'The record after, in the list order.' },
      { id: 'kn-record-pager-position', description: '"12 of 57", or why there is no order.' },
      { id: 'kn-record-pager-previous', description: 'The record before, in the list order.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'j', action: 'Next, with focus in the split view (or the pager) outside text entry.' },
      { keys: 'k', action: 'Previous, likewise.' },
    ],
    notes:
      'Each button names its key in aria-keyshortcuts. After a step focus stays where it was and a polite live region says the position and the record.',
  },
};
