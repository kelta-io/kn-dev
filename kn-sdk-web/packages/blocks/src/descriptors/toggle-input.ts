import type { ComponentDescriptor } from '@kn/sdk';
import { valueInputProps } from './value-input-props.ts';

/** `kn.toggle-input`: a switch that writes a boolean (kn-dev spec p2/45 R5, R6). */
export const toggleInputDescriptor: ComponentDescriptor = {
  key: 'kn.toggle-input',
  displayName: 'Toggle',
  description:
    'A switch that writes a boolean view state entry, or a BOOLEAN field inside a record form. Null shows as off.',
  category: 'data',
  icon: 'toggle-left',
  version: '1.0.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ToggleInput' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      ...valueInputProps('boolean', 'BOOLEAN', ['BOOLEAN']),
      onLabel: {
        type: 'string',
        title: 'On text',
        description: 'Shown beside the switch while it is on.',
        maxLength: 100,
        'x-kn-bindable': true,
        'x-kn-order': 6,
      },
      offLabel: {
        type: 'string',
        title: 'Off text',
        description: 'Shown beside the switch while it is off.',
        maxLength: 100,
        'x-kn-bindable': true,
        'x-kn-order': 7,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-toggle-input',
    parts: [{ id: 'kn-toggle-input-switch', description: 'The switch button: data-checked true or false.' }],
  },
  a11y: {
    pattern: 'switch',
    keyboard: [
      { keys: 'Space', action: 'Turns the switch on or off.' },
      { keys: 'Enter', action: 'Turns the switch on or off.' },
    ],
    notes:
      'A WAI-ARIA switch: a button with role="switch" and aria-checked, named by the label; the description is its accessible description. At compact the label leads and the switch trails.',
  },
};
