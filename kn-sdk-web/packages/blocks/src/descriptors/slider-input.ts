import type { ComponentDescriptor } from '@kn/sdk';
import { VALUE_FORMAT } from './format-prop.ts';
import { valueInputProps } from './value-input-props.ts';

/** `kn.slider-input`: a number in a range (kn-dev spec p2/45 R5, R7, R8). */
export const sliderInputDescriptor: ComponentDescriptor = {
  key: 'kn.slider-input',
  displayName: 'Slider',
  description:
    'A slider that writes a number in a range to an integer view state entry, or to a number field inside a record form. Values snap to the step.',
  category: 'data',
  icon: 'sliders-horizontal',
  version: '1.2.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'SliderInput' },
  propsSchema: {
    type: 'object',
    required: ['label', 'min', 'max'],
    additionalProperties: false,
    properties: {
      ...valueInputProps('integer', 'INTEGER, LONG, DOUBLE, PERCENT or MONEY', [
        'INTEGER',
        'LONG',
        'DOUBLE',
        'PERCENT',
        'MONEY',
      ]),
      min: { type: 'number', title: 'Minimum', 'x-kn-order': 6 },
      max: { type: 'number', title: 'Maximum', 'x-kn-order': 7 },
      step: {
        type: 'number',
        title: 'Step',
        description: 'Values snap to min + n × step. Above 0; with a state entry, min, max and step are whole numbers.',
        default: 1,
        'x-kn-order': 8,
      },
      marks: {
        type: 'array',
        title: 'Marks',
        description: 'Labelled points under the track.',
        maxItems: 11,
        items: {
          type: 'object',
          required: ['value', 'label'],
          additionalProperties: false,
          properties: {
            value: { type: 'number' },
            label: { type: 'string', maxLength: 40, 'x-kn-bindable': true },
          },
        },
        'x-kn-order': 9,
      },
      format: { ...VALUE_FORMAT, description: "The value's text for assistive technology.", 'x-kn-order': 10 },
      showInput: {
        type: 'boolean',
        title: 'Number field',
        description: 'A number field beside the slider (under it at compact).',
        default: true,
        'x-kn-order': 11,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-slider-input',
    parts: [
      { id: 'kn-slider-input-number', description: 'The number field beside the slider.' },
      { id: 'kn-slider-input-thumb', description: 'The thumb: role="slider".' },
    ],
  },
  a11y: {
    pattern: 'slider',
    keyboard: [
      { keys: 'ArrowRight / ArrowUp', action: 'Adds a step (Left and Right mirror in right-to-left text).' },
      { keys: 'ArrowLeft / ArrowDown', action: 'Removes a step.' },
      { keys: 'PageUp / PageDown', action: 'Moves a tenth of the range.' },
      { keys: 'Home / End', action: 'Goes to the minimum or the maximum.' },
    ],
    notes:
      'A WAI-ARIA slider named by the label, with aria-valuemin, aria-valuemax, aria-valuenow and aria-valuetext from the format. A key moves the value at once and writes it after a 300 ms pause; a drag writes once, on release. At compact the touch target is at least 44 points.',
  },
};
