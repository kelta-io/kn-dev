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

/** `kn.setup-tabs`: a screen of tabs in a setup view (spec p2/33 R32; 1.1.0: in the address, kn-dev spec p8/43 R22). */
export const setupTabsDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.setup-tabs',
  version: '1.1.0',
  displayName: 'Setup tabs',
  description:
    'Tabs in a setup view: each tab shows the blocks of its own slot. The open tab is in the address, as `?tab=` and its value.',
  propsSchema: {
    type: 'object',
    properties: {
      label: { type: 'string', title: 'Label', description: 'Names the tab list.', 'x-kn-order': 0 },
      tabs: {
        type: 'array',
        title: 'Tabs',
        minItems: 1,
        maxItems: 5,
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
  slots: [tabSlot(1), tabSlot(2), tabSlot(3), tabSlot(4), tabSlot(5)],
  a11y: {
    pattern: 'tabs',
    keyboard: [
      { keys: 'Left, Right', action: 'Move and select.' },
      { keys: 'Home, End', action: 'Jump to the first or last tab.' },
    ],
    notes: 'A labelled tablist of tabs controlling tabpanels.',
  },
};

/**
 * `kn.route-target`: a route's target in the generated config form (spec p2/33 R33), a field
 * editor `kn.config-editor`'s `fieldEditors` names and a view block inside a `kn.record-form`.
 */
export const routeTargetDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.route-target',
  displayName: 'Route target',
  description:
    "Edits a route's target: its kind, then the component, view or route it opens, or an external URL. Placed in a record form or named by a config editor's fieldEditors.",
  propsSchema: {
    type: 'object',
    properties: {
      field: {
        type: 'string',
        title: 'Field',
        description: 'The JSON field that holds the target.',
        default: 'target',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  slots: [],
  testIds: {
    root: 'route-target',
    parts: [
      { id: 'route-target-kind', description: 'The target kind: view, component, redirect or external.' },
      { id: 'route-target-ref', description: 'The view, component (placed on routes) or route the target opens.' },
      { id: 'route-target-choices-error', description: 'The choices could not be read; Retry reads them again.' },
      { id: 'route-target-url', description: "An external target's absolute URL." },
      { id: 'route-target-new-tab', description: 'Whether an external target opens in a new tab.' },
      { id: 'route-target-unknown', description: 'Outside a record form, or the field is not on the collection.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves from the kind to its picker or URL.' }],
    notes: "A fieldset with a legend; every control is labelled; the server's refusal shows below it as an alert.",
  },
};
