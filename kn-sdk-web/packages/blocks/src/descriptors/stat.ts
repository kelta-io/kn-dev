import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';
import { VALUE_FORMAT } from './format-prop.ts';
import { ROUTE, ROUTE_PARAMS, TEXT } from './layout-shared.ts';

const NUMERIC: ComponentDescriptorProp = { type: ['number', 'string', 'null'], maxLength: 100, 'x-kn-bindable': true };

/** `kn.stat`: a KPI tile with a delta against a comparison (kn-dev spec p2/43 R23–R26). */
export const statDescriptor: ComponentDescriptor = {
  key: 'kn.stat',
  displayName: 'Stat',
  description:
    'A KPI tile: a label, a value and its change against a comparison, as a percent or an amount, with an arrow and text, never colour alone.',
  category: 'data',
  icon: 'gauge',
  version: '1.6.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple', 'watch'],
  codeExport: { module: '@kn/blocks', name: 'Stat' },
  propsSchema: {
    type: 'object',
    required: ['label', 'value'],
    additionalProperties: false,
    properties: {
      label: {
        type: 'string',
        title: 'Label',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-inline': true,
        'x-kn-order': 0,
      },
      value: {
        ...NUMERIC,
        title: 'Value',
        description: 'A number, a decimal string or null: usually a source binding.',
        'x-kn-order': 1,
      },
      format: { ...VALUE_FORMAT, 'x-kn-order': 2 },
      compare: {
        ...NUMERIC,
        title: 'Compare with',
        description: 'The comparison value. Its failure hides only the delta.',
        'x-kn-order': 3,
      },
      compareLabel: {
        type: 'string',
        title: 'Comparison label',
        description: 'Default: vs previous period.',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 4,
      },
      delta: { type: 'string', title: 'Delta', enum: ['percent', 'absolute'], default: 'percent', 'x-kn-order': 5 },
      goodDirection: {
        type: 'string',
        title: 'Good direction',
        enum: ['up', 'down', 'none'],
        default: 'up',
        description: 'Which change is shown as good.',
        'x-kn-order': 6,
      },
      variant: {
        type: 'string',
        title: 'Look',
        enum: ['tile', 'plain'],
        default: 'tile',
        description: 'plain: no border, background or padding, for a row of stats in a grid.',
        'x-kn-order': 7,
      },
      caption: { ...TEXT, title: 'Caption', description: 'One line under the value.', 'x-kn-order': 8 },
      route: {
        ...ROUTE,
        title: 'Route',
        description: 'The label links here; a route the caller may not open draws no link.',
        'x-kn-order': 9,
      },
      params: { ...ROUTE_PARAMS, title: 'Route parameters', 'x-kn-order': 10 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-stat',
    parts: [
      { id: 'kn-stat-caption', description: 'The line under the value.' },
      {
        id: 'kn-stat-delta',
        description: 'The delta: data-trend up, down or flat; data-tone positive, negative or neutral.',
      },
      { id: 'kn-stat-delta-loading', description: 'The placeholder while the comparison reads.' },
      { id: 'kn-stat-label', description: 'The label: the one link, with a route.' },
      { id: 'kn-stat-not-a-number', description: 'The value is not a number.' },
      { id: 'kn-stat-value', description: 'The formatted value.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [],
    notes:
      "The tile's accessible name reads its label, value, delta and caption in that order. The trend has an arrow glyph and text.",
  },
};
