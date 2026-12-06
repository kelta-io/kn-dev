import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.app-consents`: The apps the signed-in user allowed to act for them, and Withdraw (kn-dev spec p5/09 C14). */
export const appConsentsDescriptor: ComponentDescriptor = {
  key: 'shell.app-consents',
  displayName: 'Connected apps',
  description:
    'The apps the signed-in user allowed to act for them: each app, its access and when it was approved, and Withdraw.',
  category: 'pages',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['route'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'app-consents-page',
    parts: [
      {
        id: 'app-consents-empty',
        description: 'Shown when no app has access.',
      },
      {
        id: 'app-consents-error',
        description: 'Shown when the list could not be read.',
      },
      {
        id: 'app-consents-table',
        description: "The user's consents.",
      },
      {
        id: 'withdraw-app-consent-confirm',
        description: 'Confirms a withdrawal.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Escape',
        action: 'Closes the confirmation.',
      },
    ],
    notes:
      'One h1, the page title; focus moves to it after navigation. The confirmation is a WAI-ARIA alert dialog that returns focus to its opener.',
  },
};
