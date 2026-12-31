import type { ComponentDescriptor } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** `kn.pivot`: a grouped dataset of a report as a cross-tab (kn-dev spec p11/02 R37, R38). */
export const pivotDescriptor: ComponentDescriptor = {
  key: 'kn.pivot',
  displayName: 'Pivot',
  description:
    "A report's grouped dataset as a cross-tab: up to four row keys and two column keys, subtotals, totals, each figure's change, and an optional shade. A figure opens its records. In a narrow page it is a list whose rows open. Only for the layout of a report.",
  category: 'data',
  icon: 'table-properties',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Pivot' },
  propsSchema: {
    type: 'object',
    required: ['source'],
    additionalProperties: false,
    properties: {
      source: {
        type: 'string',
        title: 'Source',
        description: 'A `report` source: one dataset of the report, of kind `groups` or `blend`.',
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-source': true,
        'x-kn-order': 0,
      },
      title: {
        type: 'string',
        title: 'Title',
        description: "Shown above the grid, and its accessible name. Default: the dataset's title names it, unshown.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      shading: {
        type: 'string',
        title: 'Shading',
        description:
          '`size`: a darker cell is a larger figure. `change`: two colors by the change against the comparison. The figure is always written too.',
        enum: ['none', 'size', 'change'],
        default: 'none',
        'x-kn-order': 2,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-pivot',
    parts: [
      { id: 'kn-pivot-cell', description: 'One figure: data-row its row, data-column its column.' },
      { id: 'kn-pivot-empty', description: 'The words in place of a grid with no group.' },
      { id: 'kn-pivot-error', description: 'What is shown when its data could not be read.' },
      { id: 'kn-pivot-grid', description: 'The grid.' },
      { id: 'kn-pivot-loading', description: 'The placeholder before the first answer.' },
      { id: 'kn-pivot-outline', description: 'The list of a narrow page.' },
      { id: 'kn-pivot-toggle', description: 'Opens or closes a row of the list: data-row its row.' },
    ],
  },
  a11y: {
    pattern: 'grid',
    keyboard: [
      { keys: 'ArrowUp, ArrowDown, ArrowLeft, ArrowRight', action: 'Moves one cell.' },
      { keys: 'Home, End', action: 'The first or last figure of the row; with Control, of the grid.' },
      { keys: 'PageUp, PageDown', action: 'Moves one screen of rows.' },
      { keys: 'Enter', action: "Opens the figure's records, when the dataset allows it." },
    ],
    notes:
      'One tab stop. A cell is named by its row and column headers; a change is text with a sign, and a shade only repeats the figure.',
  },
};
