import type { ComponentDescriptor } from '@kn/sdk';

/** `core.collection-wizard`: Creates a collection step by step: basics, fields, authorization and review. */
export const collectionWizardDescriptor: ComponentDescriptor = {
  key: 'core.collection-wizard',
  displayName: 'Collection wizard',
  description: 'Creates a collection step by step: basics, fields, authorization and review.',
  category: 'pages',
  icon: 'wand',
  version: '1.0.0',
  placements: ['route'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'collection-wizard-page',
    parts: [
      {
        id: 'wizard-back-button',
        description: 'Goes to the previous step.',
      },
      {
        id: 'wizard-create-button',
        description: 'Creates the collection on the review step.',
      },
      {
        id: 'wizard-next-button',
        description: 'Goes to the next step.',
      },
      {
        id: 'wizard-step-indicator',
        description: 'The steps and the current one.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      'One h1, the page title; focus moves to it after navigation. The step indicator marks the current step with aria-current; errors are announced.',
  },
};
