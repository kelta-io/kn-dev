import type { ComponentDescriptor } from '@kn/sdk';

const COMMON: Pick<
  ComponentDescriptor,
  'category' | 'icon' | 'version' | 'placements' | 'codeExport' | 'events' | 'testIds'
> = {
  category: 'setup',
  icon: 'route',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  events: [],
  testIds: { root: null, parts: [] },
};

const tabSlot = (index: number) => ({
  name: `tab${index}`,
  description: `The panel of tab ${index}.`,
  multiple: true,
});

/** `kn.setup-tabs`: a screen of tabs in a setup view (spec p2/33 R32). */
export const setupTabsDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.setup-tabs',
  displayName: 'Setup tabs',
  description: 'Tabs in a setup view: each tab shows the blocks of its own slot.',
  propsSchema: {
    type: 'object',
    properties: {
      label: { type: 'string', title: 'Label', description: 'Names the tab list.', 'x-kn-order': 0 },
      tabs: {
        type: 'array',
        title: 'Tabs',
        minItems: 1,
        maxItems: 4,
        items: {
          type: 'object',
          properties: { label: { type: 'string' }, value: { type: 'string' } },
          required: ['label', 'value'],
          additionalProperties: false,
        },
        'x-kn-order': 1,
      },
    },
    required: ['label', 'tabs'],
    additionalProperties: false,
  },
  slots: [tabSlot(1), tabSlot(2), tabSlot(3), tabSlot(4)],
  a11y: {
    pattern: 'tabs',
    keyboard: [
      { keys: 'Left, Right', action: 'Move and select.' },
      { keys: 'Home, End', action: 'Jump to the first or last tab.' },
    ],
    notes: 'A labelled tablist of tabs controlling tabpanels.',
  },
};

/** `kn.route-form`: a `ui-routes` row's form, with the target's picker (spec p2/33 R33). */
export const routeFormDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.route-form',
  displayName: 'Route form',
  description: 'Creates or edits one route: its path, area and target. Refusals show at their fields.',
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Route',
        description: "The row's id; a route binds it to a path parameter. Empty creates a row.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      listRoute: {
        type: 'string',
        title: 'List route',
        description: 'Where a save goes.',
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 1,
      },
    },
    required: ['listRoute'],
    additionalProperties: false,
  },
  slots: [],
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the fields; Enter on Save saves.' }],
    notes: 'Every control is labelled; an error is an alert at its field.',
  },
};
