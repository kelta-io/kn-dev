import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';
import { VALUE_FORMAT } from './format-prop.ts';
import { TEXT } from './layout-shared.ts';

const NUMERIC: ComponentDescriptorProp = { type: ['number', 'string', 'null'], maxLength: 100, 'x-kn-bindable': true };

/** `kn.progress`: a value in a range as a bar or a ring (kn-dev spec p2/44 R37–R39). */
export const progressDescriptor: ComponentDescriptor = {
  key: 'kn.progress',
  displayName: 'Progress',
  description: "A value in a range as a bar or a ring: a task's progress or a measurement, with threshold tones.",
  category: 'data',
  icon: 'gauge',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'Progress' },
  propsSchema: {
    type: 'object',
    required: ['label', 'value'],
    additionalProperties: false,
    properties: {
      label: { ...TEXT, title: 'Label', 'x-kn-order': 0 },
      value: { ...NUMERIC, title: 'Value', description: 'Usually a source binding.', 'x-kn-order': 1 },
      max: { ...NUMERIC, title: 'Maximum', default: 100, 'x-kn-order': 2 },
      min: { ...NUMERIC, title: 'Minimum', default: 0, 'x-kn-order': 3 },
      kind: { type: 'string', title: 'Kind', enum: ['bar', 'ring'], default: 'bar', 'x-kn-order': 4 },
      semantics: {
        type: 'string',
        title: 'Meaning',
        enum: ['progress', 'meter'],
        default: 'progress',
        description: "progress: a task's progress; meter: a measurement in a range.",
        'x-kn-order': 5,
      },
      format: { ...VALUE_FORMAT, 'x-kn-order': 6 },
      thresholds: {
        type: 'array',
        title: 'Thresholds',
        minItems: 1,
        maxItems: 4,
        items: {
          type: 'object',
          required: ['from', 'tone'],
          additionalProperties: false,
          properties: {
            from: { type: 'number', minimum: 0, maximum: 1, description: 'A fraction of the range.' },
            tone: { type: 'string', enum: ['info', 'success', 'warning', 'danger'] },
          },
        },
        'x-kn-order': 7,
      },
      showValue: { type: 'boolean', title: 'Show the value', default: true, 'x-kn-order': 8 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-progress',
    parts: [{ id: 'kn-progress-value', description: 'The value text.' }],
  },
  a11y: {
    pattern: 'progressbar',
    keyboard: [],
    notes:
      'progressbar or meter with aria-valuemin, max, now (absent when indeterminate) and valuetext; a warning or danger tone is also text.',
  },
};
