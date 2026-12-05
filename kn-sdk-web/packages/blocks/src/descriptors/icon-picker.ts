import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.icon-picker`: the control of an icon name (kn-dev spec p8/14 R13). */
export const iconPickerDescriptor: ComponentDescriptor = {
  key: 'kn.icon-picker',
  displayName: 'Icon picker',
  description:
    "An icon name's control: search the icon set by name, alias or tag, or choose a country's flag. Shows the chosen icon and a Clear button, and keeps the user's recent picks.",
  category: 'data',
  icon: 'smile',
  version: '1.0.0',
  placements: [],
  codeExport: {
    module: '@kn/blocks',
    name: 'IconPicker',
  },
  propsSchema: {
    type: 'object',
    required: ['value'],
    additionalProperties: false,
    properties: {
      value: {
        type: ['string', 'null'],
        title: 'Value',
        description: 'The chosen icon name, or null for none.',
        maxLength: 50,
        'x-kn-icon': true,
        'x-kn-order': 0,
      },
      disabled: {
        type: 'boolean',
        title: 'Disabled',
        default: false,
        'x-kn-order': 1,
      },
    },
  },
  events: [
    {
      name: 'change',
      description: 'A pick or Clear: the new name, or null.',
      payloadSchema: { type: ['string', 'null'] },
    },
  ],
  slots: [],
  testIds: {
    root: 'kn-icon-picker',
    parts: [
      { id: 'kn-icon-picker-clear', description: 'Clears the value.' },
      { id: 'kn-icon-picker-grid', description: 'The grid of matches.' },
      { id: 'kn-icon-picker-panel', description: 'The open picker.' },
      { id: 'kn-icon-picker-recent', description: "The grid of the user's recent picks." },
      { id: 'kn-icon-picker-search', description: 'The search of names, aliases, tags and countries.' },
      { id: 'kn-icon-picker-tab-flags', description: 'The Flags tab.' },
      { id: 'kn-icon-picker-tab-icons', description: 'The Icons tab.' },
      { id: 'kn-icon-picker-trigger', description: 'The button that shows the chosen icon and opens the picker.' },
    ],
  },
  a11y: {
    pattern: 'grid',
    keyboard: [
      {
        keys: 'Enter, Space',
        action: 'On the trigger, opens the picker with its search focused; on a cell, picks it.',
      },
      { keys: 'Arrow keys', action: 'Move focus between the cells of a grid.' },
      { keys: 'Home, End', action: "Move to the row's first or last cell; with Ctrl, the grid's." },
      { keys: 'Escape', action: 'Closes the picker and returns focus to the trigger.' },
    ],
    notes:
      'A WAI-ARIA grid with one tab stop (roving focus); each cell is named by its icon, or by its country and code. The chosen cell is aria-selected.',
  },
};
