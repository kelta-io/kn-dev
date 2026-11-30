import type { ComponentDescriptor } from '@kn/sdk';
import { stateEntry, TEXT, TONES } from './layout-shared.ts';

/** `kn.alert`: a message with a tone (kn-dev spec p2/44 R21–R24). */
export const alertDescriptor: ComponentDescriptor = {
  key: 'kn.alert',
  displayName: 'Alert',
  description: 'A message with a tone, an icon with text, and optional actions. It can be dismissed per user.',
  category: 'feedback',
  icon: 'info',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'Alert' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      tone: { type: 'string', title: 'Tone', enum: [...TONES], default: 'info', 'x-kn-order': 0 },
      title: { ...TEXT, title: 'Title', 'x-kn-order': 1 },
      description: { ...TEXT, title: 'Description', 'x-kn-order': 2 },
      dismissible: { type: 'boolean', title: 'Dismissible', default: false, 'x-kn-order': 3 },
      dismissState: {
        ...stateEntry('boolean', 'A boolean state entry: a dismissal writes true there; true hides the alert.'),
        'x-kn-order': 4,
      },
      persistDismiss: {
        type: 'boolean',
        title: 'Remember the dismissal',
        description: 'Keep it dismissed for this user on every device.',
        default: false,
        'x-kn-order': 5,
      },
    },
  },
  events: [],
  slots: [
    {
      name: 'actions',
      description: 'Buttons after the text.',
      multiple: true,
      accepts: ['kn.action-button', 'kn.button', 'kn.module-route-button', 'kn.route-link'],
    },
  ],
  testIds: {
    root: 'kn-alert',
    parts: [
      { id: 'kn-alert-dismiss', description: 'The close button.' },
      { id: 'kn-alert-title', description: 'The title.' },
    ],
  },
  a11y: {
    pattern: 'alert',
    keyboard: [],
    notes:
      'info and success are status, warning and danger alert; only an alert that appears later is announced. The tone has an icon with a text alternative.',
  },
};
