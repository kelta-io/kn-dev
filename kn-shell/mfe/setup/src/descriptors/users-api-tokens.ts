import type { SetupDescriptor } from './types.ts';

/** `core.users.api-tokens`: A record action on a user: lists, creates and revokes that user's personal access tokens. */
export const usersApiTokensDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.api-tokens',
  displayName: "User's API tokens",
  description: "A record action on a user: lists, creates and revokes that user's personal access tokens.",
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'user-api-tokens-dialog',
    parts: [
      {
        id: 'create-user-api-token-button',
        description: 'Opens the create form.',
      },
      {
        id: 'user-api-tokens-close',
        description: 'Closes the dialog.',
      },
      {
        id: 'user-api-tokens-empty',
        description: 'Shown when the user has no token.',
      },
      {
        id: 'user-api-tokens-table',
        description: "The user's tokens.",
      },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [
      {
        keys: 'Escape',
        action: 'Closes the dialog.',
      },
    ],
    notes: 'A WAI-ARIA dialog that returns focus to the More actions menu.',
  },
};
