import type { ComponentDescriptor } from '@kn/sdk';

export const analyticsGrantsDescriptor: ComponentDescriptor = {
  key: 'kn.analytics-grants',
  displayName: 'Analytics grants',
  description: 'Lists the platform’s recorded database grants for published analytics schemas.',
  category: 'setup',
  icon: 'database',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: { root: 'analytics-grants', parts: [] },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: 'Moves to the pagination controls when more grants exist.' }],
  },
};
