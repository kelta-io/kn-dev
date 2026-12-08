import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.add-countries-button`: fills a picklist with the countries (kn-dev spec p8/14 R28). */
export const addCountriesButtonDescriptor: ComponentDescriptor = {
  key: 'kn.add-countries-button',
  displayName: 'Add countries',
  description:
    "Adds every country to a picklist's values: the ISO code as the value, the country's name as the label and its flag as the icon. Values already there keep their place, label and icon.",
  category: 'data',
  icon: 'flag',
  version: '1.0.0',
  placements: [],
  codeExport: { module: '@kn/blocks', name: 'AddCountriesButton' },
  propsSchema: {
    type: 'object',
    required: ['values'],
    additionalProperties: false,
    properties: {
      values: {
        type: 'array',
        title: 'Values',
        description: "The picklist's values.",
        items: { type: 'object' },
        'x-kn-order': 0,
      },
      disabled: { type: 'boolean', title: 'Disabled', default: false, 'x-kn-order': 1 },
    },
  },
  events: [
    {
      name: 'change',
      description: 'The values with the countries merged in.',
      payloadSchema: { type: 'array', items: { type: 'object' } },
    },
  ],
  slots: [],
  testIds: { root: 'picklist-add-countries', parts: [] },
  a11y: {
    pattern: 'button',
    keyboard: [{ keys: 'Enter or Space', action: 'Adds the countries.' }],
    notes: 'The button is busy while the list loads; a failure is an alert.',
  },
};
