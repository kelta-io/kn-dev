import type { ComponentDescriptor } from '@kn/sdk';
import { CHILD_KEY, TEXT } from './layout-shared.ts';

/** `kn.tab`: one tab of a `kn.tabs` and its panel (kn-dev spec p2/44 R10). */
export const tabDescriptor: ComponentDescriptor = {
  key: 'kn.tab',
  displayName: 'Tab',
  description: 'One tab of a tab set and the panel it shows.',
  category: 'layout',
  icon: 'square',
  version: '1.2.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Tab' },
  propsSchema: {
    type: 'object',
    required: ['key', 'label'],
    additionalProperties: false,
    properties: {
      key: { ...CHILD_KEY, 'x-kn-order': 0 },
      label: { ...TEXT, title: 'Label', 'x-kn-order': 1 },
      badge: { ...TEXT, title: 'Badge', description: 'Shown after the label, such as a count.', 'x-kn-order': 2 },
      icon: { type: 'string', title: 'Icon', maxLength: 64, 'x-kn-icon': true, 'x-kn-order': 3 },
    },
  },
  events: [],
  slots: [{ name: 'children', description: "The tab's panel.", multiple: true }],
  testIds: { root: null, parts: [] },
  a11y: { pattern: 'tabs', keyboard: [], notes: 'A tabpanel labelled by its tab; drawn by its kn.tabs.' },
};
