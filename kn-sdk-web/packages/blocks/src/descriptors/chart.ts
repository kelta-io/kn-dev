import type { ComponentDescriptor } from '@kn/sdk';
import { RESULT_PATH, STATE_NAME, VALUE_FORMAT } from './format-prop.ts';

/** `kn.chart`: a bar, line or area chart of one view source (kn-dev spec p2/43 R13–R22). */
export const chartDescriptor: ComponentDescriptor = {
  key: 'kn.chart',
  displayName: 'Chart',
  description:
    "A bar, line or area chart of one view source's result, by paths: the rows, each row's x value and up to eight measures, or one series per key. It always has a data table, and a chosen bar or point can narrow another block through view state.",
  category: 'data',
  icon: 'chart-column',
  version: '1.3.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Chart' },
  propsSchema: {
    type: 'object',
    required: ['title', 'source', 'rows', 'x', 'measures'],
    additionalProperties: false,
    properties: {
      title: {
        type: 'string',
        title: 'Title',
        description: "The figure's caption and accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      source: {
        type: 'string',
        title: 'Source',
        description: 'A source of the view.',
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-source': true,
        'x-kn-order': 1,
      },
      kind: { type: 'string', title: 'Kind', enum: ['bar', 'line', 'area'], default: 'bar', 'x-kn-order': 2 },
      rows: {
        ...RESULT_PATH,
        title: 'Rows',
        description: "The path, from the source's result, to the array of rows.",
        'x-kn-order': 3,
      },
      x: {
        ...RESULT_PATH,
        title: 'X value',
        description: 'The path, within a row or point, to its x value.',
        'x-kn-order': 4,
      },
      xLabel: {
        ...RESULT_PATH,
        title: 'X label',
        description:
          "The path to the x value's display text. Default: the group's own label when the x value is a group key.",
        'x-kn-order': 5,
      },
      xType: { type: 'string', title: 'X axis', enum: ['category', 'time'], default: 'category', 'x-kn-order': 6 },
      measures: {
        type: 'array',
        title: 'Measures',
        minItems: 1,
        maxItems: 8,
        items: {
          type: 'object',
          required: ['value', 'label'],
          additionalProperties: false,
          properties: {
            value: { ...RESULT_PATH, description: 'The path, within a row or point, to the value.' },
            label: { type: 'string', maxLength: 200, 'x-kn-bindable': true },
            format: VALUE_FORMAT,
          },
        },
        'x-kn-order': 7,
      },
      seriesBy: {
        ...RESULT_PATH,
        title: 'Series by',
        description: 'With one measure: one series per distinct key at this path within a row.',
        'x-kn-order': 8,
      },
      seriesLabel: {
        ...RESULT_PATH,
        title: 'Series label',
        description: "The path to a series' display text. Default: the group's own label.",
        'x-kn-order': 9,
      },
      points: {
        ...RESULT_PATH,
        title: 'Points',
        description: 'When set, each row is one series and its points are at this path.',
        'x-kn-order': 10,
      },
      stacked: {
        type: 'boolean',
        title: 'Stacked',
        description: 'Bar and area only.',
        default: false,
        'x-kn-order': 11,
      },
      nulls: {
        type: 'string',
        title: 'Missing values',
        enum: ['gap', 'zero'],
        default: 'gap',
        description: 'gap: a break in a line and no bar; zero: drawn as 0.',
        'x-kn-order': 12,
      },
      maxSeries: { type: 'integer', title: 'Most series', minimum: 1, maximum: 12, default: 8, 'x-kn-order': 13 },
      maxPoints: { type: 'integer', title: 'Most x values', minimum: 1, maximum: 1000, default: 500, 'x-kn-order': 14 },
      height: { type: 'string', title: 'Height', enum: ['sm', 'md', 'lg'], default: 'md', 'x-kn-order': 15 },
      selectState: {
        type: 'string',
        title: 'Selection entry',
        description:
          "A string state entry: choosing a bar or point writes its x value's raw key; choosing it again clears it.",
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 16,
      },
      orientation: {
        type: 'string',
        title: 'Orientation',
        enum: ['vertical', 'horizontal'],
        default: 'vertical',
        description:
          'Bars only: horizontal draws each label at the start of its bar and its value at the end, with no value axis.',
        'x-kn-order': 17,
      },
      xOrder: {
        type: 'string',
        title: 'X order',
        enum: ['source', 'options'],
        default: 'source',
        description:
          "options: x values follow the picklist's option order, then unknown values, then none. Nothing changes for a field that is not a picklist.",
        'x-kn-order': 18,
      },
    },
  },
  events: [{ name: 'select', description: 'A bar or point was chosen.', payloadSchema: null }],
  slots: [],
  testIds: {
    root: 'kn-chart',
    parts: [
      { id: 'kn-chart-cursor', description: "The keyboard cursor's line." },
      { id: 'kn-chart-empty', description: 'No rows, or every value missing.' },
      { id: 'kn-chart-error', description: 'The source failed, with Retry.' },
      { id: 'kn-chart-legend', description: 'The legend, with two or more series.' },
      { id: 'kn-chart-legend-item', description: 'A legend entry: hides or shows its series.' },
      { id: 'kn-chart-loading', description: 'The placeholder at the final size while the source reads.' },
      { id: 'kn-chart-mark', description: 'A bar or point target; data-x is its raw key.' },
      { id: 'kn-chart-readout', description: "The polite live region: the cursor's x value and series values." },
      { id: 'kn-chart-series', description: 'One series: a path, or the group of its bars.' },
      { id: 'kn-chart-table', description: 'The data table: visually hidden until shown.' },
      { id: 'kn-chart-table-toggle', description: 'Show or hide the data table.' },
      { id: 'kn-chart-truncated', description: 'The caption when more series or x values exist than are drawn.' },
    ],
  },
  a11y: {
    pattern: 'figure',
    keyboard: [
      { keys: 'Tab', action: 'Focuses the chart: one tab stop.' },
      { keys: 'Left, Right', action: 'Moves the cursor to the previous or next x value.' },
      { keys: 'Home, End', action: 'Moves the cursor to the first or last x value.' },
      { keys: 'Enter', action: "Chooses the cursor's x value." },
    ],
    notes:
      'A figure captioned by its title. The drawing is role="img", named from the data: kind, series, point count and x range. A polite live region reads the x value under the cursor. Line series differ by dash pattern, and the same series are always in a data table.',
  },
};
