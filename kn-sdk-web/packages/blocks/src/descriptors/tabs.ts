import type { ComponentDescriptor } from '@kn/sdk';
import { stateEntry, TEXT } from './layout-shared.ts';

/** `kn.tabs`: tabs over panels, one panel mounted at a time (kn-dev spec p2/44 R10–R14). */
export const tabsDescriptor: ComponentDescriptor = {
  key: 'kn.tabs',
  displayName: 'Tabs',
  description: 'Tabs over panels. Only the selected panel is mounted, so a hidden panel reads nothing.',
  category: 'layout',
  icon: 'folder',
  version: '2.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Tabs' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      label: { ...TEXT, title: 'Label', description: "The tab list's accessible name.", 'x-kn-order': 0 },
      state: {
        ...stateEntry('string', "A string state entry: the selected tab's key is written there and read from it."),
        'x-kn-order': 1,
      },
      defaultTab: {
        type: 'string',
        title: 'Default tab',
        description: "A child tab's key.",
        pattern: '^[a-z][a-z0-9-]{0,39}$',
        'x-kn-order': 2,
      },
      fit: { type: 'string', title: 'Fit', enum: ['start', 'fill'], default: 'start', 'x-kn-order': 3 },
    },
  },
  events: [{ name: 'change', description: 'Another tab was selected.', payloadSchema: null }],
  slots: [
    {
      name: 'tabs',
      description: 'The tabs, each a kn.tab.',
      multiple: true,
      accepts: ['kn.tab'],
      'x-kn-design': 'expand-all',
    },
  ],
  testIds: {
    root: 'kn-tabs',
    parts: [
      { id: 'kn-tabs-panel', description: 'The selected panel.' },
      { id: 'kn-tabs-select', description: 'At compact past five tabs: the tabs as one select.' },
      { id: 'kn-tabs-tab', description: 'A tab: data-key its key, aria-selected.' },
    ],
  },
  a11y: {
    pattern: 'tabs',
    keyboard: [
      { keys: 'Left, Right', action: 'Move focus between tabs (mirrored in RTL).' },
      { keys: 'Home, End', action: 'Focus the first or last tab.' },
      { keys: 'Enter, Space', action: 'Select the focused tab.' },
    ],
    notes:
      'Manual activation: selecting a tab may start its panel reads. A labelled tablist; each tab controls its tabpanel.',
  },
};
