import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.api-tokens`: The signed-in user's personal access tokens: create one, copy it once, revoke it. */
export const apiTokensDescriptor: ComponentDescriptor = {
  key: 'shell.api-tokens',
  displayName: 'API tokens',
  description: "The signed-in user's personal access tokens: create one, copy it once, revoke it.",
  category: 'pages',
  icon: 'key',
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
    root: 'api-tokens-page',
    parts: [
      {
        id: 'api-token-created-dialog',
        description: 'Shows a new token once, with Copy.',
      },
      {
        id: 'api-tokens-empty',
        description: 'Shown when the user has no token.',
      },
      {
        id: 'api-tokens-table',
        description: "The user's tokens.",
      },
      {
        id: 'create-api-token-button',
        description: 'Opens the create dialog.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Escape',
        action: 'Closes an open dialog.',
      },
    ],
    notes:
      "One h1, the page title; focus moves to it after navigation. The new token's dialog is a WAI-ARIA dialog that returns focus to its opener.",
  },
};
